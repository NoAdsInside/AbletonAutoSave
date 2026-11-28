# Ableton Live Auto-Save Companion — Plan

## Context
Ableton Live 12 only keeps Backup versions once a set has been saved, and it only recovers automatically after a crash. If a user works on an untitled set and quits cleanly, or clicks "Don't Save" by mistake, the work is lost. The goal is to protect work from the moment Live launches, without changing Live's native Save / Save As flow.

**Key constraint (research findings):** A VST/AU plugin cannot save the host project, and neither the VST3 SDK nor Ableton's Live Object Model (LOM) has a "save set" call. So the solution is a **background companion app** (Rust + Tauri, Windows and macOS, Live 12 only). It reuses the crash-recovery data that Live already writes to disk:

- macOS: `~/Library/Preferences/Ableton/Live 12.x.x/` → `BaseFiles/*.als`, `CrashRecoveryInfo.cfg`, `CrashDetection.cfg`, `Undo/` (`0.band`, `bands.cfg`), `Undo.lock` (confirmed in Phase 0, Live 12.4.16)
- Windows: `%APPDATA%\Ableton\Live 12.x.x\Preferences\` (same items)

Ableton documents a manual recovery procedure: put these files back into the version folder, and Live offers to recover the set on its next launch. We automate that procedure.

## Architecture
```
companion (tray / menu-bar app, starts at login)
 ├─ LiveDetector     – watches for the Live process starting and exiting (sysinfo crate)
 ├─ PrefsLocator     – finds the active "Live 12.x.x" prefs folder (newest version)
 ├─ SnapshotEngine   – watches the recovery files (notify crate) and also compares their contents every ~10 s
 │                     (Live writes Undo/0.band without the OS reporting it), copies them atomically into the
 │                     session dir, keeps the last N snapshots, and keeps a hard-link shadow so it can take a
 │                     final snapshot after Live deletes its files on quit
 ├─ SaveDetector     – reads CrashRecoveryInfo.cfg: a saved .als path means saved; only a template means unsaved
 ├─ Restorer         – after a non-saved exit, puts the latest snapshot back so Live shows "Recover?"
 └─ Janitor          – deletes the session dir after a manual save or after 24 h
Session dir: <app local data>/sessions/<id>/{session.json, snapshots/, shadow/}
  (macOS ~/Library/Application Support/io.github.noadsinside.abletonautosave, Windows %LOCALAPPDATA%\io.github.noadsinside.abletonautosave)
```

**Lifecycle**
1. Live starts → create the session dir and write `session.json` (start time, Live version, prefs path).
2. While Live runs → take a snapshot each time the recovery files change (after they settle).
3. Manual save detected → mark the session as saved and delete its dir. Live's own Backup feature takes over from here.
4. Live exits without a save → keep the dir. The Restorer re-seeds the files immediately while Live is closed, so the next launch offers recovery. The tray also offers "Restore last unsaved session".
5. Janitor runs at startup and every hour, and removes session dirs older than 24 h.

## Phases
**Phase 0 — Feasibility spike (must pass before building anything else)**
Run this on a Mac and a Windows machine with Live 12:
- Confirm that BaseFiles and the undo data change continuously while an untitled set is edited, and record the update frequency.
- Confirm what happens to these files on a clean "Don't Save" quit (deleted? when?), and whether snapshots copied before the quit restore correctly.
- Find a reliable manual-save signal. **Found on macOS:** `CrashRecoveryInfo.cfg` references the saved `.als` path after any save, and only the template before. `Preferences.cfg` was ruled out because Live rewrites it without saves.
- Test copying the files while Live holds them open (Windows file locks) → decide between shadow copy and retry-on-lock.

**macOS status:** putting files back works (Live offers recovery), but the first snapshots missed recent edits, so content polling and a hard-link shadow were added to the spike. If recent edits are still lost, and Live's own crash recovery loses the same edits, the companion can only match Live's crash recovery. Escalate to the user before going further. (Snapshotting only `BaseFiles/*.als` is not a useful fallback, because before the first save it is just the template.) Full results: `docs/phase0-test-procedure.md`.

**Phase 1 — Core engine (Rust library crate)**: PrefsLocator, LiveDetector, SnapshotEngine, SaveDetector, Janitor, with unit tests against fixture folders.
*Implemented in `crates/core`.* Change from the plan: sessions live in the app's local data folder rather than the OS temp folder. It is on the same disk as Live's preferences (needed for hard links), and the OS does not clear it on reboot, so a session survives a power cut within the retention period.

**Phase 2 — Restorer**: atomic restore (never overwrite recovery files that are already there, because that means Live crashed for real and has its own recovery pending), plus a confirmation prompt in the tray.
*Implemented in `crates/core/src/restore.rs`.* Change from the plan: there is no confirmation prompt. Restore runs automatically after a "Don't Save" quit (the "auto_restore" setting, on by default) and a notification reports it. Live's own recovery prompt is the confirmation step. With the setting off, "Restore last unsaved session" in the tray restores on demand.

**Phase 3 — Tauri shell**: tray icon (idle / protecting / unsaved session available), settings (retention hours, snapshot count, start at login), logs.
*Implemented in `crates/app`.* Status appears in the tray menu and tooltip rather than as separate icon variants. Also includes notifications, a single-instance guard, and a settings window that lists sessions.

**Phase 4 — Packaging**: macOS signed and notarised `.dmg` with a LaunchAgent for login start; Windows signed MSI or NSIS installer with a Run-key entry for login start. CI builds both in GitHub Actions.
*Implemented* (`tauri.conf.json`, `.github/workflows/`). Start at login uses tauri-plugin-autostart: a LaunchAgent on macOS and the Run registry key on Windows. Signing and notarisation run in CI only when the Apple secrets are configured; otherwise builds are ad-hoc signed (macOS) or unsigned (Windows). See `docs/building-and-releasing.md`.

**Optional later**: a Max for Live status device for the default template that pings the companion over localhost OSC/UDP.

## Risks
- The recovery file format is undocumented and may change in a Live update → detect the version and refuse to act on unknown layouts.
- Restoring at the wrong time could clash with Live's real crash recovery → only restore when Live is not running and no recovery files are present.
- Disk use (projects with large BaseFiles) → cap the snapshot count, and copy only changed files.

## Verification
- Phase 0 manual test script for each OS: new set → edit for 5 min → "Don't Save" quit → relaunch → the Recover dialog appears with the edits intact.
- Manual save → the session dir is deleted within seconds, and the native Save dialog is unchanged.
- Set the system clock forward or the retention to 1 min → the Janitor removes stale dirs.
- Real crash (kill -9 / Task Manager) → Live's native recovery still works and the companion does not interfere.
- Automated: Rust unit tests on fixture prefs folders, and CI builds for both targets.

## Sources
- Ableton: Recovering a Set manually after a crash — https://help.ableton.com/hc/en-us/articles/115001878844
- Ableton: Undo history file (Undo.lock in Live 12) — https://help.ableton.com/hc/en-us/articles/209769125
- Ableton: Backup Sets — https://help.ableton.com/hc/en-us/articles/360000377870-Backup-Sets
- Cycling '74: LOM reference (no save call) — https://docs.cycling74.com/max8/vignettes/live_object_model
- Cycling '74 forum: set path / save detection limits — https://cycling74.com/forums/topic/can-i-get-the-file-path-of-the-current-live-set-using-max-for-live
