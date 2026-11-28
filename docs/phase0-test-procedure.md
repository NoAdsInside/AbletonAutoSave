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

The `--shadow shadow` option keeps hard links to Live's recovery files in `phase0-output/shadow`. Hard links only work on the same disk as Live's preferences folder. The repository folder in your user folder is normally fine. If the log shows `SHADOW FAILED`, move the repository to your user folder on the system disk.

## Experiments

Record the results in the table at the end. Attach the `--log` files.

### 1. Discover the real layout

1. Quit Live. Run `aas-spike locate` and `aas-spike inventory > idle.txt`.
2. Open Live with a new set. Add a track, a clip and some device changes.
3. Run `aas-spike inventory > active.txt` and compare it with `idle.txt`.

**Record:** which items appear only while a set is open. If any are not in `RECOVERY_ITEMS` (in `crates/spike/src/prefs.rs`), pass them with `--extra <name>` in later experiments.

### 2. Update frequency while editing

1. Run `aas-spike watch --log edit.log --shadow shadow` and then start Live.
2. Edit an untitled set for 5 minutes with varied actions: add notes, change parameters, add devices, and record audio.

**Look for:**
- `POLL-CHANGE ... NO-EVENT` lines. A recovery file's contents changed but the OS sent no change event. The content check runs every 10 s (`--poll`). This is how we tell whether Live writes `Undo/0.band` without the OS reporting it.
- `SHADOW-LINK` lines. The shadow re-linked a file, which means Live replaced it with a new file.

**Pass:** recovery-file changes (event or `POLL-CHANGE`) appear within about 10 s of edits.
**Record:** typical gap between edits and changes; whether changes are `event-seen` or `NO-EVENT`.

### 3. Clean "Don't Save" quit and restore (the core test)

1. Run `aas-spike watch --log quit.log --snapshot-to snaps --shadow shadow`.
2. Start Live and edit a new untitled set for 3 minutes. Make the final edit easy to recognise, for example rename a track to "LAST EDIT". Then wait about 15 s.
3. Quit Live and choose **Don't Save**.
4. Wait for the `FINAL-SNAPSHOT` line. It is taken from the shadow after Live exits, so it holds whatever Live last wrote before deleting its files. A `FINAL-DIFF` or `FINAL-COMPARE` line follows:
   - `FINAL-DIFF Undo/0.band ...` means Live wrote more after the last regular snapshot, and the shadow caught it.
   - `FINAL-COMPARE SAME` means Live wrote nothing new before quitting.
5. Stop `watch` (Ctrl+C). Run `aas-spike restore snaps`. This restores the newest snapshot, which is the final one.
6. Start Live.

**Pass:** Live offers to recover the set, and the recovered set contains "LAST EDIT".
**Fail paths:** no recovery prompt, a prompt but an empty or old set, or Live reports a corrupt recovery. Record which one happened, and whether `FINAL-DIFF` appeared.

If "LAST EDIT" is missing, also repeat the test and force-quit Live instead of choosing Don't Save. Compare with what Live's own crash recovery restores. If Live's own recovery also loses the last edits, that is the most the companion can save.

### 4. Detecting a manual save

1. Run `aas-spike watch --log save.log`. It prints `SAVE-SIGNAL` lines whenever the save state changes.
2. Start Live with a new set. Expect `SAVE-SIGNAL UNSAVED template=...`.
3. Do each of the following, noting the time and the `SAVE-SIGNAL` line (or its absence):
   1. **File → Save Live Set As** (first save). Expect `SAVED <path>`.
   2. An edit, then **Cmd/Ctrl+S**. Expect no state change; the path stays the same.
   3. **File → New Live Set**. Expect `UNSAVED` again.
   4. **File → Save a Copy**, **File → Collect All and Save** and **File → Save Live Set As Template** on an untitled set. Record what each does.
   5. **File → Open** an existing set. Expect `SAVED <its path>`.
4. Edit for a minute without saving. Expect no `SAVE-SIGNAL` lines.

At any time, `aas-spike save-state` prints the current state.

**Pass:** the state switches to `SAVED` on every real save and does not change during normal editing.

### 5. File locking (Windows mainly)

During experiments 2 and 3, check the snapshot `manifest.txt` files for `copy_retries`, and the console for `retry` lines.

**Record:** whether copies ever needed retries or failed. Persistent failures mean we need Volume Shadow Copy or another approach.

### 6. A real crash must still work

1. Run `aas-spike watch --log crash.log --snapshot-to snaps --shadow shadow`. Edit a set.
2. Force-kill Live (macOS: Activity Monitor → Force Quit; Windows: Task Manager → End task).
3. Run `aas-spike restore snaps`.

**Pass:** the tool refuses with "recovery data already present". Starting Live then shows its normal recovery prompt.

## Results

| # | Experiment | macOS result | Windows result | Notes |
|---|------------|--------------|----------------|-------|
| 1 | Layout | PASS | | Items: `BaseFiles/*.als`, `CrashRecoveryInfo.cfg`, `CrashDetection.cfg`, `Undo/0.band`, `Undo/bands.cfg`, `Undo.lock` |
| 2 | Update frequency | PASS (with `--poll` and `--shadow`) | | `0.band` changes are rarely reported by the OS. Content polling and the shadow are required |
| 3 | Don't Save → restore | PASS (matches Live's crash recovery) | | First run: snapshot stale. Re-run with `--poll` and `--shadow` (2026-11-28): recovery as complete as Live's own crash recovery |
| 4 | Save signal | PASS (Save As, Save) | | Signal: `CrashRecoveryInfo.cfg` references the saved `.als`. Save-variant checks still to run |
| 5 | Locking | n/a | | Windows only |
| 6 | Real crash untouched | PASS | | Restore refused; Live's own recovery worked but also lost the last ~2 edits |

macOS: Live 12.4.16 Suite, tested 2026-11-27. Windows: ______

## Findings so far (macOS)

- **How Live's crash recovery works:**
  - `BaseFiles/*.als` is the set as of the last save. Before the first save, it is the template the set started from.
  - `Undo/0.band` holds every edit since then.
  - So recovering an untitled set means the template plus the full undo history, which makes `0.band` the critical file.
- **On a clean quit,** Live deletes all recovery items within about 1 s, removing `Undo/0.band` first.
- **Live sometimes replaces files by writing a temporary file and renaming it** (`AbletonTmp-NNNN`). This creates a new file, so hard links must be refreshed.
- **`CrashRecoveryInfo.cfg` is binary.** Before the first save, it references only the template and `BaseFiles` copies. After any save, it references the chosen `.als` path. Live rewrites it on every save, and also writes a new `BaseFiles/<name>.als`, alternating `<name>-1.als`.
- **`Preferences.cfg` is not a reliable save signal.** Live also rewrites it when nothing was saved, for example on quit.

## Decision

- 3 and 4 pass on both OSes → proceed to Phase 1 as planned.
- 3 still loses recent edits even with `--shadow`, and Live's own crash recovery loses the same edits → Live keeps recent edits in memory. The companion can only match Live's crash recovery. Decide with stakeholders whether that is acceptable. A fallback using only `BaseFiles/*.als` does not help untitled sets, because before the first save that file is just the template.
- 4 fails for any save variant → handle that variant separately (for example, from the Live window title, which needs a macOS permission prompt) and re-test.
