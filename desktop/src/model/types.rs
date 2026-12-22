//! What the engine sends. Unknown fields are ignored and missing ones default.

use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

/// `null` reads as the default value.
fn nd<'de, D: Deserializer<'de>, T: Deserialize<'de> + Default>(d: D) -> Result<T, D::Error> {
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

/// A catalog key plus parameters; the engine also sends bare key strings.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Msg {
    pub key: String,
    pub params: Map<String, Value>,
}

impl Msg {
    pub fn new(key: &str) -> Self {
        Self {
            key: key.into(),
            params: Map::new(),
        }
    }

    pub fn param(&self, name: &str) -> Option<&str> {
        self.params.get(name).and_then(Value::as_str)
    }
}

impl<'de> Deserialize<'de> for Msg {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(match Value::deserialize(d)? {
            Value::String(key) => Msg {
                key,
                params: Map::new(),
            },
            Value::Object(mut o) => Msg {
                key: o
                    .get("key")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .into(),
                params: match o.remove("params") {
                    Some(Value::Object(p)) => p,
                    _ => Map::new(),
                },
            },
            _ => Msg::default(),
        })
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Snapshot {
    #[serde(deserialize_with = "nd")]
    pub remember_session: bool,
    pub account_warning: Option<Msg>,
    pub system_language: Option<String>,
    #[serde(deserialize_with = "nd")]
    pub phase: String,
    pub image: Option<String>,
    #[serde(deserialize_with = "nd")]
    pub connected: bool,
    #[serde(deserialize_with = "nd")]
    pub reauth_required: bool,
    pub job: Option<Job>,
    #[serde(deserialize_with = "nd")]
    pub root: String,
    pub suggested_prefix: Option<String>,
    pub platform: Option<String>,
    #[serde(deserialize_with = "nd")]
    pub native_game: bool,
    pub runtime_prefix: Option<String>,
    #[serde(deserialize_with = "nd")]
    pub runner: String,
    #[serde(deserialize_with = "nd")]
    pub runners: Vec<Runner>,
    #[serde(deserialize_with = "nd")]
    pub env: String,
    #[serde(deserialize_with = "nd")]
    pub games: BTreeMap<String, GameState>,
    #[serde(deserialize_with = "nd")]
    pub preferences: Preferences,
    #[serde(deserialize_with = "nd")]
    pub activity: Vec<Activity>,
    pub error: Option<Msg>,
}

impl Snapshot {
    pub fn job_running(&self) -> Option<&Job> {
        self.job.as_ref().filter(|j| j.running)
    }

    /// The running job that controls wait for; automatic ones give way.
    pub fn user_job(&self) -> Option<&Job> {
        self.job_running().filter(|j| !j.automatic)
    }

