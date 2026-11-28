//! Detecting whether Ableton Live is running.

use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, RefreshKind, System, UpdateKind};

/// True if the executable path looks like Ableton Live.
/// macOS: ".../Ableton Live 12 Suite.app/Contents/MacOS/Live"
/// Windows: "...\Ableton Live 12 Suite.exe"
pub fn is_live_exe(exe: &str) -> bool {
    let lower = exe.to_lowercase();
    lower.contains("ableton live") && (lower.ends_with("/live") || lower.ends_with(".exe"))
}

pub fn live_running() -> bool {
    let mut sys = System::new_with_specifics(RefreshKind::nothing());
    sys.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing().with_exe(UpdateKind::Always),
    );
    sys.processes()
        .values()
        .filter_map(|p| p.exe())
        .any(|exe| is_live_exe(&exe.to_string_lossy()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_live_executables() {
        assert!(is_live_exe(
            "/Applications/Ableton Live 12 Suite.app/Contents/MacOS/Live"
        ));
        assert!(is_live_exe(
            r"C:\ProgramData\Ableton\Live 12 Suite\Program\Ableton Live 12 Suite.exe"
        ));
        assert!(!is_live_exe(
            "/Applications/Ableton Live 12 Suite.app/Contents/MacOS/Max"
        ));
        assert!(!is_live_exe("/usr/bin/live-server"));
    }
}
