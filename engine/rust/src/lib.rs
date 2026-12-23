pub mod activity;
pub mod auth;
pub mod dev;
pub mod download;
pub mod engine;
pub mod fs;
pub mod games;
pub mod install;
pub mod launch;
pub mod manifest;
pub mod news;
pub mod news_images;
pub mod news_read;
pub mod preferences;
pub mod processes;
pub mod region;
pub mod remember;
pub mod runtime;
pub mod sdk;
pub mod transaction;
pub mod updates;
use serde_json::{json, Map, Value};
pub type Result<T> = std::result::Result<T, Error>;
/// A user-facing message: a catalog key plus interpolation parameters.
/// The UI owns the wording; the engine only ever emits stable identifiers.
#[derive(Clone)]
pub struct Error {
    pub key: String,
    pub params: Map<String, Value>,
    pub http: Option<i32>,
    pub expired: bool,
    pub cancelled: bool,
}
impl Error {
    pub fn new(key: &str) -> Self {
        Self {
            key: key.into(),
            params: Map::new(),
            http: None,
            expired: false,
            cancelled: false,
        }
    }
    /// `params` must be a JSON object; anything else is ignored.
    pub fn with(key: &str, params: Value) -> Self {
        Self {
            params: params.as_object().cloned().unwrap_or_default(),
            ..Self::new(key)
        }
    }
    pub fn expired() -> Self {
        Self {
            expired: true,
            ..Self::new("errors.session.expired")
        }
    }
    pub fn cancelled() -> Self {
        Self {
            cancelled: true,
            ..Self::new("errors.download.cancelled")
        }
    }
    /// The `{"key", "params"}` object sent to the UI.
    pub fn message(&self) -> Value {
        json!({"key":self.key,"params":self.params})
    }
}
/// A non-error UI message (phase detail, warning, progress text).
pub fn msg(key: &str) -> Value {
    json!({"key":key,"params":{}})
}
pub fn msg_with(key: &str, params: Value) -> Value {
    json!({"key":key,"params":params})
}
impl std::fmt::Debug for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.key)?;
        if !self.params.is_empty() {
            write!(f, " {}", Value::Object(self.params.clone()))?;
        }
        Ok(())
    }
}
impl std::error::Error for Error {}
impl From<std::io::Error> for Error {
    fn from(_: std::io::Error) -> Self {
        Self::new("errors.fs.operationFailed")
    }
}
impl From<serde_json::Error> for Error {
    fn from(_: serde_json::Error) -> Self {
        Self::new("errors.engine.invalidDataFormat")
    }
}
impl From<rusqlite::Error> for Error {
    fn from(_: rusqlite::Error) -> Self {
        Self::new("errors.db.inventoryVerifyFailed")
    }
}
pub fn require(condition: bool, key: &str) -> Result<()> {
    if condition {
        Ok(())
    } else {
        Err(Error::new(key))
    }
}
pub fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}
/// Tests point content downloads at a local server; address validation happens before this.
#[cfg(test)]
pub(crate) static TEST_SERVER: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
pub(crate) fn outbound(url: String) -> String {
    #[cfg(test)]
    if let Some(server) = TEST_SERVER.lock().unwrap().as_ref() {
        if let Some((_, path)) = url
            .strip_prefix("https://")
            .and_then(|rest| rest.split_once('/'))
        {
            return format!("{server}/{path}");
        }
    }
    url
}
pub fn text(v: &Value, k: &str) -> String {
    v[k].as_str().unwrap_or("").into()
}

#[cfg(test)]
mod tests;
