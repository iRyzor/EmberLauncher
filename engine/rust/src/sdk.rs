//! What is known about the installed STOVE SDK. Purely informational: an unknown
//! or changed SDK never stops an update, an install or a launch.
use crate::{fs, install, install::Installation, Result};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// Larger files are not read just to find a version string.
const VERSION_LIMIT: usize = 64 * 1024 * 1024;

pub struct Sdk {
    pub hash: String,
    pub version: Option<String>,
    pub tested: bool,
}
impl Sdk {
    /// How messages name this SDK: its version, else the start of its hash.
    pub fn label(&self) -> &str {
        self.version
            .as_deref()
            .unwrap_or_else(|| self.hash.get(..8).unwrap_or(&self.hash))
    }
}
/// `None` when the SDK is missing or unreadable.
pub fn inspect(i: &Installation) -> Option<Sdk> {
    inspect_at(i, &confirmations())
}
pub(crate) fn inspect_at(i: &Installation, confirmations: &Path) -> Option<Sdk> {
    let path = i.game_dir().join(&i.install.sdk);
    let hash = fs::hash_path(&path, false).ok()?;
    let version = fs::read(&path, VERSION_LIMIT)
        .ok()
        .and_then(|bytes| file_version(&bytes));
    let tested = i.install.sdk_tested(&hash) || confirmed(confirmations, i, &hash);
    Some(Sdk {
        hash,
        version,
        tested,
    })
}
/// `{"version", "tested"}`, or null without a readable SDK.
pub fn status(i: &Installation) -> Value {
    inspect(i).map_or(
        Value::Null,
        |s| json!({"version":s.version,"tested":s.tested}),
    )
}
fn confirmations() -> PathBuf {
    install::data().join("sdk-confirmed.json")
}
fn confirmed(path: &Path, i: &Installation, hash: &str) -> bool {
    fs::json(path).is_ok_and(|v| {
        v["games"][&i.game.id]
            .as_array()
            .is_some_and(|hashes| hashes.iter().any(|h| h == hash))
    })
}
/// Remembers that this SDK completed a connection on this computer.
pub fn confirm(i: &Installation, hash: &str) -> Result<()> {
    confirm_at(&confirmations(), i, hash)
}
pub(crate) fn confirm_at(path: &Path, i: &Installation, hash: &str) -> Result<()> {
    let mut value = fs::json(path).unwrap_or(Value::Null);
    if !value["games"].is_object() {
        value = json!({"games":{}});
    }
    let entry = &mut value["games"][&i.game.id];
    if !entry.is_array() {
        *entry = json!([]);
    }
    if let Some(hashes) = entry.as_array_mut() {
        if hashes.iter().any(|h| h == hash) {
            return Ok(());
        }
        hashes.push(json!(hash));
    }
    fs::atomic_json(path, &value)
}
/// The numeric `FileVersion` of a PE file, read from its last version resource string.
fn file_version(bytes: &[u8]) -> Option<String> {
    let key: Vec<u8> = "FileVersion\0"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    let start = bytes.windows(key.len()).rposition(|w| w == key)? + key.len();
    let text = bytes[start..]
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .skip_while(|unit| *unit == 0)
        .take(32)
        .take_while(|unit| *unit != 0)
        .map(|unit| {
            u8::try_from(unit)
                .ok()
                .filter(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'+' | b'-'))
                .map(char::from)
        })
        .collect::<Option<String>>()?;
    let numeric: String = text
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    let numeric = numeric.trim_end_matches('.');
    numeric
        .starts_with(|c: char| c.is_ascii_digit())
        .then(|| numeric.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utf16(text: &str) -> Vec<u8> {
        text.encode_utf16().flat_map(u16::to_le_bytes).collect()
    }

    #[test]
    fn version_comes_from_the_last_file_version_string() {
        let mut bytes = b"MZ".to_vec();
        bytes.extend(utf16("FileVersion\0\x009.9\0"));
        bytes.extend(utf16("FileVersion\0\x003.5.3.0.gaae4f\0"));
        assert_eq!(file_version(&bytes).as_deref(), Some("3.5.3.0"));
        assert_eq!(
            file_version(&utf16("FileVersion\x001.2\0")).as_deref(),
            Some("1.2")
        );
        for bad in [
            "FileVersion\0<b>\0",
            "FileVersion\0beta\0",
            "FileVersion\0",
            "none",
        ] {
            assert_eq!(file_version(&utf16(bad)), None, "{bad}");
        }
    }
}
