//! Session folders: one per protected Live set.
//!
//! Layout: `<sessions_root>/<id>/{session.json, snapshots/, shadow/}`. The sessions root
//! lives in the app's local data folder (same disk as Live's preferences, which the
//! hard-link shadow needs, and not cleared by the OS on reboot).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::snapshot;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionState {
    /// Live is running with this untitled set; snapshots are being taken.
    Active,
    /// Live exited without a save and the files were not put back.
    EndedUnsaved,
    /// Live exited without a save and the files were put back for Live to recover.
    Restored,
    /// Live crashed; Live's own recovery files were still in place.
    Crashed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionInfo {
    pub id: String,
    pub created_unix: u64,
    pub ended_unix: Option<u64>,
    pub last_snapshot_unix: Option<u64>,
    pub live_version: String,
    pub prefs_dir: PathBuf,
    pub state: SessionState,
    pub snapshot_count: usize,
}

#[derive(Debug, Clone)]
pub struct Session {
    pub dir: PathBuf,
    pub info: SessionInfo,
}

pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn now_millis() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

impl Session {
    pub fn create(root: &Path, live_version: &str, prefs_dir: &Path) -> io::Result<Session> {
        let id = format!("{}-{}", now_millis(), std::process::id());
        let dir = root.join(&id);
        fs::create_dir_all(dir.join("snapshots"))?;
        let session = Session {
            dir,
            info: SessionInfo {
                id,
                created_unix: now_unix(),
                ended_unix: None,
                last_snapshot_unix: None,
                live_version: live_version.to_string(),
                prefs_dir: prefs_dir.to_path_buf(),
                state: SessionState::Active,
                snapshot_count: 0,
            },
        };
        session.save()?;
        Ok(session)
    }

    pub fn open(dir: &Path) -> io::Result<Session> {
        let text = fs::read_to_string(dir.join("session.json"))?;
        let info: SessionInfo = serde_json::from_str(&text).map_err(io::Error::other)?;
        Ok(Session {
            dir: dir.to_path_buf(),
            info,
        })
    }

    pub fn snapshots_dir(&self) -> PathBuf {
        self.dir.join("snapshots")
    }

    pub fn shadow_root(&self) -> PathBuf {
        self.dir.join("shadow")
    }

    pub fn save(&self) -> io::Result<()> {
        let tmp = self.dir.join("session.json.tmp");
        let text = serde_json::to_string_pretty(&self.info).map_err(io::Error::other)?;
        fs::write(&tmp, text)?;
        fs::rename(&tmp, self.dir.join("session.json"))
    }

    pub fn latest_snapshot(&self) -> io::Result<Option<PathBuf>> {
        let dir = self.snapshots_dir();
        if !dir.exists() {
            return Ok(None);
        }
        snapshot::latest_snapshot(&dir)
    }

    /// Recount finished snapshots and store the count in `info`.
    pub fn refresh_snapshot_count(&mut self) {
        self.info.snapshot_count = count_snapshots(&self.snapshots_dir());
    }

    pub fn delete(self) -> io::Result<()> {
        fs::remove_dir_all(&self.dir)
    }
}

/// Finished snapshots in a folder (named by a millisecond timestamp; `.partial` excluded).
pub fn count_snapshots(dir: &Path) -> usize {
    fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .filter(|e| e.file_name().to_string_lossy().parse::<u128>().is_ok())
                .count()
        })
        .unwrap_or(0)
}

/// All readable sessions, newest first.
pub fn list_sessions(root: &Path) -> Vec<Session> {
    let mut sessions: Vec<Session> = fs::read_dir(root)
        .map(|entries| {
            entries
                .flatten()
                .filter(|e| e.path().is_dir())
                .filter_map(|e| Session::open(&e.path()).ok())
                .collect()
        })
        .unwrap_or_default();
    sessions.sort_by(|a, b| b.info.id.cmp(&a.info.id));
    sessions
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn create_open_list_delete() {
        let root = tempfile::tempdir().unwrap();
        let mut a = Session::create(root.path(), "12.4.16", Path::new("/prefs")).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(5));
        let b = Session::create(root.path(), "12.4.16", Path::new("/prefs")).unwrap();

        fs::create_dir(a.snapshots_dir().join("1000")).unwrap();
        fs::create_dir(a.snapshots_dir().join("2000")).unwrap();
        fs::create_dir(a.snapshots_dir().join("3000.partial")).unwrap();
        a.refresh_snapshot_count();
        a.info.state = SessionState::Restored;
        a.save().unwrap();

        let reopened = Session::open(&a.dir).unwrap();
        assert_eq!(reopened.info.snapshot_count, 2);
        assert_eq!(reopened.info.state, SessionState::Restored);
        assert_eq!(
            reopened.latest_snapshot().unwrap().unwrap(),
            a.snapshots_dir().join("2000")
        );

        let ids: Vec<_> = list_sessions(root.path())
            .into_iter()
            .map(|s| s.info.id)
            .collect();
        assert_eq!(ids, [b.info.id.clone(), a.info.id.clone()]);

        b.delete().unwrap();
        assert_eq!(list_sessions(root.path()).len(), 1);
    }

    #[test]
    fn state_serialises_as_snake_case() {
        assert_eq!(
            serde_json::to_string(&SessionState::EndedUnsaved).unwrap(),
            "\"ended_unsaved\""
        );
    }
}
