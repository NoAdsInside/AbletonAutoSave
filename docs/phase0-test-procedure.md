# Phase 0 — Feasibility Test Procedure

Purpose: prove, on macOS and Windows with Live 12, that Live's crash-recovery files can be copied during a session and put back after a clean "Don't Save" quit, so that Live offers to recover the set. Do not start Phase 1 until experiments 1–4 pass on both operating systems.

## Safety

- Use a test machine or test user account. The `restore` command writes into Live's preferences folder.
- Back up the whole `Live 12.x.x` preferences folder before you start:
  - macOS: `~/Library/Preferences/Ableton/Live 12.x.x/`
  - Windows: `%APPDATA%\Ableton\Live 12.x.x\Preferences\`
- Use only throwaway sets. Do not use client or production projects.

## Build

```sh
cargo build --release
# binary: target/release/aas-spike  (aas-spike.exe on Windows)
```

The tool uses the newest Live 12 preferences folder by default. Use `--prefs <dir>` to choose another one.

Run every experiment from a `phase0-output/` folder in the repository root. Git ignores this folder, so logs, inventories and snapshots of recovery files are never committed:

```sh
mkdir phase0-output && cd phase0-output
alias aas-spike=../target/release/aas-spike   # Windows (PowerShell): Set-Alias aas-spike ..\target\release\aas-spike.exe
```

Logs and snapshots can contain details of your sets (track names, file paths). Do not commit them or share them outside the project team.

## Experiments

Record the results in the table at the end. Attach the `--log` files.

### 1. Discover the real layout

1. Quit Live. Run `aas-spike locate` and `aas-spike inventory > idle.txt`.
2. Open Live with a new set. Add a track, a clip and some device changes.
3. Run `aas-spike inventory > active.txt` and compare it with `idle.txt`.

**Record:** which items appear only while a set is open. If any are not in `RECOVERY_ITEMS` (in `crates/spike/src/prefs.rs`), pass them with `--extra <name>` in later experiments.

### 2. Update frequency while editing

1. Run `aas-spike watch --log edit.log` and then start Live.
2. Edit an untitled set for 5 minutes with varied actions: add notes, change parameters, add devices, and record audio.

**Pass:** `[recovery]` lines appear soon after edits (within seconds).
**Record:** typical gap between edits and file changes; which files change.

### 3. Clean "Don't Save" quit and restore (the core test)

1. Run `aas-spike watch --log quit.log --snapshot-to snaps --settle 5`.
2. Start Live and edit a new untitled set for 3 minutes. Make the final edit easy to recognise, for example rename a track to "LAST EDIT".
3. Wait until a `SNAPSHOT` line appears after your last edit.
4. Quit Live and choose **Don't Save**.
5. Check `quit.log`: what happened to the recovery files on quit (deleted, truncated, left in place)?
6. Stop `watch`. Run `aas-spike restore snaps`.
7. Start Live.

**Pass:** Live offers to recover the set, and the recovered set contains "LAST EDIT".
**Fail paths:** no recovery prompt, a prompt but an empty or old set, or Live reports a corrupt recovery. Record which one happened.

### 4. Detecting a manual save

1. Run `aas-spike watch --log save.log`. Start Live, edit a new set, then use **File → Save As** to save it to a test folder.
2. In `save.log`, look for changes at the moment of saving to: `Preferences.cfg`, `CrashRecoveryInfo.cfg`, `BaseFiles/`, or anything else.
3. Run `aas-spike inventory` after the save and compare it with experiment 1.

**Pass:** at least one file changes on every manual save (first save and later saves) and does not change during normal editing.
**Record:** the file name and the kind of change. This becomes the SaveDetector signal.

### 5. File locking (Windows mainly)

During experiments 2 and 3, check the snapshot `manifest.txt` files for `copy_retries`, and the console for `retry` lines.

**Record:** whether copies ever needed retries or failed. Persistent failures mean we need Volume Shadow Copy or another approach.

### 6. A real crash must still work

1. Run `aas-spike watch --log crash.log --snapshot-to snaps`. Edit a set.
2. Force-kill Live (macOS: Activity Monitor → Force Quit; Windows: Task Manager → End task).
3. Run `aas-spike restore snaps`.

**Pass:** the tool refuses with "recovery data already present". Starting Live then shows its normal recovery prompt.

## Results template

| # | Experiment | macOS result | Windows result | Notes |
|---|------------|--------------|----------------|-------|
| 1 | Layout | | | items found: |
| 2 | Update frequency | | | |
| 3 | Don't Save → restore | PASS / FAIL | PASS / FAIL | |
| 4 | Save signal | | | signal: |
| 5 | Locking | | | retries: |
| 6 | Real crash untouched | | | |

Live version and edition tested: ______  OS versions: ______

## Decision

- 3 and 4 pass on both OSes → proceed to Phase 1 as planned.
- 3 fails → fallback: snapshot only the `.als` in `BaseFiles` and reopen it directly. This loses edits made since the base file was written. Review with stakeholders before continuing.
- 4 fails → consider detecting saves from the Live window title (macOS needs a permission prompt) and re-test.
