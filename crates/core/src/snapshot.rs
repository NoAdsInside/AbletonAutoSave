//! Copying recovery items out of (snapshot) and back into (restore) Live's preferences folder.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::fingerprint::{fingerprint, Fingerprint};
use crate::prefs::{is_transient, present_recovery_items};

const COPY_RETRIES: u32 = 5;
const RETRY_DELAY: Duration = Duration::from_millis(200);

/// Copy a file, retrying a few times because Windows may report a sharing violation
/// while Live holds the file open. Phase 0 records whether these retries are needed.
/// A file that disappears mid-copy (Live replaced or deleted it) is skipped.
fn copy_file_with_retry(from: &Path, to: &Path) -> io::Result<u32> {
    let mut attempt = 0;
    loop {
        match fs::copy(from, to) {
            Ok(_) => return Ok(attempt),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                eprintln!("  skipped (vanished during copy): {}", from.display());
                return Ok(attempt);
            }
            Err(e) if attempt + 1 < COPY_RETRIES => {
                eprintln!("  retry {} for {}: {e}", attempt + 1, from.display());
                attempt += 1;
                thread::sleep(RETRY_DELAY * attempt);
            }
            Err(e) => return Err(e),
        }
    }
}

/// Recursively copy a file or folder. Returns the total number of retries needed.
fn copy_tree(from: &Path, to: &Path) -> io::Result<u32> {
    if from.is_dir() {
        fs::create_dir_all(to)?;
        let mut retries = 0;
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            if is_transient(&entry.file_name().to_string_lossy()) {
                continue;
            }
            retries += copy_tree(&entry.path(), &to.join(entry.file_name()))?;
        }
        Ok(retries)
    } else {
        copy_file_with_retry(from, to)
    }
}

fn unix_millis() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

/// Copy all present recovery items from `prefs_dir` into a new timestamped folder under `out`.
/// The copy goes to a `.partial` folder first and is renamed only when complete, so a
/// snapshot folder that exists is always whole. `label` is recorded in the manifest
/// (for example "auto", "manual" or "final"). Returns the folder and the fingerprint of
/// what was actually copied.
pub fn take_snapshot(
    prefs_dir: &Path,
    out: &Path,
    extra: &[String],
    label: &str,
) -> io::Result<(PathBuf, Fingerprint)> {
    let items = present_recovery_items(prefs_dir, extra);
    if items.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "no recovery items present",
        ));
    }
    let stamp = unix_millis();
    let partial = out.join(format!("{stamp}.partial"));
    let finished = out.join(stamp.to_string());
    fs::create_dir_all(&partial)?;

    let mut manifest = format!(
        "source\t{}\ntaken_unix_ms\t{stamp}\nlabel\t{label}\n",
        prefs_dir.display()
    );
    let mut retries = 0;
    for item in &items {
        let name = item.file_name().expect("recovery item has a name");
        retries += copy_tree(item, &partial.join(name))?;
        manifest.push_str(&format!("item\t{}\n", name.to_string_lossy()));
    }
    manifest.push_str(&format!("copy_retries\t{retries}\n"));
    let copied = fingerprint(&partial, extra);
    for (rel, print) in &copied {
        manifest.push_str(&format!("file\t{rel}\t{print}\n"));
    }
    fs::write(partial.join("manifest.txt"), manifest)?;
    fs::rename(&partial, &finished)?;
    Ok((finished, copied))
}

/// Delete all but the newest `keep` finished snapshots in `out`.
pub fn prune_snapshots(out: &Path, keep: usize) -> io::Result<()> {
    let mut snaps: Vec<(u128, PathBuf)> = fs::read_dir(out)?
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let stamp = e.file_name().to_string_lossy().parse::<u128>().ok()?;
            Some((stamp, e.path()))
        })
        .collect();
    snaps.sort_by(|a, b| b.0.cmp(&a.0));
    for (_, path) in snaps.into_iter().skip(keep) {
        fs::remove_dir_all(path)?;
    }
    Ok(())
}

/// The newest finished snapshot in `out`, if any.
pub fn latest_snapshot(out: &Path) -> io::Result<Option<PathBuf>> {
    Ok(fs::read_dir(out)?
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let stamp = e.file_name().to_string_lossy().parse::<u128>().ok()?;
            Some((stamp, e.path()))
        })
        .max_by_key(|(stamp, _)| *stamp)
        .map(|(_, p)| p))
}

