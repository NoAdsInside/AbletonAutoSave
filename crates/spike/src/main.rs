//! Phase 0 feasibility spike for the Ableton Live auto-save companion.
//! See docs/phase0-test-procedure.md for how to run the experiments.

mod live;
mod prefs;
mod snapshot;

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use clap::{Parser, Subcommand};
use notify::{RecursiveMode, Watcher};

#[derive(Parser)]
#[command(version, about = "Inspect, watch, snapshot and restore Ableton Live 12 crash-recovery files")]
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
    /// Log every file change in the preferences folder; optionally auto-snapshot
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
    let root = prefs::ableton_root().ok_or("unsupported OS: cannot find Ableton preferences root")?;
    let found = prefs::find_live12(&root)
        .map_err(|e| format!("cannot read {}: {e}", root.display()))?;
    let newest = found.into_iter().next().ok_or("no Live 12 preferences folder found")?;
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
                println!("{kind}\t{:>12}\t{age:>12}\t{}", e.size, e.relative.display());
            }
            Ok(())
        }
        Command::Watch { log, snapshot_to, settle, keep } => {
            let dir = resolve_prefs(cli.prefs)?;
            watch(&dir, log, snapshot_to, Duration::from_secs(settle), keep, &cli.extra)
        }
        Command::Snapshot { out } => {
            let dir = resolve_prefs(cli.prefs)?;
            let snap = snapshot::take_snapshot(&dir, &out, &cli.extra)?;
            println!("snapshot written to {}", snap.display());
            Ok(())
        }
        Command::Restore { from } => {
            let dir = resolve_prefs(cli.prefs)?;
            let snap = if from.join("manifest.txt").exists() {
                from
            } else {
                snapshot::latest_snapshot(&from)?.ok_or("no snapshots found")?
            };
            match snapshot::restore_snapshot(&snap, &dir, live::live_running(), &cli.extra)? {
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
        let marker = if i == 0 { " (newest, used by default)" } else { "" };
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
        let wall = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let text = format!("{wall}\t+{:.1}s\t{msg}", self.start.elapsed().as_secs_f64());
        println!("{text}");
        if let Some(f) = self.file.as_mut() {
            let _ = writeln!(f, "{text}");
        }
    }
}

fn is_recovery_path(dir: &Path, path: &Path, extra: &[String]) -> bool {
    let Ok(rel) = path.strip_prefix(dir) else { return false };
    let Some(first) = rel.components().next() else { return false };
    let first = first.as_os_str().to_string_lossy();
    prefs::RECOVERY_ITEMS.contains(&first.as_ref()) || extra.iter().any(|e| *e == first)
}

fn watch(
    dir: &Path,
    log: Option<PathBuf>,
    snapshot_to: Option<PathBuf>,
    settle: Duration,
    keep: usize,
    extra: &[String],
) -> AnyResult<()> {
    let file = match log {
        Some(p) => Some(OpenOptions::new().create(true).append(true).open(p)?),
        None => None,
    };
    let mut logger = Logger { start: Instant::now(), file };
    let (tx, rx) = mpsc::channel();
    let mut watcher = notify::recommended_watcher(tx)?;
    watcher.watch(dir, RecursiveMode::Recursive)?;
    logger.line(&format!("watching {} (Ctrl+C to stop)", dir.display()));

    let mut running = live::live_running();
    logger.line(&format!("live_running={running}"));
    let mut last_poll = Instant::now();
    let mut dirty_since: Option<Instant> = None;

    loop {
        match rx.recv_timeout(Duration::from_millis(500)) {
            Ok(Ok(event)) => {
                for path in &event.paths {
                    let size = std::fs::metadata(path).map(|m| m.len().to_string()).unwrap_or("-".into());
                    let recovery = is_recovery_path(dir, path, extra);
                    let rel = path.strip_prefix(dir).unwrap_or(path);
                    logger.line(&format!(
                        "{:?}\t{}\tsize={size}{}",
                        event.kind,
                        rel.display(),
                        if recovery { "\t[recovery]" } else { "" }
                    ));
                    if recovery {
                        dirty_since = Some(Instant::now());
                    }
                }
            }
            Ok(Err(e)) => logger.line(&format!("watch error: {e}")),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return Err("watcher stopped".into()),
        }

        if last_poll.elapsed() >= Duration::from_secs(2) {
            last_poll = Instant::now();
            let now_running = live::live_running();
            if now_running != running {
                running = now_running;
                logger.line(&format!("live_running={running}"));
            }
        }

        if let (Some(out), Some(since)) = (snapshot_to.as_ref(), dirty_since) {
            if since.elapsed() >= settle {
                dirty_since = None;
                match snapshot::take_snapshot(dir, out, extra) {
                    Ok(p) => {
                        logger.line(&format!("SNAPSHOT\t{}", p.display()));
                        if let Err(e) = snapshot::prune_snapshots(out, keep) {
                            logger.line(&format!("prune error: {e}"));
                        }
                    }
                    Err(e) => logger.line(&format!("SNAPSHOT FAILED\t{e}")),
                }
            }
        }
    }
}
