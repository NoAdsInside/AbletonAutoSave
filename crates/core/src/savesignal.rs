//! Manual-save detection from CrashRecoveryInfo.cfg.
//!
//! Phase 0 (macOS, Live 12.4.16) found that this binary file references only the template
//! (e.g. ".../Builtin/Templates/DefaultLiveSet.als") and BaseFiles copies while a set is
//! untitled. After any save it references the real .als path the user chose. Live rewrites
//! it on every save and not during editing.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveState {
    /// The set has been saved to (or opened from) this path.
    Saved(String),
    /// Untitled set; `template` is the template it started from, if found.
    Unsaved { template: Option<String> },
    /// CrashRecoveryInfo.cfg is missing (Live not running, or quitting).
    Unknown,
}

impl std::fmt::Display for SaveState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SaveState::Saved(p) => write!(f, "SAVED\t{p}"),
            SaveState::Unsaved { template: Some(t) } => write!(f, "UNSAVED\ttemplate={t}"),
            SaveState::Unsaved { template: None } => write!(f, "UNSAVED\ttemplate=(not found)"),
            SaveState::Unknown => write!(f, "UNKNOWN\t(no CrashRecoveryInfo.cfg)"),
        }
    }
}

pub fn read_state(prefs_dir: &Path) -> SaveState {
    read_state_file(&prefs_dir.join("CrashRecoveryInfo.cfg"))
}

pub fn read_state_file(file: &Path) -> SaveState {
    match fs::read(file) {
        Ok(bytes) => classify(&extract_als_paths(&bytes)),
        Err(_) => SaveState::Unknown,
    }
}

fn has_component(path: &str, name: &str) -> bool {
    path.split(['/', '\\'])
        .any(|c| c.eq_ignore_ascii_case(name))
}

pub fn classify(paths: &[String]) -> SaveState {
    let mut template = None;
    for p in paths {
        if has_component(p, "BaseFiles") {
            continue;
        }
        if has_component(p, "Templates") {
            template.get_or_insert_with(|| p.clone());
            continue;
        }
        return SaveState::Saved(p.clone());
    }
    SaveState::Unsaved { template }
}

/// Absolute .als paths found in the file. The format is undocumented, so we scan for
/// printable text in UTF-8 and in UTF-16LE at both byte alignments.
pub fn extract_als_paths(bytes: &[u8]) -> Vec<String> {
    let mut texts = vec![String::from_utf8_lossy(bytes).into_owned()];
    for offset in [0usize, 1] {
        if bytes.len() > offset {
            texts.push(decode_utf16le(&bytes[offset..]));
        }
    }
    let mut found = BTreeSet::new();
    for text in &texts {
        for run in text.split(|c: char| c.is_control() || c == '\u{FFFD}') {
            let lower = run.to_ascii_lowercase();
            let mut start = 0;
            while let Some(i) = lower[start..].find(".als") {
                let end = start + i + 4;
                if let Some(path) = absolute_part(&run[..end]) {
                    found.insert(path.to_string());
                }
                start = end;
            }
        }
    }
    found.into_iter().collect()
}

fn decode_utf16le(bytes: &[u8]) -> String {
    let units = bytes
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]));
    char::decode_utf16(units)
        .map(|r| r.unwrap_or('\u{FFFD}'))
        .collect()
}

/// The absolute path at the end of a text run, ignoring a short junk prefix (Live's binary
/// format puts a length byte before strings, which can show up as a printable letter).
fn absolute_part(candidate: &str) -> Option<&str> {
    let bytes = candidate.as_bytes();
    // Windows drive path: "C:\" or "C:/"
    for i in 0..bytes.len().saturating_sub(2) {
        if bytes[i].is_ascii_alphabetic()
            && bytes[i + 1] == b':'
            && matches!(bytes[i + 2], b'\\' | b'/')
        {
            return Some(&candidate[i..]);
        }
    }
    // At most one junk character (not byte: a misaligned UTF-16 length prefix can decode
    // as a multi-byte character).
    let short_prefix = |i: usize| candidate[..i].chars().count() <= 1;
    // Windows UNC path
    if let Some(i) = candidate.find("\\\\") {
        if short_prefix(i) {
            return Some(&candidate[i..]);
        }
    }
    // Unix path: '/' at the start, or after one junk character. A '/' further in means a
    // relative path such as "BaseFiles/DefaultLiveSet.als".
    match candidate.find('/') {
        Some(i) if short_prefix(i) => Some(&candidate[i..]),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utf16(s: &str) -> Vec<u8> {
        s.encode_utf16().flat_map(|u| u.to_le_bytes()).collect()
    }

    const TEMPLATE: &str =
        "/Applications/Ableton Live 12 Suite.app/Contents/App-Resources/Builtin/Templates/DefaultLiveSet.als";
    const BASE: &str =
        "/Users/u/Library/Preferences/Ableton/Live 12.4.16/BaseFiles/DefaultLiveSet.als";

    #[test]
    fn untitled_set_is_unsaved() {
        let mut bytes = vec![1, 0, b'S'];
        bytes.extend_from_slice(TEMPLATE.as_bytes());
        bytes.extend_from_slice(&[0, 5, b'M']);
        bytes.extend_from_slice(BASE.as_bytes());
        bytes.extend_from_slice(b"\x00BaseFiles/DefaultLiveSet.alsS\x02");
        assert_eq!(
            classify(&extract_als_paths(&bytes)),
            SaveState::Unsaved {
                template: Some(TEMPLATE.into())
            }
        );
    }

    #[test]
    fn saved_set_in_utf16_is_saved() {
        let mut bytes = vec![0x10, 0];
        bytes.extend(utf16(BASE));
        bytes.extend([0, 0, 7]); // odd padding: the next string is misaligned
        bytes.extend(utf16("/Users/u/Music/My Song Project/My Song.als"));
        bytes.extend(b"\x00BaseFiles/My Song.alsM");
        assert_eq!(
            classify(&extract_als_paths(&bytes)),
            SaveState::Saved("/Users/u/Music/My Song Project/My Song.als".into())
        );
    }

    #[test]
    fn windows_paths() {
        let unsaved = "x\x00C:\\ProgramData\\Ableton\\Live 12 Suite\\Resources\\Builtin\\Templates\\DefaultLiveSet.als\x00";
        assert!(matches!(
            classify(&extract_als_paths(unsaved.as_bytes())),
            SaveState::Unsaved { .. }
        ));
        let saved = "\x00SD:\\Music\\Track Project\\Track.als\x00";
        assert_eq!(
            classify(&extract_als_paths(saved.as_bytes())),
            SaveState::Saved("D:\\Music\\Track Project\\Track.als".into())
        );
    }

    #[test]
    fn user_template_counts_as_unsaved() {
        let p = "/Users/u/Music/Ableton/User Library/Templates/My Default.als";
        assert_eq!(
            classify(&[p.to_string()]),
            SaveState::Unsaved {
                template: Some(p.into())
            }
        );
    }
}
