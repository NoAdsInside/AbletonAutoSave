//! Content fingerprints of the recovery files. Phase 0 found that Live changes Undo/0.band
//! without the OS always reporting it, so the watcher compares fingerprints on a timer.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use crate::prefs::recovery_files;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FilePrint {
    pub size: u64,
    /// None if the file could not be read (for example, locked on Windows).
    pub hash: Option<u64>,
}

impl std::fmt::Display for FilePrint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.hash {
            Some(h) => write!(f, "size={} hash={h:016x}", self.size),
            None => write!(f, "size={} hash=unreadable", self.size),
        }
    }
}

/// Relative path ('/' separators) → fingerprint.
pub type Fingerprint = BTreeMap<String, FilePrint>;

/// 64-bit FNV-1a. Not cryptographic; only used to detect content changes.
pub fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for b in bytes {
        hash ^= u64::from(*b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

pub fn fingerprint(dir: &Path, extra: &[String]) -> Fingerprint {
    recovery_files(dir, extra)
        .into_iter()
        .filter_map(|(rel, abs)| {
            let size = fs::metadata(&abs).ok()?.len();
            let hash = fs::read(&abs).ok().map(|b| fnv1a(&b));
            Some((rel, FilePrint { size, hash }))
        })
        .collect()
}

/// Files that are new or different in `new` compared with `old`.
pub fn changed(old: &Fingerprint, new: &Fingerprint) -> Vec<String> {
    new.iter()
        .filter(|(rel, print)| old.get(*rel) != Some(*print))
        .map(|(rel, _)| rel.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_in_place_content_change_with_same_size() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("Undo")).unwrap();
        fs::write(dir.path().join("Undo/0.band"), b"aaaa").unwrap();
        fs::write(dir.path().join("Undo.lock"), b"").unwrap();
        let before = fingerprint(dir.path(), &[]);
        fs::write(dir.path().join("Undo/0.band"), b"aaab").unwrap();
        let after = fingerprint(dir.path(), &[]);
        assert_eq!(changed(&before, &after), ["Undo/0.band"]);
        assert!(changed(&after, &after).is_empty());
    }
}
