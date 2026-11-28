//! The background engine.
//!
//! Lifecycle (see docs/architecture-plan.md):
//! 1. Live starts → resolve its preferences folder, watch it, and start a session unless
//!    the open set is already saved.
//! 2. While an untitled set is open → snapshot Live's recovery files after changes settle.
//!    Changes are found from file events and from a content check every `poll_secs`
//!    (Live writes Undo/0.band without the OS always reporting it). A hard-link shadow
//!    keeps Live's final writes after Live deletes its files.
//! 3. A manual save (CrashRecoveryInfo.cfg now names a real .als) → delete the session.
//!    A new untitled set (File → New) → start a new session.
//! 4. Live exits without a save → final snapshot from the shadow; if Live's own recovery
//!    files are gone (clean quit), put the snapshot back so Live offers recovery.
//!    If they are still there, Live crashed and will recover by itself.
//! 5. The janitor deletes sessions older than the retention period, hourly.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use serde::Serialize;

use crate::config::Settings;
use crate::fingerprint::{self, Fingerprint};
use crate::janitor;
use crate::live;
use crate::logfile::LogFile;
use crate::prefs;
use crate::restore::{self, RestoreOutcome};
use crate::savesignal::{self, SaveState};
use crate::session::{now_unix, Session, SessionState};
use crate::shadow::Shadow;
use crate::snapshot;

const JANITOR_INTERVAL: Duration = Duration::from_secs(3600);
const TICK: Duration = Duration::from_millis(250);

/// What the tray shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Status {
    /// Live is not running.
    Idle,
    /// An untitled set is open and being protected.
    Protecting {
        session_id: String,
        snapshots: usize,
    },
    /// The open set has been saved; Live's own backups apply.
    SavedSet { path: String },
    /// Something prevents protection (shown to the user).
    Problem { message: String },
}

