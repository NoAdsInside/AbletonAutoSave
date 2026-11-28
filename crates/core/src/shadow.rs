//! Hard-link "shadow" of the recovery files.
//!
//! A hard link is a second name for the same file contents. While Live runs, the shadow
//! keeps a hard link to each recovery file, so in-place writes by Live appear in the shadow
//! automatically. When Live deletes its copies on quit, the shadow still holds the final
//! contents. Live sometimes replaces a file (temp file + rename), which creates a new
//! file, so `refresh` re-links any shadow entry that no longer points at Live's file.
//!
//! Hard links only work within one volume. If linking fails, the caller disables the shadow.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::prefs::{recovery_files, rel_string};

/// Live removes Undo/0.band first when it quits. While it still exists, a missing source
/// file means Live replaced or retired it (for example an old BaseFiles/*.als), so pruning
/// that shadow entry is safe. Once it is gone, Live is quitting and nothing is pruned.
const QUIT_GUARD: &str = "Undo/0.band";

#[derive(Debug, Default, PartialEq, Eq)]
pub struct RefreshReport {
    pub linked: Vec<String>,
    pub pruned: Vec<String>,
}

pub struct Shadow {
    current: PathBuf,
}

impl Shadow {
    pub fn new(root: &Path) -> io::Result<Self> {
        let current = root.join("current");
        fs::create_dir_all(&current)?;
        Ok(Self { current })
    }

    /// Folder that mirrors the recovery items; it can be snapshotted like a prefs folder.
    pub fn current(&self) -> &Path {
        &self.current
    }

    pub fn refresh(&self, prefs_dir: &Path, extra: &[String]) -> io::Result<RefreshReport> {
        let mut report = RefreshReport::default();
        for (rel, src) in recovery_files(prefs_dir, extra) {
            let dst = self.current.join(&rel);
            if dst.exists() && same_file::is_same_file(&src, &dst).unwrap_or(false) {
                continue;
            }
            if let Some(parent) = dst.parent() {
                fs::create_dir_all(parent)?;
            }
            if dst.exists() {
                fs::remove_file(&dst)?;
            }
            match fs::hard_link(&src, &dst) {
                Ok(()) => report.linked.push(rel),
                // The file vanished between listing and linking (Live replaced it); the
                // next refresh links the replacement.
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
        }
        if prefs_dir.join(QUIT_GUARD).exists() {
            for (rel, path) in shadow_files(&self.current) {
                if !prefs_dir.join(&rel).exists() {
                    fs::remove_file(path)?;
                    report.pruned.push(rel);
                }
            }
        }
        Ok(report)
    }

    /// Remove everything from the shadow (used when a Live session starts or ends).
    pub fn clear(&self) -> io::Result<()> {
        if self.current.exists() {
            fs::remove_dir_all(&self.current)?;
        }
        fs::create_dir_all(&self.current)
    }
}

fn shadow_files(dir: &Path) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(entries) = fs::read_dir(&d) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else {
                out.push((rel_string(dir, &path), path));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn live_like_prefs() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("Undo")).unwrap();
        fs::create_dir_all(dir.path().join("BaseFiles")).unwrap();
        fs::write(dir.path().join("Undo/0.band"), b"edit1").unwrap();
        fs::write(dir.path().join("BaseFiles/DefaultLiveSet.als"), b"template").unwrap();
        dir
    }

    #[test]
    fn shadow_follows_in_place_writes_and_survives_deletion() {
        let prefs = live_like_prefs();
        let root = tempfile::tempdir().unwrap();
        let shadow = Shadow::new(root.path()).unwrap();
        let report = shadow.refresh(prefs.path(), &[]).unwrap();
        assert_eq!(report.linked.len(), 2);

        // In-place append (same file), as Live does to 0.band while editing.
        use std::io::Write;
        let mut f = fs::OpenOptions::new()
            .append(true)
            .open(prefs.path().join("Undo/0.band"))
            .unwrap();
        f.write_all(b"+edit2").unwrap();
        drop(f);
        assert_eq!(
            fs::read(shadow.current().join("Undo/0.band")).unwrap(),
            b"edit1+edit2"
        );
        assert!(shadow.refresh(prefs.path(), &[]).unwrap().linked.is_empty());

        // Live quits: deletes 0.band first, then the rest. The shadow keeps final contents.
        fs::remove_file(prefs.path().join("Undo/0.band")).unwrap();
        fs::remove_file(prefs.path().join("BaseFiles/DefaultLiveSet.als")).unwrap();
        let report = shadow.refresh(prefs.path(), &[]).unwrap();
        assert!(
            report.pruned.is_empty(),
            "must not prune while Live is quitting"
        );
        assert_eq!(
            fs::read(shadow.current().join("Undo/0.band")).unwrap(),
            b"edit1+edit2"
        );
        assert!(shadow
            .current()
            .join("BaseFiles/DefaultLiveSet.als")
            .exists());
    }

    #[test]
    fn shadow_relinks_replaced_files_and_prunes_retired_ones() {
        let prefs = live_like_prefs();
        let root = tempfile::tempdir().unwrap();
        let shadow = Shadow::new(root.path()).unwrap();
        shadow.refresh(prefs.path(), &[]).unwrap();

        // Replace via temp file + rename (a new file), as Live does with AbletonTmp-0000.
        fs::write(prefs.path().join("Undo/AbletonTmp-0000"), b"rewritten").unwrap();
        fs::rename(
            prefs.path().join("Undo/AbletonTmp-0000"),
            prefs.path().join("Undo/0.band"),
        )
        .unwrap();
        // A save swaps the base file.
        fs::remove_file(prefs.path().join("BaseFiles/DefaultLiveSet.als")).unwrap();
        fs::write(prefs.path().join("BaseFiles/Song.als"), b"saved").unwrap();

        let report = shadow.refresh(prefs.path(), &[]).unwrap();
        assert_eq!(report.linked, ["BaseFiles/Song.als", "Undo/0.band"]);
        assert_eq!(report.pruned, ["BaseFiles/DefaultLiveSet.als"]);
        assert_eq!(
            fs::read(shadow.current().join("Undo/0.band")).unwrap(),
            b"rewritten"
        );
    }
}
