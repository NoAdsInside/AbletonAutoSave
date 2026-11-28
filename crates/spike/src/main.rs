//! Phase 0 feasibility spike for the Ableton Live auto-save companion.
//! See docs/phase0-test-procedure.md for how to run the experiments.

use std::collections::HashSet;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use clap::{Parser, Subcommand};
use notify::{RecursiveMode, Watcher};

use aas_core::fingerprint::Fingerprint;
use aas_core::savesignal::SaveState;
use aas_core::shadow::Shadow;
use aas_core::{fingerprint, live, prefs, savesignal, snapshot};

#[derive(Parser)]
#[command(
    version,
    about = "Inspect, watch, snapshot and restore Ableton Live 12 crash-recovery files"
)]
struct Cli {
    /// Override the Live preferences folder (default: newest Live 12 folder found)
    #[arg(long, global = true)]
    prefs: Option<PathBuf>,
    /// Extra item names to treat as recovery data (repeatable), if Phase 0 finds more
    #[arg(long = "extra", global = true)]
    extra: Vec<String>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// List Live 12 preference folders and whether Live is running
    Locate,
    /// Recursively list every file in the preferences folder with size and mtime
    Inventory,
    /// Log file changes in the preferences folder; optionally auto-snapshot
    Watch {
        /// Also append log lines to this file
        #[arg(long)]
        log: Option<PathBuf>,
        /// Take a snapshot into this folder after recovery files settle
        #[arg(long)]
        snapshot_to: Option<PathBuf>,
        /// Seconds without changes before a snapshot is taken
        #[arg(long, default_value_t = 5)]
        settle: u64,
        /// Number of snapshots to keep
        #[arg(long, default_value_t = 20)]
        keep: usize,
        /// Seconds between content checks of the recovery files while Live runs (0 = off).
        /// Catches changes the OS does not report.
        #[arg(long, default_value_t = 10)]
        poll: u64,
        /// Keep hard links to the recovery files in this folder (must be on the same disk,
        /// outside the preferences folder). When Live exits, a "final" snapshot is taken
        /// from it into --snapshot-to (or <shadow>/final).
        #[arg(long)]
        shadow: Option<PathBuf>,
    },
    /// Take one snapshot of the recovery items now
    Snapshot {
        #[arg(long, default_value = "spike-snapshots")]
        out: PathBuf,
    },
    /// Copy a snapshot back into the preferences folder (Live must be closed)
    Restore {
        /// Snapshot folder, or a folder of snapshots (the newest is used)
        from: PathBuf,
    },
    /// Print whether the open set is saved, according to CrashRecoveryInfo.cfg
    SaveState {
        /// Read this file instead of <prefs>/CrashRecoveryInfo.cfg
        #[arg(long)]
        file: Option<PathBuf>,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

type AnyResult<T> = Result<T, Box<dyn std::error::Error>>;

fn resolve_prefs(override_dir: Option<PathBuf>) -> AnyResult<PathBuf> {
    if let Some(dir) = override_dir {
        return Ok(dir);
    }
    let root =
        prefs::ableton_root().ok_or("unsupported OS: cannot find Ableton preferences root")?;
    let found =
        prefs::find_live12(&root).map_err(|e| format!("cannot read {}: {e}", root.display()))?;
    let newest = found
        .into_iter()
        .next()
        .ok_or("no Live 12 preferences folder found")?;
    Ok(newest.dir)
}

fn run(cli: Cli) -> AnyResult<()> {
    match cli.command {
        Command::Locate => locate(),
        Command::Inventory => {
            let dir = resolve_prefs(cli.prefs)?;
            println!("# {}", dir.display());
            for e in prefs::inventory(&dir)? {
                let age = e
                    .modified
                    .and_then(|m| SystemTime::now().duration_since(m).ok())
                    .map(|d| format!("{}s ago", d.as_secs()))
                    .unwrap_or_else(|| "?".into());
                let kind = if e.is_dir { "dir " } else { "file" };
                println!(
                    "{kind}\t{:>12}\t{age:>12}\t{}",
                    e.size,
                    e.relative.display()
                );
            }
            Ok(())
        }
        Command::Watch {
            log,
            snapshot_to,
            settle,
            keep,
            poll,
            shadow,
        } => {
            let dir = resolve_prefs(cli.prefs)?;
            let opts = WatchOpts {
                snapshot_to,
                settle: Duration::from_secs(settle),
                keep,
                poll: (poll > 0).then(|| Duration::from_secs(poll)),
                shadow,
            };
            watch(&dir, log, opts, &cli.extra)
        }
        Command::Snapshot { out } => {
            let dir = resolve_prefs(cli.prefs)?;
            let (snap, files) = snapshot::take_snapshot(&dir, &out, &cli.extra, "manual")?;
            println!(
                "snapshot written to {} ({} files)",
                snap.display(),
                files.len()
            );
            Ok(())
        }
        Command::Restore { from } => restore(cli.prefs, from, &cli.extra),
        Command::SaveState { file } => {
            let state = match file {
                Some(f) => savesignal::read_state_file(&f),
                None => savesignal::read_state(&resolve_prefs(cli.prefs)?),
            };
            println!("{state}");
            Ok(())
        }
    }
}

fn restore(prefs_override: Option<PathBuf>, from: PathBuf, extra: &[String]) -> AnyResult<()> {
    let dir = resolve_prefs(prefs_override)?;
    let snap = if from.join("manifest.txt").exists() {
        from
    } else {
        snapshot::latest_snapshot(&from)?.ok_or("no snapshots found")?
    };
    match snapshot::restore_snapshot(&snap, &dir, live::live_running(), extra)? {
        Ok(items) => {
            println!("restored {} item(s) from {}:", items.len(), snap.display());
            for i in items {
                println!("  {}", i.display());
            }
            println!("Now launch Live and check whether it offers to recover the set.");
            Ok(())
        }
        Err(snapshot::RestoreRefusal::LiveRunning) => {
            Err("Live is running; quit Live before restoring".into())
        }
        Err(snapshot::RestoreRefusal::RecoveryPending(items)) => Err(format!(
            "recovery data already present (Live may have crashed; let Live recover it first): {items:?}"
        )
        .into()),
    }
}

fn locate() -> AnyResult<()> {
    let root = prefs::ableton_root().ok_or("unsupported OS")?;
    println!("Ableton root: {}", root.display());
    let found = prefs::find_live12(&root).unwrap_or_default();
    if found.is_empty() {
        println!("No Live 12 preference folders found.");
    }
    for (i, p) in found.iter().enumerate() {
        let marker = if i == 0 {
            " (newest, used by default)"
        } else {
            ""
        };
        println!("Live {}{marker}: {}", p.version, p.dir.display());
        for item in prefs::present_recovery_items(&p.dir, &[]) {
            println!("    recovery item present: {}", item.display());
        }
    }
    println!("Live running: {}", live::live_running());
    Ok(())
}

struct Logger {
    start: Instant,
    file: Option<File>,
}

impl Logger {
    fn line(&mut self, msg: &str) {
        let wall = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let text = format!("{wall}\t+{:.1}s\t{msg}", self.start.elapsed().as_secs_f64());
        println!("{text}");
        if let Some(f) = self.file.as_mut() {
            let _ = writeln!(f, "{text}");
        }
    }
}

struct WatchOpts {
    snapshot_to: Option<PathBuf>,
    settle: Duration,
    keep: usize,
    poll: Option<Duration>,
    shadow: Option<PathBuf>,
}

/// All mutable state of a watch run.
struct WatchSession<'a> {
    dir: &'a Path,
    extra: &'a [String],
    opts: WatchOpts,
    log: Logger,
    shadow: Option<Shadow>,
    running: bool,
    /// Fingerprint at the last content poll.
    last_fp: Fingerprint,
    /// Fingerprint of the last snapshot taken (to compare with the final snapshot).
    last_snap_fp: Option<Fingerprint>,
    /// Recovery files the OS reported changes for since the last content poll.
    evented: HashSet<String>,
    save_state: SaveState,
    dirty_since: Option<Instant>,
}

impl WatchSession<'_> {
    fn check_save_state(&mut self) {
        let state = savesignal::read_state(self.dir);
        if state != self.save_state {
            self.log.line(&format!("SAVE-SIGNAL\t{state}"));
            self.save_state = state;
        }
    }

