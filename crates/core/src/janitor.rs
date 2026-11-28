//! Deleting old session folders.

use std::fs;
use std::path::Path;
use std::time::{Duration, UNIX_EPOCH};

use crate::session::{now_unix, Session};

/// Delete session folders whose session ended (or, if it never ended, started) at least
/// `retention` ago. The session `keep_id` (the one in progress) is never deleted.
/// Folders without a readable session.json are judged by their modification time.
/// Returns the names of the deleted folders.
pub fn clean(sessions_root: &Path, retention: Duration, keep_id: Option<&str>) -> Vec<String> {
    let now = now_unix();
    let mut removed = Vec::new();
    let Ok(entries) = fs::read_dir(sessions_root) else {
        return removed;
    };
    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if keep_id == Some(name.as_str()) {
            continue;
        }
        let reference = match Session::open(&dir) {
            Ok(s) => s.info.ended_unix.unwrap_or(s.info.created_unix),
            Err(_) => entry
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or(0),
        };
        if now.saturating_sub(reference) >= retention.as_secs() && fs::remove_dir_all(&dir).is_ok()
        {
            removed.push(name);
        }
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deletes_only_expired_sessions() {
        let root = tempfile::tempdir().unwrap();
        let day = Duration::from_secs(24 * 3600);

        let mut expired = Session::create(root.path(), "12", Path::new("/p")).unwrap();
        expired.info.ended_unix = Some(now_unix() - 25 * 3600);
        expired.save().unwrap();

        let mut recent = Session::create(root.path(), "12", Path::new("/p")).unwrap();
        recent.info.created_unix = now_unix() - 30 * 3600; // started long ago...
        recent.info.ended_unix = Some(now_unix() - 3600); // ...but ended an hour ago
        recent.save().unwrap();

        let mut in_progress = Session::create(root.path(), "12", Path::new("/p")).unwrap();
        in_progress.info.created_unix = now_unix() - 48 * 3600;
        in_progress.save().unwrap();

        let removed = clean(root.path(), day, Some(&in_progress.info.id));
        assert_eq!(removed, [expired.info.id.clone()]);
        assert!(recent.dir.exists());
        assert!(in_progress.dir.exists());

        // Without protection, the long-running session is old enough to go.
        let removed = clean(root.path(), day, None);
        assert_eq!(removed, [in_progress.info.id.clone()]);
    }
}
