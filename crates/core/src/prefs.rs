//! Locating Ableton Live 12 preference folders and the crash-recovery items inside them.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Names of items Live uses for crash recovery. Confirmed on macOS with Live 12.4.16:
/// BaseFiles/*.als, CrashRecoveryInfo.cfg, CrashDetection.cfg, Undo/ (0.band, bands.cfg)
/// and Undo.lock. "Undo.cfg" is kept for older Live versions.
pub const RECOVERY_ITEMS: &[&str] = &[
    "BaseFiles",
    "CrashRecoveryInfo.cfg",
    "CrashDetection.cfg",
    "Undo.lock",
    "Undo.cfg",
    "Undo",
];

/// Live writes files via a temporary "AbletonTmp-NNNN" file and a rename. These are
/// transient and are ignored when listing, fingerprinting, shadowing or copying.
pub fn is_transient(name: &str) -> bool {
    name.starts_with("AbletonTmp-")
}

/// A path relative to `base`, using '/' separators on every OS (for logs and manifests).
pub fn rel_string(base: &Path, path: &Path) -> String {
    path.strip_prefix(base)
        .unwrap_or(path)
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

/// Every file inside the present recovery items, as (relative path, absolute path), sorted.
pub fn recovery_files(dir: &Path, extra: &[String]) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    for item in present_recovery_items(dir, extra) {
        collect_files(dir, &item, &mut out);
    }
    out.sort();
    out
}

fn collect_files(base: &Path, path: &Path, out: &mut Vec<(String, PathBuf)>) {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    if is_transient(&name) {
        return;
    }
    if path.is_dir() {
        if let Ok(entries) = fs::read_dir(path) {
            for entry in entries.flatten() {
                collect_files(base, &entry.path(), out);
            }
        }
    } else if path.is_file() {
        out.push((rel_string(base, path), path.to_path_buf()));
    }
}

/// A discovered Live installation's preferences folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LivePrefs {
    /// Version string taken from the folder name, e.g. "12.1.5".
    pub version: String,
    /// Folder that directly contains the recovery items.
    pub dir: PathBuf,
}

/// Root folder under which Ableton creates one "Live x.y.z" folder per version.
pub fn ableton_root() -> Option<PathBuf> {
    if cfg!(target_os = "windows") {
        std::env::var_os("APPDATA").map(|p| PathBuf::from(p).join("Ableton"))
    } else if cfg!(target_os = "macos") {
        std::env::var_os("HOME").map(|p| PathBuf::from(p).join("Library/Preferences/Ableton"))
    } else {
        None
    }
}

/// Parse "Live 12.1.5" (optionally with a suffix such as " Beta") into its version string.
pub fn parse_version_folder(name: &str) -> Option<String> {
    let rest = name.strip_prefix("Live ")?;
    let version = rest.split_whitespace().next()?;
    if version.split('.').all(|part| part.parse::<u32>().is_ok()) {
        Some(version.to_string())
    } else {
        None
    }
}

fn version_key(version: &str) -> Vec<u32> {
    version.split('.').filter_map(|p| p.parse().ok()).collect()
}

/// The preferences folder of the newest Live 12 version installed for this user.
pub fn newest_live12() -> Option<PathBuf> {
    let root = ableton_root()?;
    find_live12(&root).ok()?.into_iter().next().map(|p| p.dir)
}

/// Version string for a preferences folder ("12.4.16"), from the "Live x.y.z" component.
pub fn version_of(prefs_dir: &Path) -> String {
    prefs_dir
        .components()
        .rev()
        .find_map(|c| parse_version_folder(&c.as_os_str().to_string_lossy()))
        .unwrap_or_else(|| "unknown".into())
}

/// True if a path relative to the preferences folder is inside a recovery item.
pub fn is_recovery_rel(rel: &str, extra: &[String]) -> bool {
    let first = rel.split('/').next().unwrap_or("");
    RECOVERY_ITEMS.contains(&first) || extra.iter().any(|e| e == first)
}

/// List every Live 12 preferences folder under `root`, newest version first.
/// On Windows the recovery items live in a `Preferences` subfolder; on macOS they
/// sit directly in the version folder. Both layouts are handled.
pub fn find_live12(root: &Path) -> io::Result<Vec<LivePrefs>> {
    let mut found = Vec::new();
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(version) = parse_version_folder(&name) else {
            continue;
        };
        if version_key(&version).first() != Some(&12) {
            continue;
        }
        let nested = entry.path().join("Preferences");
        let dir = if nested.is_dir() {
            nested
        } else {
            entry.path()
        };
        found.push(LivePrefs { version, dir });
    }
    found.sort_by(|a, b| version_key(&b.version).cmp(&version_key(&a.version)));
    Ok(found)
}