    fn refresh_shadow(&mut self) {
        let Some(shadow) = self.shadow.as_ref() else {
            return;
        };
        match shadow.refresh(self.dir, self.extra) {
            Ok(r) => {
                for rel in &r.linked {
                    self.log.line(&format!("SHADOW-LINK\t{rel}"));
                }
                for rel in &r.pruned {
                    self.log.line(&format!("SHADOW-PRUNE\t{rel}"));
                }
            }
            Err(e) => {
                self.log.line(&format!(
                    "SHADOW FAILED\t{e}\t(shadow disabled; is the shadow folder on the same disk as Live's preferences?)"
                ));
                self.shadow = None;
            }
        }
    }

    fn on_event(&mut self, kind: &notify::EventKind, path: &Path) {
        let rel = prefs::rel_string(self.dir, path);
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if prefs::is_transient(&name) {
            return; // Live's write-then-rename temp files: pure noise in the log
        }
        let size = std::fs::metadata(path)
            .map(|m| m.len().to_string())
            .unwrap_or("-".into());
        let recovery = prefs::is_recovery_rel(&rel, self.extra);
        self.log.line(&format!(
            "{kind:?}\t{rel}\tsize={size}{}",
            if recovery { "\t[recovery]" } else { "" }
        ));
        if recovery {
            self.evented.insert(rel.clone());
            self.dirty_since = Some(Instant::now());
            self.refresh_shadow();
            if rel == "CrashRecoveryInfo.cfg" {
                self.check_save_state();
            }
        }
    }