#[derive(Debug, PartialEq, Eq)]
pub enum RestoreRefusal {
    LiveRunning,
    /// Live already has recovery data pending (a real crash); never overwrite it.
    RecoveryPending(Vec<PathBuf>),
}

/// Copy a snapshot's items back into `prefs_dir` so Live offers recovery on next launch.
/// Refuses if Live is running or if recovery items already exist in `prefs_dir`.
pub fn restore_snapshot(
    snapshot: &Path,
    prefs_dir: &Path,
    live_running: bool,
    extra: &[String],
) -> io::Result<Result<Vec<PathBuf>, RestoreRefusal>> {
    if live_running {
        return Ok(Err(RestoreRefusal::LiveRunning));
    }
    let existing = present_recovery_items(prefs_dir, extra);
    if !existing.is_empty() {
        return Ok(Err(RestoreRefusal::RecoveryPending(existing)));
    }
    let mut restored = Vec::new();
    for entry in fs::read_dir(snapshot)? {
        let entry = entry?;
        if entry.file_name() == "manifest.txt" {
            continue;
        }
        let target = prefs_dir.join(entry.file_name());
        copy_tree(&entry.path(), &target)?;
        restored.push(target);
    }
    Ok(Ok(restored))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_prefs() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("BaseFiles")).unwrap();
        fs::write(dir.path().join("BaseFiles/Untitled.als"), b"set-data").unwrap();
        // Transient temp file from Live's write-then-rename: must not be copied.
        fs::write(dir.path().join("BaseFiles/AbletonTmp-0000"), b"tmp").unwrap();
        fs::write(dir.path().join("CrashRecoveryInfo.cfg"), b"cfg").unwrap();
        fs::write(dir.path().join("Undo.lock"), b"undo").unwrap();
        fs::write(dir.path().join("Preferences.cfg"), b"not-recovery").unwrap();
        dir
    }

    #[test]
    fn snapshot_then_restore_round_trip() {
        let prefs = fake_prefs();
        let out = tempfile::tempdir().unwrap();
        let (snap, files) = take_snapshot(prefs.path(), out.path(), &[], "test").unwrap();
        assert!(snap.join("BaseFiles/Untitled.als").exists());
        assert!(!snap.join("Preferences.cfg").exists());
        let manifest = fs::read_to_string(snap.join("manifest.txt")).unwrap();
        assert!(manifest.contains("item\tUndo.lock"));
        assert!(manifest.contains("label\ttest"));
        assert!(manifest.contains("file\tBaseFiles/Untitled.als\tsize=8 hash="));
        assert_eq!(
            files.keys().collect::<Vec<_>>(),
            [
                "BaseFiles/Untitled.als",
                "CrashRecoveryInfo.cfg",
                "Undo.lock"
            ]
        );

        // Simulate Live deleting recovery data on a clean "Don't Save" quit.
        let target = tempfile::tempdir().unwrap();
        let restored = restore_snapshot(&snap, target.path(), false, &[])
            .unwrap()
            .unwrap();
        assert_eq!(restored.len(), 3);
        assert_eq!(
            fs::read(target.path().join("BaseFiles/Untitled.als")).unwrap(),
            b"set-data"
        );
    }

    #[test]
    fn restore_refuses_when_unsafe() {
        let prefs = fake_prefs();
        let out = tempfile::tempdir().unwrap();
        let (snap, _) = take_snapshot(prefs.path(), out.path(), &[], "test").unwrap();

        let empty = tempfile::tempdir().unwrap();
        assert_eq!(
            restore_snapshot(&snap, empty.path(), true, &[]).unwrap(),
            Err(RestoreRefusal::LiveRunning)
        );
        assert!(matches!(
            restore_snapshot(&snap, prefs.path(), false, &[]).unwrap(),
            Err(RestoreRefusal::RecoveryPending(_))
        ));
    }

    #[test]
    fn prune_keeps_newest() {
        let out = tempfile::tempdir().unwrap();
        for stamp in ["100", "300", "200", "400.partial"] {
            fs::create_dir(out.path().join(stamp)).unwrap();
        }
        prune_snapshots(out.path(), 2).unwrap();
        assert!(out.path().join("300").exists());
        assert!(out.path().join("200").exists());
        assert!(!out.path().join("100").exists());
        assert!(out.path().join("400.partial").exists());
        assert_eq!(
            latest_snapshot(out.path()).unwrap().unwrap(),
            out.path().join("300")
        );
    }
}