impl Status {
    pub fn summary(&self) -> String {
        match self {
            Status::Idle => "Waiting for Ableton Live".into(),
            Status::Protecting { snapshots: 0, .. } => "Protecting unsaved set".into(),
            Status::Protecting { snapshots, .. } => {
                format!(
                    "Protecting unsaved set ({snapshots} snapshot{})",
                    if *snapshots == 1 { "" } else { "s" }
                )
            }
            Status::SavedSet { .. } => "Set saved: Live's own backups apply".into(),
            Status::Problem { message } => format!("Problem: {message}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineEvent {
    Status(Status),
    SnapshotTaken {
        session_id: String,
        count: usize,
    },
    SaveDetected {
        path: String,
    },
    /// Live exited without a save. `restored` says whether Live will offer recovery.
    UnsavedExit {
        session_id: String,
        restored: bool,
        detail: String,
    },
    /// Live crashed; its own recovery will run. A copy is kept in the session.
    LiveCrashed {
        session_id: String,
    },
}

pub struct EngineConfig {
    pub sessions_root: PathBuf,
    pub log_file: Option<PathBuf>,
    /// Use this preferences folder instead of the newest Live 12 one (tests, diagnostics).
    pub prefs_override: Option<PathBuf>,
    pub settings: Settings,
    pub live_check_interval: Duration,
    /// Replaces the real "is Live running?" check (tests).
    pub live_probe: Option<Box<dyn Fn() -> bool + Send>>,
}

impl EngineConfig {
    pub fn new(sessions_root: PathBuf, log_file: Option<PathBuf>, settings: Settings) -> Self {
        Self {
            sessions_root,
            log_file,
            prefs_override: None,
            settings,
            live_check_interval: Duration::from_secs(2),
            live_probe: None,
        }
    }
}

enum Command {
    UpdateSettings(Settings),
    Shutdown,
}

pub struct EngineHandle {
    tx: Sender<Command>,
    join: Option<JoinHandle<()>>,
}

impl EngineHandle {
    pub fn update_settings(&self, settings: Settings) {
        let _ = self.tx.send(Command::UpdateSettings(settings));
    }

    /// Stop the engine and wait for it. An active session is kept on disk.
    pub fn shutdown(mut self) {
        let _ = self.tx.send(Command::Shutdown);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

impl Drop for EngineHandle {
    fn drop(&mut self) {
        let _ = self.tx.send(Command::Shutdown);
    }
}

pub fn spawn<F>(mut config: EngineConfig, on_event: F) -> EngineHandle
where
    F: Fn(EngineEvent) + Send + 'static,
{
    let (tx, rx) = mpsc::channel();
    let probe = config
        .live_probe
        .take()
        .unwrap_or_else(|| Box::new(live::live_running));
    let join = thread::Builder::new()
        .name("aas-engine".into())
        .spawn(move || Engine::new(config, probe, Box::new(on_event)).run(rx))
        .expect("failed to start engine thread");
    EngineHandle {
        tx,
        join: Some(join),
    }
}

struct Active {
    session: Session,
    shadow: Option<Shadow>,
}

struct Engine {
    cfg: EngineConfig,
    probe: Box<dyn Fn() -> bool + Send>,
    emit: Box<dyn Fn(EngineEvent) + Send>,
    log: LogFile,
    running: bool,
    prefs: Option<PathBuf>,
    watcher: Option<RecommendedWatcher>,
    fs_rx: Option<Receiver<notify::Result<notify::Event>>>,
    active: Option<Active>,
    save_state: SaveState,
    last_fp: Fingerprint,
    dirty_since: Option<Instant>,
    status: Option<Status>,
    last_live_check: Option<Instant>,
    last_poll: Instant,
    last_janitor: Option<Instant>,
}

impl Engine {
    fn new(
        cfg: EngineConfig,
        probe: Box<dyn Fn() -> bool + Send>,
        emit: Box<dyn Fn(EngineEvent) + Send>,
    ) -> Self {
        let log = LogFile::new(cfg.log_file.clone());
        Self {
            cfg,
            probe,
            emit,
            log,
            running: false,
            prefs: None,
            watcher: None,
            fs_rx: None,
            active: None,
            save_state: SaveState::Unknown,
            last_fp: Fingerprint::new(),
            dirty_since: None,
            status: None,
            last_live_check: None,
            last_poll: Instant::now(),
            last_janitor: None,
        }
    }

    fn run(mut self, rx: Receiver<Command>) {
        self.log.line(&format!(
            "engine started; sessions in {}",
            self.cfg.sessions_root.display()
        ));
        self.set_status(Status::Idle);
        loop {
            match rx.recv_timeout(TICK) {
                Ok(Command::Shutdown) | Err(RecvTimeoutError::Disconnected) => break,
                Ok(Command::UpdateSettings(settings)) => {
                    self.log.line(&format!("settings updated: {settings:?}"));
                    self.cfg.settings = settings;
                    self.last_janitor = None;
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
            self.tick();
        }
        self.log.line("engine stopped");
    }

    fn tick(&mut self) {
        if self
            .last_janitor
            .is_none_or(|t| t.elapsed() >= JANITOR_INTERVAL)
        {
            self.last_janitor = Some(Instant::now());
            self.run_janitor();
        }
        if self
            .last_live_check
            .is_none_or(|t| t.elapsed() >= self.cfg.live_check_interval)
        {
            self.last_live_check = Some(Instant::now());
            let now_running = (self.probe)();
            if now_running != self.running {
                self.running = now_running;
                if now_running {
                    self.on_live_start();
                } else {
                    self.on_live_exit();
                }
            }
        }
        self.drain_fs_events();
        if self.running
            && self.prefs.is_some()
            && self.last_poll.elapsed() >= Duration::from_secs(self.cfg.settings.poll_secs)
        {
            self.last_poll = Instant::now();
            self.poll();
        }
        self.snapshot_if_settled();
    }

    // ----- helpers -------------------------------------------------------------------

    fn set_status(&mut self, status: Status) {
        if self.status.as_ref() != Some(&status) {
            self.status = Some(status.clone());
            (self.emit)(EngineEvent::Status(status));
        }
    }

    fn resolve_prefs(&self) -> Option<PathBuf> {
        self.cfg
            .prefs_override
            .clone()
            .or_else(prefs::newest_live12)
    }

    fn watch(&mut self, prefs_dir: &Path) {
        self.watcher = None;
        self.fs_rx = None;
        let (tx, rx) = mpsc::channel();
        let result = notify::recommended_watcher(tx).and_then(|mut w| {
            w.watch(prefs_dir, RecursiveMode::Recursive)?;
            Ok(w)
        });
        match result {
            Ok(w) => {
                self.watcher = Some(w);
                self.fs_rx = Some(rx);
            }
            Err(e) => self.log.line(&format!(
                "file watcher unavailable, using content checks only: {e}"
            )),
        }
    }

    fn run_janitor(&mut self) {
        let keep = self.active.as_ref().map(|a| a.session.info.id.clone());
        let retention = Duration::from_secs(self.cfg.settings.retention_hours * 3600);
        for id in janitor::clean(&self.cfg.sessions_root, retention, keep.as_deref()) {
            self.log
                .line(&format!("janitor: deleted expired session {id}"));
        }
    }

    // ----- Live start / exit ---------------------------------------------------------

    fn on_live_start(&mut self) {
        self.log.line("Live started");
        let Some(prefs_dir) = self.resolve_prefs() else {
            self.log.line("no Live 12 preferences folder found");
            self.set_status(Status::Problem {
                message: "No Live 12 preferences folder found".into(),
            });
            return;
        };
        self.log
            .line(&format!("using preferences folder {}", prefs_dir.display()));
        self.watch(&prefs_dir);
        self.save_state = savesignal::read_state(&prefs_dir);
        self.last_fp = fingerprint::fingerprint(&prefs_dir, &[]);
        self.last_poll = Instant::now();
        self.prefs = Some(prefs_dir);
        match self.save_state.clone() {
            SaveState::Saved(path) => {
                self.log
                    .line(&format!("opened set is already saved: {path}"));
                self.set_status(Status::SavedSet { path });
            }
            _ => self.start_session(),
        }
    }

    fn start_session(&mut self) {
        let Some(prefs_dir) = self.prefs.clone() else {
            return;
        };
        let session = match Session::create(
            &self.cfg.sessions_root,
            &prefs::version_of(&prefs_dir),
            &prefs_dir,
        ) {
            Ok(s) => s,
            Err(e) => {
                self.log.line(&format!("cannot create session folder: {e}"));
                self.set_status(Status::Problem {
                    message: format!("Cannot create session folder: {e}"),
                });
                return;
            }
        };
        let shadow = match Shadow::new(&session.shadow_root())
            .and_then(|s| s.refresh(&prefs_dir, &[]).map(|_| s))
        {
            Ok(s) => Some(s),
            Err(e) => {
                self.log.line(&format!(
                    "hard-link shadow disabled ({e}); final writes before quit may be missed"
                ));
                None
            }
        };
        let id = session.info.id.clone();
        self.log.line(&format!("session {id} started"));
        self.active = Some(Active { session, shadow });
        self.dirty_since = Some(Instant::now()); // first snapshot once things settle
        self.set_status(Status::Protecting {
            session_id: id,
            snapshots: 0,
        });
    }

    fn on_live_exit(&mut self) {
        self.log.line("Live exited");
        self.watcher = None;
        self.fs_rx = None;
        self.dirty_since = None;
        self.save_state = SaveState::Unknown;
        let prefs_dir = self.prefs.take();
        if let Some(active) = self.active.take() {
            self.finish_session(active, prefs_dir.as_deref());
        }
        self.set_status(Status::Idle);
    }

    fn finish_session(&mut self, mut active: Active, prefs_dir: Option<&Path>) {
        let id = active.session.info.id.clone();

        // The save event can arrive together with Live deleting its files on quit
        // ("Save" in the quit dialog). The shadow still has the final CrashRecoveryInfo.cfg.
        if let Some(shadow) = &active.shadow {
            if let SaveState::Saved(path) = savesignal::read_state(shadow.current()) {
                self.log.line(&format!(
                    "set was saved just before quitting ({path}); deleting session {id}"
                ));
                drop(active.shadow.take());
                if let Err(e) = active.session.delete() {
                    self.log
                        .line(&format!("could not delete session {id}: {e}"));
                }
                (self.emit)(EngineEvent::SaveDetected { path });
                return;
            }
        }

        if let Some(shadow) = active.shadow.take() {
            match snapshot::take_snapshot(
                shadow.current(),
                &active.session.snapshots_dir(),
                &[],
                "final",
            ) {
                Ok(_) => self.log.line(&format!(
                    "session {id}: final snapshot taken from the shadow"
                )),
                Err(e) => self
                    .log
                    .line(&format!("session {id}: no final snapshot ({e})")),
            }
            if let Err(e) = shadow.clear() {
                self.log
                    .line(&format!("session {id}: could not clear shadow: {e}"));
            }
        }
        let _ = snapshot::prune_snapshots(
            &active.session.snapshots_dir(),
            self.cfg.settings.max_snapshots,
        );
        active.session.refresh_snapshot_count();
        active.session.info.ended_unix = Some(now_unix());

        let crashed = prefs_dir.is_some_and(|p| !prefs::present_recovery_items(p, &[]).is_empty());
        if crashed {
            active.session.info.state = SessionState::Crashed;
            self.save_session(&active.session);
            self.log.line(&format!(
                "session {id}: Live's recovery files are still present (crash); Live will recover"
            ));
            (self.emit)(EngineEvent::LiveCrashed { session_id: id });
            return;
        }

        active.session.info.state = SessionState::EndedUnsaved;
        let (restored, detail) = match prefs_dir {
            _ if !self.cfg.settings.auto_restore => (
                false,
                "Automatic restore is off. Use \"Restore last unsaved session\" to recover it."
                    .to_string(),
            ),
            None => (false, "Live's preferences folder is unknown.".to_string()),
            Some(p) => match restore::restore_session(&active.session, p, (self.probe)()) {
                Ok(outcome @ RestoreOutcome::Restored { .. }) => (true, outcome.describe()),
                Ok(outcome) => (false, outcome.describe()),
                Err(e) => (false, format!("Restore failed: {e}")),
            },
        };
        if restored {
            active.session.info.state = SessionState::Restored;
        }
        self.save_session(&active.session);
        self.log.line(&format!(
            "session {id}: unsaved exit; restored={restored}; {detail}"
        ));
        (self.emit)(EngineEvent::UnsavedExit {
            session_id: id,
            restored,
            detail,
        });
    }

    fn save_session(&self, session: &Session) {
        if let Err(e) = session.save() {
            self.log.line(&format!(
                "session {}: could not write session.json: {e}",
                session.info.id
            ));
        }
    }

    // ----- change detection ----------------------------------------------------------

    fn drain_fs_events(&mut self) {
        let (Some(rx), Some(prefs_dir)) = (self.fs_rx.as_ref(), self.prefs.as_ref()) else {
            return;
        };
        let mut recovery_changed = false;
        let mut cri_changed = false;
        while let Ok(result) = rx.try_recv() {
            let Ok(event) = result else { continue };
            for path in &event.paths {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                if prefs::is_transient(&name) {
                    continue;
                }
                let rel = prefs::rel_string(prefs_dir, path);
                if prefs::is_recovery_rel(&rel, &[]) {
                    recovery_changed = true;
                    cri_changed |= rel == "CrashRecoveryInfo.cfg";
                }
            }
        }
        if recovery_changed {
            self.dirty_since = Some(Instant::now());
            self.refresh_shadow();
        }
        if cri_changed {
            self.check_save_state();
        }
    }

    fn poll(&mut self) {
        self.maybe_switch_prefs();
        let Some(prefs_dir) = self.prefs.clone() else {
            return;
        };
        let fp = fingerprint::fingerprint(&prefs_dir, &[]);
        if !fingerprint::changed(&self.last_fp, &fp).is_empty() {
            self.dirty_since = Some(Instant::now());
        }
        self.last_fp = fp;
        self.refresh_shadow();
        self.check_save_state();
    }

    /// The first launch after a Live update can create a newer "Live 12.x.y" folder after
    /// the engine has already picked the old one. Switch while no recovery data is in the
    /// old folder.
    fn maybe_switch_prefs(&mut self) {
        if self.cfg.prefs_override.is_some() {
            return;
        }
        let (Some(current), Some(newest)) = (self.prefs.clone(), prefs::newest_live12()) else {
            return;
        };
        if newest == current || !prefs::present_recovery_items(&current, &[]).is_empty() {
            return;
        }
        self.log.line(&format!(
            "switching to newer preferences folder {}",
            newest.display()
        ));
        self.watch(&newest);
        self.prefs = Some(newest.clone());
        if let Some(active) = self.active.as_mut() {
            active.session.info.prefs_dir = newest.clone();
            active.session.info.live_version = prefs::version_of(&newest);
            let session = active.session.clone();
            self.save_session(&session);
        }
    }

    fn refresh_shadow(&mut self) {
        let Some(prefs_dir) = self.prefs.clone() else {
            return;
        };
        let Some(active) = self.active.as_mut() else {
            return;
        };
        let Some(shadow) = active.shadow.as_ref() else {
            return;
        };
        if let Err(e) = shadow.refresh(&prefs_dir, &[]) {
            active.shadow = None;
            self.log.line(&format!("hard-link shadow disabled ({e})"));
        }
    }

    fn check_save_state(&mut self) {
        let Some(prefs_dir) = self.prefs.as_ref() else {
            return;
        };
        let state = savesignal::read_state(prefs_dir);
        if state == self.save_state {
            return;
        }
        self.save_state = state.clone();
        match state {
            SaveState::Saved(path) => {
                self.log.line(&format!("manual save detected: {path}"));
                self.dirty_since = None;
                if let Some(mut active) = self.active.take() {
                    let id = active.session.info.id.clone();
                    drop(active.shadow.take());
                    match active.session.delete() {
                        Ok(()) => self
                            .log
                            .line(&format!("session {id} deleted after manual save")),
                        Err(e) => self
                            .log
                            .line(&format!("could not delete session {id}: {e}")),
                    }
                }
                (self.emit)(EngineEvent::SaveDetected { path: path.clone() });
                self.set_status(Status::SavedSet { path });
            }
            SaveState::Unsaved { .. } => {
                if self.active.is_none() && self.running {
                    self.log.line("new untitled set");
                    self.start_session();
                }
            }
            SaveState::Unknown => {}
        }
    }

    fn snapshot_if_settled(&mut self) {
        let Some(since) = self.dirty_since else {
            return;
        };
        if !self.running || since.elapsed() < Duration::from_secs(self.cfg.settings.settle_secs) {
            return;
        }
        self.dirty_since = None;
        let Some(prefs_dir) = self.prefs.clone() else {
            return;
        };
        let Some(active) = self.active.as_mut() else {
            return;
        };
        if prefs::present_recovery_items(&prefs_dir, &[]).is_empty() {
            return;
        }
        let dir = active.session.snapshots_dir();
        match snapshot::take_snapshot(&prefs_dir, &dir, &[], "auto") {
            Ok(_) => {
                let _ = snapshot::prune_snapshots(&dir, self.cfg.settings.max_snapshots);
                active.session.refresh_snapshot_count();
                active.session.info.last_snapshot_unix = Some(now_unix());
                let session = active.session.clone();
                self.save_session(&session);
                let (session_id, count) = (session.info.id, session.info.snapshot_count);
                (self.emit)(EngineEvent::SnapshotTaken {
                    session_id: session_id.clone(),
                    count,
                });
                self.set_status(Status::Protecting {
                    session_id,
                    snapshots: count,
                });
            }
            Err(e) => self.log.line(&format!("snapshot failed: {e}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::list_sessions;
    use std::fs;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    const TEMPLATE: &str = "/Applications/Ableton Live 12 Suite.app/Contents/App-Resources/Builtin/Templates/DefaultLiveSet.als";

    struct Harness {
        prefs: tempfile::TempDir,
        root: tempfile::TempDir,
        running: Arc<AtomicBool>,
        events: Arc<Mutex<Vec<EngineEvent>>>,
        handle: Option<EngineHandle>,
    }

    impl Harness {
        fn start(auto_restore: bool) -> Self {
            // Session root inside the same temp area so hard links work.
            let prefs = tempfile::tempdir().unwrap();
            let root = tempfile::tempdir().unwrap();
            let running = Arc::new(AtomicBool::new(false));
            let events = Arc::new(Mutex::new(Vec::new()));
            let settings = Settings {
                poll_secs: 1,
                settle_secs: 0,
                auto_restore,
                ..Settings::default()
            };
            let mut cfg = EngineConfig::new(root.path().to_path_buf(), None, settings);
            cfg.prefs_override = Some(prefs.path().to_path_buf());
            cfg.live_check_interval = Duration::from_millis(50);
            let probe = running.clone();
            cfg.live_probe = Some(Box::new(move || probe.load(Ordering::SeqCst)));
            let sink = events.clone();
            let handle = spawn(cfg, move |e| sink.lock().unwrap().push(e));
            Harness {
                prefs,
                root,
                running,
                events,
                handle: Some(handle),
            }
        }

        /// What Live does at launch with an untitled set.
        fn live_launch(&self) {
            let p = self.prefs.path();
            fs::create_dir_all(p.join("Undo")).unwrap();
            fs::create_dir_all(p.join("BaseFiles")).unwrap();
            fs::write(p.join("BaseFiles/DefaultLiveSet.als"), b"template").unwrap();
            fs::write(p.join("Undo/0.band"), b"edit1").unwrap();
            fs::write(p.join("CrashDetection.cfg"), b"running").unwrap();
            fs::write(
                p.join("CrashRecoveryInfo.cfg"),
                format!("\x00S{TEMPLATE}\x00"),
            )
            .unwrap();
            self.running.store(true, Ordering::SeqCst);
        }

        /// What Live does on a clean quit: delete every recovery file, then exit.
        fn live_quit_clean(&self) {
            let p = self.prefs.path();
            for item in ["Undo", "BaseFiles"] {
                let _ = fs::remove_dir_all(p.join(item));
            }
            for item in ["CrashRecoveryInfo.cfg", "CrashDetection.cfg"] {
                let _ = fs::remove_file(p.join(item));
            }
            self.running.store(false, Ordering::SeqCst);
        }

        fn wait_for(&self, what: &str, pred: impl Fn(&[EngineEvent]) -> bool) {
            let deadline = Instant::now() + Duration::from_secs(10);
            while Instant::now() < deadline {
                if pred(&self.events.lock().unwrap()) {
                    return;
                }
                thread::sleep(Duration::from_millis(50));
            }
            panic!(
                "timed out waiting for {what}; events: {:?}",
                self.events.lock().unwrap()
            );
        }
    }

    impl Drop for Harness {
        fn drop(&mut self) {
            if let Some(h) = self.handle.take() {
                h.shutdown();
            }
        }
    }

    #[test]
    fn unsaved_quit_is_snapshotted_and_restored() {
        let h = Harness::start(true);
        h.live_launch();
        h.wait_for("first snapshot", |e| {
            e.iter()
                .any(|e| matches!(e, EngineEvent::SnapshotTaken { .. }))
        });

        // An in-place edit after the last snapshot: only the shadow can catch it.
        use std::io::Write;
        let mut f = fs::OpenOptions::new()
            .append(true)
            .open(h.prefs.path().join("Undo/0.band"))
            .unwrap();
        f.write_all(b"+LAST EDIT").unwrap();
        drop(f);

        h.live_quit_clean();
        h.wait_for("unsaved exit", |e| {
            e.iter()
                .any(|e| matches!(e, EngineEvent::UnsavedExit { .. }))
        });

        let events = h.events.lock().unwrap().clone();
        assert!(
            events
                .iter()
                .any(|e| matches!(e, EngineEvent::UnsavedExit { restored: true, .. })),
            "{events:?}"
        );
        assert_eq!(
            fs::read(h.prefs.path().join("Undo/0.band")).unwrap(),
            b"edit1+LAST EDIT"
        );
        let sessions = list_sessions(h.root.path());
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].info.state, SessionState::Restored);
        assert_eq!(events.last(), Some(&EngineEvent::Status(Status::Idle)));
    }

    #[test]
    fn manual_save_deletes_session_and_new_set_starts_one() {
        let h = Harness::start(true);
        h.live_launch();
        h.wait_for("protecting", |e| {
            e.iter()
                .any(|e| matches!(e, EngineEvent::Status(Status::Protecting { .. })))
        });
        assert_eq!(list_sessions(h.root.path()).len(), 1);

        let saved = "/Users/u/Music/Song Project/Song.als";
        fs::write(
            h.prefs.path().join("CrashRecoveryInfo.cfg"),
            format!("\x00M{saved}\x00"),
        )
        .unwrap();
        h.wait_for("save detected", |e| {
            e.iter()
                .any(|e| matches!(e, EngineEvent::SaveDetected { .. }))
        });
        assert!(
            list_sessions(h.root.path()).is_empty(),
            "session must be deleted after a manual save"
        );

        // File → New Live Set: back to the template → a new session.
        fs::write(
            h.prefs.path().join("CrashRecoveryInfo.cfg"),
            format!("\x00S{TEMPLATE}\x00"),
        )
        .unwrap();
        h.wait_for("new session", |e| {
            let ids: std::collections::HashSet<_> = e
                .iter()
                .filter_map(|e| match e {
                    EngineEvent::Status(Status::Protecting { session_id, .. }) => Some(session_id),
                    _ => None,
                })
                .collect();
            ids.len() == 2
        });
        assert_eq!(list_sessions(h.root.path()).len(), 1);
    }

    #[test]
    fn crash_leaves_live_recovery_alone() {
        let h = Harness::start(true);
        h.live_launch();
        h.wait_for("first snapshot", |e| {
            e.iter()
                .any(|e| matches!(e, EngineEvent::SnapshotTaken { .. }))
        });
        h.running.store(false, Ordering::SeqCst); // killed: files stay
        h.wait_for("crash", |e| {
            e.iter()
                .any(|e| matches!(e, EngineEvent::LiveCrashed { .. }))
        });
        assert_eq!(
            list_sessions(h.root.path())[0].info.state,
            SessionState::Crashed
        );
        assert_eq!(
            fs::read(h.prefs.path().join("Undo/0.band")).unwrap(),
            b"edit1"
        );
    }

    #[test]
    fn auto_restore_off_keeps_session_without_restoring() {
        let h = Harness::start(false);
        h.live_launch();
        h.wait_for("first snapshot", |e| {
            e.iter()
                .any(|e| matches!(e, EngineEvent::SnapshotTaken { .. }))
        });
        h.live_quit_clean();
        h.wait_for("unsaved exit", |e| {
            e.iter().any(|e| {
                matches!(
                    e,
                    EngineEvent::UnsavedExit {
                        restored: false,
                        ..
                    }
                )
            })
        });
        assert!(!h.prefs.path().join("Undo").exists());
        assert_eq!(
            list_sessions(h.root.path())[0].info.state,
            SessionState::EndedUnsaved
        );
    }

    #[test]
    fn already_saved_set_is_not_protected() {
        let h = Harness::start(true);
        fs::write(
            h.prefs.path().join("CrashRecoveryInfo.cfg"),
            "\x00M/Users/u/Song.als\x00",
        )
        .unwrap();
        h.running.store(true, Ordering::SeqCst);
        h.wait_for("saved status", |e| {
            e.iter()
                .any(|e| matches!(e, EngineEvent::Status(Status::SavedSet { .. })))
        });
        assert!(list_sessions(h.root.path()).is_empty());
    }
}