    fn poll_content(&mut self) {
        let fp = fingerprint::fingerprint(self.dir, self.extra);
        let changed = fingerprint::changed(&self.last_fp, &fp);
        for rel in &changed {
            let seen = if self.evented.contains(rel) {
                "event-seen"
            } else {
                "NO-EVENT"
            };
            self.log
                .line(&format!("POLL-CHANGE\t{rel}\t{}\t{seen}", fp[rel]));
        }
        if !changed.is_empty() {
            self.dirty_since = Some(Instant::now());
        }
        self.last_fp = fp;
        self.evented.clear();
        self.refresh_shadow();
        self.check_save_state();
    }

    fn snapshot_if_settled(&mut self) {
        let (Some(out), Some(since)) = (self.opts.snapshot_to.clone(), self.dirty_since) else {
            return;
        };
        if !self.running || since.elapsed() < self.opts.settle {
            return;
        }
        self.dirty_since = None;
        match snapshot::take_snapshot(self.dir, &out, self.extra, "auto") {
            Ok((path, files)) => {
                self.log.line(&format!("SNAPSHOT\t{}", path.display()));
                self.last_snap_fp = Some(files);
                if let Err(e) = snapshot::prune_snapshots(&out, self.opts.keep) {
                    self.log.line(&format!("prune error: {e}"));
                }
            }
            Err(e) => self.log.line(&format!("SNAPSHOT FAILED\t{e}")),
        }
    }