    pub fn any_active(&self) -> bool {
        self.games
            .values()
            .any(|g| g.game_running || g.game_starting || g.stopping())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Runner {
    pub name: String,
    pub path: String,
    pub kind: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub check_on_start: bool,
    pub notifications: bool,
    pub minimize_on_play: bool,
    pub language: String,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            check_on_start: true,
            notifications: true,
            minimize_on_play: false,
            language: "system".into(),
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Sdk {
    #[serde(deserialize_with = "nd")]
    pub tested: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Updates {
    pub published_version: Option<u64>,
    #[serde(deserialize_with = "nd")]
    pub update_available: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Resumable {
    #[serde(deserialize_with = "nd")]
    pub published_version: u64,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Change {
    pub path: String,
    pub action: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct PreparedSummary {
    #[serde(deserialize_with = "nd")]
    pub installed_version: u64,
    #[serde(deserialize_with = "nd")]
    pub published_version: u64,
    #[serde(deserialize_with = "nd")]
    pub change_count: u64,
    #[serde(deserialize_with = "nd")]
    pub download_bytes: u64,
    #[serde(deserialize_with = "nd")]
    pub changes: Vec<Change>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct StopResult {
    #[serde(deserialize_with = "nd")]
    pub force_required: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Stop {
    #[serde(deserialize_with = "nd")]
    pub kind: String,
    #[serde(deserialize_with = "nd")]
    pub running: bool,
    pub error: Option<Msg>,
    pub result: Option<StopResult>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Playtime {
    #[serde(deserialize_with = "nd")]
    pub total_seconds: u64,
    #[serde(deserialize_with = "nd")]
    pub week_seconds: u64,
    pub last_played_at: Option<i64>,
    pub session_seconds: Option<u64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct GameState {
    pub version: Option<u64>,
    pub sdk: Option<Sdk>,
    pub updates: Option<Updates>,
    #[serde(deserialize_with = "nd")]
    pub prepared: bool,
    pub resumable_download: Option<Resumable>,
    /// The interrupted download was a repair and resumes as one.
    #[serde(deserialize_with = "nd")]
    pub resumable_repair: bool,
    /// Absent from an older engine, see `repairable`.
    pub repairable: Option<bool>,
    #[serde(deserialize_with = "nd")]
    pub recovery_needed: bool,
    pub prepared_summary: Option<PreparedSummary>,
    pub game_directory: Option<String>,
    #[serde(deserialize_with = "nd")]
    pub game_installed: bool,
    #[serde(deserialize_with = "nd")]
    pub fresh_destination: bool,
    #[serde(deserialize_with = "nd")]
    pub game_running: bool,
    #[serde(deserialize_with = "nd")]
    pub game_starting: bool,
    pub stop: Option<Stop>,
    #[serde(deserialize_with = "nd")]
    pub runner: String,
    pub runner_override: Option<String>,
    pub env_override: Option<String>,
    #[serde(deserialize_with = "nd")]
    pub auto_update: bool,
    #[serde(deserialize_with = "nd")]
    pub playtime: Playtime,
}

impl GameState {
    pub fn stopping(&self) -> bool {
        self.stop.as_ref().is_some_and(|s| s.running)
    }

    pub fn update_available(&self) -> bool {
        self.updates.as_ref().is_some_and(|u| u.update_available)
    }

    /// Whether missing or damaged files can be downloaded again.
    pub fn repairable(&self) -> bool {
        self.repairable.unwrap_or(
            self.version.is_some() && self.game_directory.is_some() && !self.fresh_destination,
        )
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Progress {
    #[serde(deserialize_with = "nd")]
    pub phase: String,
    #[serde(deserialize_with = "nd")]
    pub downloaded_bytes: f64,
    #[serde(deserialize_with = "nd")]
    pub total_bytes: f64,
    #[serde(deserialize_with = "nd")]
    pub bytes_per_second: f64,
    pub eta_seconds: Option<f64>,
    pub package_index: Option<u64>,
    pub package_count: Option<u64>,
    pub path: Option<String>,
}

impl Progress {
    pub fn fraction(&self) -> f32 {
        (self.downloaded_bytes / self.total_bytes.max(1.0)).clamp(0.0, 1.0) as f32
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Job {
    #[serde(deserialize_with = "nd")]
    pub kind: String,
    pub game_id: Option<String>,
    #[serde(deserialize_with = "nd")]
    pub running: bool,
    pub detail: Option<Msg>,
    #[serde(deserialize_with = "nd")]
    pub cancelling: bool,
    #[serde(deserialize_with = "nd")]
    pub automatic: bool,
    #[serde(deserialize_with = "nd")]
    pub step: String,
    #[serde(deserialize_with = "nd")]
    pub launch: bool,
    #[serde(deserialize_with = "nd")]
    pub repair: bool,
    pub progress: Option<Progress>,
    pub error: Option<Msg>,
    pub result: Option<Value>,
}

impl Job {
    pub fn result_flag(&self, name: &str) -> bool {
        self.result.as_ref().is_some_and(|r| r[name] == true)
    }

    pub fn result_number(&self, name: &str) -> Option<u64> {
        self.result.as_ref().and_then(|r| r[name].as_u64())
    }

    /// Transfer figures, only while something is being downloaded.
    pub fn download_progress(&self) -> Option<&Progress> {
        self.progress
            .as_ref()
            .filter(|_| self.kind != "update" || self.step == "download")
    }

    /// The download is over and its files are being put in place.
    pub fn finishing(&self) -> bool {
        self.kind == "update" && matches!(self.step.as_str(), "apply" | "launch")
    }

    /// Only check and download can be cancelled.
    pub fn cancellable(&self) -> bool {
        match self.kind.as_str() {
            "prepare" => true,
            "update" => matches!(self.step.as_str(), "check" | "download"),
            _ => false,
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Activity {
    #[serde(deserialize_with = "nd")]
    pub game_id: String,
    #[serde(deserialize_with = "nd")]
    pub kind: String,
    #[serde(deserialize_with = "nd")]
    pub at: i64,
    #[serde(deserialize_with = "nd")]
    pub params: Map<String, Value>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct NewsItem {
    pub id: u64,
    #[serde(deserialize_with = "nd")]
    pub title: String,
    #[serde(deserialize_with = "nd")]
    pub summary: String,
    #[serde(deserialize_with = "nd")]
    pub category: String,
    #[serde(deserialize_with = "nd")]
    pub published_at: i64,
    pub image: Option<String>,
    #[serde(deserialize_with = "nd")]
    pub url: String,
    pub content: Option<String>,
    /// Absent from an older engine: treated as already read.
    pub read: Option<bool>,
}

impl NewsItem {
    pub fn unread(&self) -> bool {
        self.read == Some(false)
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct News {
    #[serde(deserialize_with = "nd")]
    pub items: Vec<NewsItem>,
    pub article: Option<NewsItem>,
    #[serde(deserialize_with = "nd")]
    pub fetched_at: f64,
    #[serde(deserialize_with = "nd")]
    pub partial: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct NewsResponse {
    pub news: Option<News>,
    #[serde(deserialize_with = "nd")]
    pub loading: bool,
    #[serde(deserialize_with = "nd")]
    pub cached: bool,
    pub unread: Option<u64>,
    pub error: Option<Msg>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct ImageStatus {
    pub path: Option<String>,
    #[serde(deserialize_with = "nd")]
    pub loading: bool,
    pub error: Option<Value>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct ImagesResponse {
    #[serde(deserialize_with = "nd")]
    pub images: BTreeMap<String, ImageStatus>,
    pub error: Option<Msg>,
}