/// One row of an inventory listing.
#[derive(Debug)]
pub struct InventoryEntry {
    pub relative: PathBuf,
    pub is_dir: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
}

/// Recursively list everything under `dir` (used to discover the real Live 12 layout).
pub fn inventory(dir: &Path) -> io::Result<Vec<InventoryEntry>> {
    let mut out = Vec::new();
    walk(dir, dir, &mut out)?;
    out.sort_by(|a, b| a.relative.cmp(&b.relative));
    Ok(out)
}

fn walk(base: &Path, dir: &Path, out: &mut Vec<InventoryEntry>) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let meta = entry.metadata()?;
        out.push(InventoryEntry {
            relative: path.strip_prefix(base).unwrap_or(&path).to_path_buf(),
            is_dir: meta.is_dir(),
            size: if meta.is_dir() { 0 } else { meta.len() },
            modified: meta.modified().ok(),
        });
        if meta.is_dir() {
            walk(base, &path, out)?;
        }
    }
    Ok(())
}

/// Recovery items (from `RECOVERY_ITEMS` plus `extra`) that currently exist in `dir`.
pub fn present_recovery_items(dir: &Path, extra: &[String]) -> Vec<PathBuf> {
    RECOVERY_ITEMS
        .iter()
        .map(|s| s.to_string())
        .chain(extra.iter().cloned())
        .map(|name| dir.join(name))
        .filter(|p| p.exists())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_version_folders() {
        assert_eq!(parse_version_folder("Live 12.1.5"), Some("12.1.5".into()));
        assert_eq!(parse_version_folder("Live 12.2 Beta"), Some("12.2".into()));
        assert_eq!(parse_version_folder("Live Packs"), None);
        assert_eq!(parse_version_folder("Max 8"), None);
    }

    #[test]
    fn finds_newest_live12_both_layouts() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir_all(root.path().join("Live 11.3.20")).unwrap();
        fs::create_dir_all(root.path().join("Live 12.0.1")).unwrap();
        fs::create_dir_all(root.path().join("Live 12.10.0/Preferences")).unwrap();
        fs::create_dir_all(root.path().join("Live 12.2.0")).unwrap();

        let found = find_live12(root.path()).unwrap();
        let versions: Vec<_> = found.iter().map(|p| p.version.as_str()).collect();
        assert_eq!(versions, ["12.10.0", "12.2.0", "12.0.1"]);
        assert!(found[0].dir.ends_with("Live 12.10.0/Preferences"));
        assert!(found[1].dir.ends_with("Live 12.2.0"));
    }

    #[test]
    fn detects_present_recovery_items() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("BaseFiles")).unwrap();
        fs::write(dir.path().join("Undo.lock"), b"x").unwrap();
        fs::write(dir.path().join("Mystery.dat"), b"x").unwrap();
        let present = present_recovery_items(dir.path(), &["Mystery.dat".into()]);
        assert_eq!(present.len(), 3);
    }

    #[test]
    fn version_and_recovery_helpers() {
        assert_eq!(version_of(Path::new("/x/Ableton/Live 12.4.16")), "12.4.16");
        assert_eq!(
            version_of(Path::new("C:/x/Ableton/Live 12.1.0/Preferences")),
            "12.1.0"
        );
        assert_eq!(version_of(Path::new("/tmp/prefs")), "unknown");
        assert!(is_recovery_rel("Undo/0.band", &[]));
        assert!(is_recovery_rel("CrashDetection.cfg", &[]));
        assert!(!is_recovery_rel("Preferences.cfg", &[]));
        assert!(is_recovery_rel("Mystery.dat", &["Mystery.dat".into()]));
    }

    #[test]
    fn lists_recovery_files_without_transients() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("Undo")).unwrap();
        fs::write(dir.path().join("Undo/0.band"), b"band").unwrap();
        fs::write(dir.path().join("Undo/AbletonTmp-0000"), b"tmp").unwrap();
        fs::write(dir.path().join("CrashDetection.cfg"), b"x").unwrap();
        fs::write(dir.path().join("Log.txt"), b"not recovery").unwrap();
        let rels: Vec<_> = recovery_files(dir.path(), &[])
            .into_iter()
            .map(|(r, _)| r)
            .collect();
        assert_eq!(rels, ["CrashDetection.cfg", "Undo/0.band"]);
    }
}