    /// Live has exited: snapshot the shadow (final contents) and compare with the last snapshot.
    fn on_live_exit(&mut self) {
        self.dirty_since = None;
        let Some(shadow) = self.shadow.as_ref() else {
            return;
        };
        let out = self
            .opts
            .snapshot_to
            .clone()
            .unwrap_or_else(|| self.opts.shadow.clone().expect("shadow set").join("final"));
        let result = snapshot::take_snapshot(shadow.current(), &out, self.extra, "final");
        let clear = shadow.clear();
        match result {
            Ok((path, files)) => {
                self.log.line(&format!(
                    "FINAL-SNAPSHOT\t{}\t(taken from the shadow after Live exited)",
                    path.display()
                ));
                match &self.last_snap_fp {
                    None => self
                        .log
                        .line("FINAL-COMPARE\tno earlier snapshot to compare with"),
                    Some(last) => {
                        let diffs = fingerprint::changed(last, &files);
                        if diffs.is_empty() {
                            self.log.line("FINAL-COMPARE\tSAME as last snapshot");
                        }
                        for rel in diffs {
                            let before = last
                                .get(&rel)
                                .map(|p| p.to_string())
                                .unwrap_or("absent".into());
                            self.log.line(&format!(
                                "FINAL-DIFF\t{rel}\tlast: {before}\tfinal: {}",
                                files[&rel]
                            ));
                        }
                    }
                }
            }
            Err(e) => self.log.line(&format!("FINAL-SNAPSHOT FAILED\t{e}")),
        }
        if let Err(e) = clear {
            self.log.line(&format!("shadow clear error: {e}"));
        }
    }

    fn on_live_start(&mut self) {
        self.last_fp = fingerprint::fingerprint(self.dir, self.extra);
        self.last_snap_fp = None;
        if let Some(shadow) = self.shadow.as_ref() {
            if let Err(e) = shadow.clear() {
                self.log.line(&format!("shadow clear error: {e}"));
            }
        }
        self.refresh_shadow();
    }
}

fn watch(dir: &Path, log: Option<PathBuf>, opts: WatchOpts, extra: &[String]) -> AnyResult<()> {
    let file = match log {
        Some(p) => Some(OpenOptions::new().create(true).append(true).open(p)?),
        None => None,
    };
    let shadow = match &opts.shadow {
        Some(root) => {
            let abs = std::path::absolute(root)?;
            if abs.starts_with(dir) {
                return Err("the shadow folder must be outside Live's preferences folder".into());
            }
            Some(Shadow::new(&abs)?)
        }
        None => None,
    };

    let (tx, rx) = mpsc::channel();
    let mut watcher = notify::recommended_watcher(tx)?;
    watcher.watch(dir, RecursiveMode::Recursive)?;

    let mut s = WatchSession {
        dir,
        extra,
        log: Logger {
            start: Instant::now(),
            file,
        },
        shadow,
        running: live::live_running(),
        last_fp: Fingerprint::new(),
        last_snap_fp: None,
        evented: HashSet::new(),
        save_state: SaveState::Unknown,
        dirty_since: None,
        opts,
    };
    s.log
        .line(&format!("watching {} (Ctrl+C to stop)", dir.display()));
    s.log.line(&format!(
        "options: snapshot_to={:?} settle={}s poll={} shadow={:?}",
        s.opts.snapshot_to,
        s.opts.settle.as_secs(),
        s.opts
            .poll
            .map(|p| format!("{}s", p.as_secs()))
            .unwrap_or("off".into()),
        s.opts.shadow
    ));
    s.log.line(&format!("live_running={}", s.running));
    s.save_state = savesignal::read_state(dir);
    s.log
        .line(&format!("SAVE-SIGNAL\t{}\t(at start)", s.save_state));
    if s.running {
        s.on_live_start();
    }

    let mut last_live_check = Instant::now();
    let mut last_content_poll = Instant::now();
    loop {
        match rx.recv_timeout(Duration::from_millis(500)) {
            Ok(Ok(event)) => {
                for path in &event.paths {
                    s.on_event(&event.kind, path);
                }
            }
            Ok(Err(e)) => s.log.line(&format!("watch error: {e}")),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return Err("watcher stopped".into()),
        }

        if last_live_check.elapsed() >= Duration::from_secs(2) {
            last_live_check = Instant::now();
            let now_running = live::live_running();
            if now_running != s.running {
                s.running = now_running;
                s.log.line(&format!("live_running={now_running}"));
                if now_running {
                    s.on_live_start();
                } else {
                    s.on_live_exit();
                }
            }
        }

        if let Some(interval) = s.opts.poll {
            if s.running && last_content_poll.elapsed() >= interval {
                last_content_poll = Instant::now();
                s.poll_content();
            }
        }

        s.snapshot_if_settled();
    }
}
