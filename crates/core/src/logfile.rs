//! A small append-only log file with one-step rotation.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_BYTES: u64 = 1024 * 1024;

pub struct LogFile {
    path: Option<PathBuf>,
}

impl LogFile {
    /// `None` logs to stderr only (used by tests and the CLI).
    pub fn new(path: Option<PathBuf>) -> Self {
        if let Some(parent) = path.as_ref().and_then(|p| p.parent()) {
            let _ = fs::create_dir_all(parent);
        }
        Self { path }
    }

    pub fn line(&self, msg: &str) {
        let text = format!("{} {msg}\n", utc_timestamp(now_secs()));
        if cfg!(debug_assertions) || self.path.is_none() {
            eprint!("{text}");
        }
        let Some(path) = &self.path else { return };
        if fs::metadata(path)
            .map(|m| m.len() > MAX_BYTES)
            .unwrap_or(false)
        {
            let _ = fs::rename(path, path.with_extension("log.1"));
        }
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path) {
            let _ = f.write_all(text.as_bytes());
        }
    }
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// "YYYY-MM-DD HH:MM:SSZ" without a date library (days-from-civil inverse, H. Hinnant).
pub fn utc_timestamp(unix: u64) -> String {
    let days = (unix / 86_400) as i64;
    let secs = unix % 86_400;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02}Z",
        secs / 3600,
        (secs % 3600) / 60,
        secs % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_utc_timestamps() {
        assert_eq!(utc_timestamp(0), "1970-01-01 00:00:00Z");
        assert_eq!(utc_timestamp(951_782_400), "2000-02-29 00:00:00Z");
        assert_eq!(utc_timestamp(1_795_823_765), "2026-11-27 23:56:05Z");
    }

    #[test]
    fn writes_and_rotates() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("logs/companion.log");
        let log = LogFile::new(Some(path.clone()));
        log.line("hello");
        assert!(fs::read_to_string(&path).unwrap().ends_with(" hello\n"));
        fs::write(&path, vec![b'x'; (MAX_BYTES + 1) as usize]).unwrap();
        log.line("after rotation");
        assert!(path.with_extension("log.1").exists());
        assert!(fs::read_to_string(&path)
            .unwrap()
            .contains("after rotation"));
    }
}
