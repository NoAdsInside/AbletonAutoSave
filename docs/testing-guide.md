# End-to-End Testing Guide

This guide tests the complete app on macOS and Windows. Run it after installing a build (see [building-and-releasing.md](building-and-releasing.md)). Record the results in the table at the end, with the companion log for any failure.

## Before you start

- Use throwaway Live sets only.
- Back up Live's preferences folder:
  - macOS: `~/Library/Preferences/Ableton/Live 12.x.x/`
  - Windows: `%APPDATA%\Ableton\Live 12.x.x\Preferences\`
- Useful locations (also shown at the bottom of the Settings window):

| | macOS | Windows |
|---|---|---|
| Sessions | `~/Library/Application Support/io.github.noadsinside.abletonautosave/sessions/` | `%LOCALAPPDATA%\io.github.noadsinside.abletonautosave\sessions\` |
| Log | same folder, `companion.log` | same folder, `companion.log` |
| Settings | same folder, `settings.json` | same folder, `settings.json` |

Each session folder holds `session.json` (state, times, snapshot count), `snapshots/` (each with a `manifest.txt`) and `shadow/`.

## 1. Install and first launch

**macOS:**
1. Open the DMG and drag **Ableton Auto-Save** to Applications.
2. The build is not notarised, so the first launch needs one of the following:
   - right-click the app → **Open** → **Open**; or
   - run `xattr -dr com.apple.quarantine "/Applications/Ableton Auto-Save.app"`.
3. Allow notifications if macOS asks.

**Windows:**
1. Run the `.exe` (NSIS) installer, which installs for the current user only. The `.msi` is an alternative.
2. SmartScreen may warn that the publisher is unknown, because the build is unsigned. Choose **More info → Run anyway**.

**Check:**
- A tray icon (Windows) or menu-bar icon (macOS) appears, with no Dock icon on macOS.
- The menu shows "Waiting for Ableton Live".
- **Settings…** opens the window. Closing the window keeps the app running.
- Launching the app a second time opens the Settings window instead of a second copy.

## 2. Start at login

1. Log out and back in, or restart.

**Check:** the icon appears without you starting the app.

2. Untick **Start when I log in**, save, and log out and in again.

**Check:** the app no longer starts at login. Then turn the setting back on.

## 3. Protecting an untitled set

1. Start Live with a new set.

**Check:** within about 2 s the menu shows "Protecting unsaved set". A new folder appears under `sessions/`.

2. Edit for a few minutes.

**Check:** the snapshot count rises, in the menu and in the Settings window's Sessions table.

## 4. Quit with "Don't Save" (the core test)

1. Rename a track to **LAST EDIT** and wait about 15 s.
2. Quit Live and choose **Don't Save**.

**Check:**
- The notification "Unsaved work protected" appears.
- The session state is "Restored for Live".
- The log shows `final snapshot taken from the shadow` and `restored=true`.

3. Open Live.

**Check:** Live offers to recover the set, and the recovered set contains as much as Live's own crash recovery would. This was the Phase 0 result on macOS.

## 5. Manual save

1. Start Live with a new set. The menu shows "Protecting…".
2. Use **File → Save Live Set As** and pick a name and location.

**Check:**
- Live's normal Save dialog appears unchanged.
- Within a few seconds, the menu shows "Set saved", the session folder is deleted, and the log shows `session … deleted after manual save`.

3. Edit, press **Cmd/Ctrl+S**, and quit.

**Check:** no notification appears, and Live does **not** offer recovery on the next launch.

## 6. Other ways of saving or starting a set

Record what the menu shows after each action:

| Action | Expected |
|--------|----------|
| **File → New Live Set** after a save | "Protecting…" again (new session) |
| Open an existing `.als` (double-click or File → Open) | "Set saved" (not protected) |
| **Save a Copy**, **Collect All and Save**, **Save Live Set As Template** on an untitled set | Not yet known. Record the result |
| Quit Live and choose **Save** in the quit dialog | No restore; session deleted (log: `set was saved just before quitting`) |

## 7. Crash

1. With an untitled set protected, force-quit Live:
   - macOS: Activity Monitor → Force Quit;
   - Windows: Task Manager → End task.

**Check:**
- The notification "Live quit unexpectedly" appears, and the session state is "Live crashed".
- The app did not restore anything. Live's own files are untouched, and the log shows `crash; Live will recover`.
- On the next launch, Live shows its own recovery prompt.

## 8. Manual restore and the automatic-restore setting

1. Untick **Offer recovery automatically…** and save.
2. Protect a set, then quit with **Don't Save**.

**Check:** the notification says "Unsaved work kept", and the state is "Unsaved (not restored)".

3. Choose **Restore last unsaved session** from the tray menu or the Settings window, with Live closed.

**Check:**
- The message says that Live will offer recovery, and Live then does.
- With Live open, the same action says "Quit Ableton Live first".

4. Turn automatic restore back on.

## 9. Cleanup after the retention period

1. Quit Live.
2. Edit a session's `session.json` and set `ended_unix` to a value more than 24 hours ago. Get the current time with `date +%s` on macOS; subtract 90000.
3. Set **Keep sessions for** to `1` hour and save. Saving settings triggers a cleanup straight away.

**Check:** the old session folder is deleted, and the log shows `janitor: deleted expired session`. Then set the value back to 24.

## 10. Quit

Choose **Quit Ableton Auto-Save** from the menu.

**Check:** the icon disappears and the log shows `engine stopped`.

## Results

| # | Test | macOS | Windows | Notes |
|---|------|-------|---------|-------|
| 1 | Install and first launch | | | |
| 2 | Start at login | | | |
| 3 | Protecting | | | |
| 4 | Don't Save → recovery | | | |
| 5 | Manual save | | | |
| 6 | Save variants | | | |
| 7 | Crash | | | |
| 8 | Manual restore | | | |
| 9 | Cleanup | | | |
| 10 | Quit | | | |

Versions tested: app ______ Live ______ OS ______

## Known limitations

- **Windows is unverified.** File locking and hard links have not been tested with Live on Windows yet. If the log shows `hard-link shadow disabled`, protection still works, but edits made in the last few seconds before quitting may be missed.
- **Save in the quit dialog:** if the save and Live deleting its files arrive together, the app relies on the shadow's copy of `CrashRecoveryInfo.cfg` to tell that the set was saved.
- **Restored files stay until Live next opens.** If Live is never reopened, restored recovery files stay in Live's preferences folder. Live offers recovery whenever it next starts.
- **Edits Live hasn't written to disk yet** cannot be saved. That is the same limit Live's own crash recovery has.
