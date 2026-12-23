//! Application preferences, kept under `preferences` in `settings.json`.
use crate::{fs, install, require, Result};
use serde_json::{json, Map, Value};
const FLAGS: [(&str, bool); 3] = [
    ("check_on_start", true),
    ("notifications", true),
    ("minimize_on_play", false),
];
const LANGUAGES: [&str; 3] = ["system", "en", "es"];
/// All four preferences; missing or invalid stored values fall back to the defaults.
pub fn read(settings: &Value) -> Value {
    let stored = &settings["preferences"];
    let mut result = Map::new();
    for (key, default) in FLAGS {
        result.insert(key.into(), json!(stored[key].as_bool().unwrap_or(default)));
    }
    let language = stored["language"]
        .as_str()
        .filter(|v| LANGUAGES.contains(v))
        .unwrap_or("system");
    result.insert("language".into(), json!(language));
    Value::Object(result)
}
/// Validates the whole request before writing any of it.
pub fn save(payload: &Value) -> Result<()> {
    let mut settings = install::settings();
    let mut stored = read(&settings);
    if !payload.is_null() {
        let changes = payload
            .as_object()
            .ok_or_else(|| crate::Error::new("errors.request.invalid"))?;
        for (key, value) in changes {
            let valid = if key == "language" {
                value.as_str().is_some_and(|v| LANGUAGES.contains(&v))
            } else {
                FLAGS.iter().any(|(name, _)| name == key) && value.is_boolean()
            };
            require(valid, "errors.request.invalid")?;
            stored[key] = value.clone();
        }
    }
    settings["preferences"] = stored;
    fs::atomic_json(&install::config().join("settings.json"), &settings)
}
