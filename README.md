# Ableton Auto-Save Companion

A background companion app for Windows and macOS (Ableton Live 12). It protects unsaved work from the moment Live launches.

While a set is open, the app copies Live's own crash-recovery files into a temporary session folder. If Live exits without a save, the app puts those files back so Live offers recovery on the next launch. When you save manually, the session folder is deleted. Any session folder left over is deleted after 24 hours. Live's native Save / Save As flow is never touched.

## Why not a VST?

A VST/AU plugin cannot save the host project. Neither the VST3 SDK nor Ableton's Live Object Model has a "save set" call. A companion app that reuses Live's built-in crash recovery is the only way to preserve the full set without changing the save dialog. See [docs/architecture-plan.md](docs/architecture-plan.md).

## Status

**Phase 0 — feasibility spike.** The project depends on undocumented Live behaviour, so it must be proven on real Live 12 installs before the main app is built. Run the experiments in [docs/phase0-test-procedure.md](docs/phase0-test-procedure.md).

| Phase | Scope | Status |
|-------|-------|--------|
| 0 | Feasibility spike (`aas-spike` CLI and test procedure) | macOS: passed (restore matches Live's crash recovery; save signal found). Windows: not yet run |
| 1 | Core engine: locate prefs, detect Live, snapshot, detect saves, cleanup | Not started |
| 2 | Restorer with safety checks | Not started |
| 3 | Tauri tray app and settings | Not started |
| 4 | Signed installers and CI for macOS and Windows | Not started |

## Repository layout

```
crates/spike/            aas-spike CLI for Phase 0
  src/prefs.rs           find Live 12 preference folders and recovery items
  src/live.rs            detect whether Live is running
  src/fingerprint.rs     content fingerprints (catch changes the OS does not report)
  src/shadow.rs          hard-link shadow that keeps Live's final writes after it quits
  src/savesignal.rs      detect a manual save from CrashRecoveryInfo.cfg
  src/snapshot.rs        snapshot, prune and restore (atomic, with safety checks)
  src/main.rs            CLI: locate | inventory | watch | snapshot | restore | save-state
docs/architecture-plan.md     approved architecture and phased plan
docs/phase0-test-procedure.md how to run the Phase 0 experiments
```

## Build and test

```sh
cargo build --release
cargo test
```

Requires Rust 1.89 or later. `.cargo/config.toml` makes Cargo choose dependency versions that work with that minimum.

## Spike usage

```sh
aas-spike locate                                   # list Live 12 prefs folders; is Live running?
aas-spike inventory                                # list every file in the prefs folder
aas-spike watch --log run.log --snapshot-to snaps --shadow shadow
                                                   # log changes, check contents every 10 s,
                                                   # snapshot after changes settle, and take a
                                                   # final snapshot from the shadow when Live exits
aas-spike snapshot --out snaps                     # one snapshot now
aas-spike restore snaps                            # restore newest snapshot (Live must be closed)
aas-spike save-state                               # SAVED <path> | UNSAVED | UNKNOWN
```

Key `watch` log lines:

| Line | Meaning |
|------|---------|
| `POLL-CHANGE ... NO-EVENT` | A recovery file changed and the OS sent no change event |
| `SAVE-SIGNAL` | The set's save state changed |
| `FINAL-SNAPSHOT` / `FINAL-DIFF` | Final contents captured after Live exited, and how they differ from the last snapshot |

`restore` refuses to run while Live is open or while Live has its own crash-recovery data pending.

**Warning:** `restore` writes into Live's preferences folder. Back that folder up first and use throwaway sets.
