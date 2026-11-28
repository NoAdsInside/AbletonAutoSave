//! Putting a session's newest snapshot back into Live's preferences folder.

use std::io;
use std::path::{Path, PathBuf};

use crate::session::{list_sessions, Session, SessionState};
use crate::snapshot::{restore_snapshot, RestoreRefusal};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RestoreOutcome {
    Restored {
        session_id: String,
        snapshot: PathBuf,
    },
    NothingToRestore,
    LiveRunning,
    /// Live already has recovery data waiting (for example after a real crash).
    RecoveryPending,
}

impl RestoreOutcome {
    pub fn describe(&self) -> String {
        match self {
            RestoreOutcome::Restored { .. } => {
                "Live will offer to recover the set the next time it opens.".into()
            }
            RestoreOutcome::NothingToRestore => "There is no unsaved session to restore.".into(),
            RestoreOutcome::LiveRunning => "Quit Ableton Live first, then restore.".into(),
            RestoreOutcome::RecoveryPending => {
                "Live already has recovery data waiting. Open Live and let it recover first.".into()
            }
        }
    }
}

/// Restore one session. Refuses while Live runs or when Live has its own recovery pending.
pub fn restore_session(
    session: &Session,
    prefs_dir: &Path,
    live_running: bool,
) -> io::Result<RestoreOutcome> {
    let Some(snapshot) = session.latest_snapshot()? else {
        return Ok(RestoreOutcome::NothingToRestore);
    };
    Ok(
        match restore_snapshot(&snapshot, prefs_dir, live_running, &[])? {
            Ok(_) => RestoreOutcome::Restored {
                session_id: session.info.id.clone(),
                snapshot,
            },
            Err(RestoreRefusal::LiveRunning) => RestoreOutcome::LiveRunning,
            Err(RestoreRefusal::RecoveryPending(_)) => RestoreOutcome::RecoveryPending,
        },
    )
}

/// Restore the newest session that has a snapshot, and mark it as restored.
pub fn restore_latest(
    sessions_root: &Path,
    prefs_dir: &Path,
    live_running: bool,
) -> io::Result<RestoreOutcome> {
    for mut session in list_sessions(sessions_root) {
        if session.latest_snapshot()?.is_none() {
            continue;
        }
        let outcome = restore_session(&session, prefs_dir, live_running)?;
        if matches!(outcome, RestoreOutcome::Restored { .. }) {
            session.info.state = SessionState::Restored;
            session.save()?;
        }
        return Ok(outcome);
    }
    Ok(RestoreOutcome::NothingToRestore)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snapshot::take_snapshot;
    use std::fs;

    #[test]
    fn restores_newest_session_with_snapshot() {
        let live = tempfile::tempdir().unwrap();
        fs::create_dir_all(live.path().join("Undo")).unwrap();
        fs::write(live.path().join("Undo/0.band"), b"edits").unwrap();

        let root = tempfile::tempdir().unwrap();
        let older = Session::create(root.path(), "12", live.path()).unwrap();
        take_snapshot(live.path(), &older.snapshots_dir(), &[], "auto").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(5));
        let _newest_without_snapshots = Session::create(root.path(), "12", live.path()).unwrap();

        // Live running → refused; recovery files present → refused.
        assert_eq!(
            restore_latest(root.path(), live.path(), true).unwrap(),
            RestoreOutcome::LiveRunning
        );
        assert_eq!(
            restore_latest(root.path(), live.path(), false).unwrap(),
            RestoreOutcome::RecoveryPending
        );

        // Clean quit removed Live's files → restored.
        fs::remove_dir_all(live.path().join("Undo")).unwrap();
        let outcome = restore_latest(root.path(), live.path(), false).unwrap();
        assert!(
            matches!(outcome, RestoreOutcome::Restored { ref session_id, .. } if *session_id == older.info.id)
        );
        assert_eq!(fs::read(live.path().join("Undo/0.band")).unwrap(), b"edits");
        assert_eq!(
            Session::open(&older.dir).unwrap().info.state,
            SessionState::Restored
        );
    }

    #[test]
    fn nothing_to_restore() {
        let root = tempfile::tempdir().unwrap();
        let live = tempfile::tempdir().unwrap();
        assert_eq!(
            restore_latest(root.path(), live.path(), false).unwrap(),
            RestoreOutcome::NothingToRestore
        );
    }
}
