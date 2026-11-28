//! User settings, stored as JSON in the app's data folder.

use std::fs;
use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Delete session folders this many hours after the session ended.
    pub retention_hours: u64,
    /// Snapshots kept per session (oldest are deleted first).
    pub max_snapshots: usize,
    /// Seconds between content checks of Live's recovery files.
    pub poll_secs: u64,
    /// Seconds without changes before a snapshot is taken.
    pub settle_secs: u64,
    /// After Live exits without a save, put the files back so Live offers recovery.
    pub auto_restore: bool,
    /// Show desktop notifications.
    pub notifications: bool,
    /// Start the companion when the user logs in.
    pub start_at_login: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            retention_hours: 24,
            max_snapshots: 20,
            poll_secs: 10,
            settle_secs: 5,
            auto_restore: true,
            notifications: true,
            start_at_login: true,
        }
    }
}

impl Settings {
    /// Clamp values to safe ranges (settings may come from a hand-edited file or the UI).
    pub fn sanitized(mut self) -> Self {
        self.retention_hours = self.retention_hours.clamp(1, 168);
        self.max_snapshots = self.max_snapshots.clamp(1, 200);
        self.poll_secs = self.poll_secs.clamp(2, 300);
        self.settle_secs = self.settle_secs.clamp(1, 60);
        self
    }

    /// Load settings; a missing or unreadable file gives the defaults.
    pub fn load(path: &Path) -> Self {
        fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str::<Settings>(&text).ok())
            .unwrap_or_default()
            .sanitized()
    }

    /// Save atomically (write a temporary file, then rename it over the old one).
    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension("json.tmp");
        let text = serde_json::to_string_pretty(self).map_err(io::Error::other)?;
        fs::write(&tmp, text)?;
        fs::rename(&tmp, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        assert_eq!(Settings::load(&path), Settings::default());

        let custom = Settings {
            retention_hours: 48,
            auto_restore: false,
            ..Settings::default()
        };
        custom.save(&path).unwrap();
        assert_eq!(Settings::load(&path), custom);
    }

    #[test]
    fn partial_and_out_of_range_files_are_repaired() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        fs::write(&path, r#"{"retention_hours": 0, "poll_secs": 99999}"#).unwrap();
        let s = Settings::load(&path);
        assert_eq!(s.retention_hours, 1);
        assert_eq!(s.poll_secs, 300);
        assert_eq!(s.max_snapshots, 20);
        fs::write(&path, "not json").unwrap();
        assert_eq!(Settings::load(&path), Settings::default());
    }
}
