//! Local activity history and play time (`data()/activity.json`). Nothing here leaves the
//! computer. A missing, corrupt or unwritable file never blocks anything.
use crate::{fs, now};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{collections::BTreeMap, path::PathBuf};
const MAX_EVENTS: usize = 200;
const RECENT: usize = 50;
const CHECKPOINT_SECONDS: u64 = 60;
const WEEK_MS: u64 = 7 * 24 * 3600 * 1000;
#[derive(Clone, Serialize, Deserialize)]
struct Event {
    id: u64,
    game_id: String,
    kind: String,
    at: u64,
    params: Value,
}
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Totals {
    total_seconds: u64,
    last_played_at: Option<u64>,
}
/// Last checkpoint of a session that has not finished yet.
#[derive(Serialize, Deserialize)]
struct Running {
    seconds: u64,
    at: u64,
}
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Store {
    next_id: u64,
    events: Vec<Event>,
    totals: BTreeMap<String, Totals>,
    running: BTreeMap<String, Running>,
}
fn now_ms() -> u64 {
    (now() * 1000.0) as u64
}
pub struct Activity {
    path: PathBuf,
    store: Store,
}
impl Activity {
    /// Loads the history. A session left running by a crash is closed at its last checkpoint.
    pub fn load(path: PathBuf) -> Self {
        let store = fs::json(&path)
            .ok()
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        let mut result = Self { path, store };
        let interrupted = std::mem::take(&mut result.store.running);
        if !interrupted.is_empty() {
            for (game, running) in interrupted {
                result.played(&game, running.seconds, running.at);
            }
            result.save();
        }
        result
    }
    fn save(&self) {
        if let Ok(value) = serde_json::to_value(&self.store) {
            let _ = fs::atomic_json(&self.path, &value);
        }
    }
    fn push(&mut self, game: &str, kind: &str, at: u64, params: Value) {
        self.store.next_id = self.store.next_id.saturating_add(1);
        self.store.events.push(Event {
            id: self.store.next_id,
            game_id: game.into(),
            kind: kind.into(),
            at,
            params,
        });
        let excess = self.store.events.len().saturating_sub(MAX_EVENTS);
        self.store.events.drain(..excess);
    }
    fn played(&mut self, game: &str, seconds: u64, at: u64) {
        let totals = self.store.totals.entry(game.into()).or_default();
        totals.total_seconds = totals.total_seconds.saturating_add(seconds);
        totals.last_played_at = Some(at);
        self.push(game, "played", at, json!({ "seconds": seconds }));
    }
    pub fn record(&mut self, game: &str, kind: &str, params: Value) {
        self.push(game, kind, now_ms(), params);
        self.save();
    }
    /// Persists a running session, at most once per minute.
    pub fn checkpoint(&mut self, game: &str, seconds: u64) {
        let saved = self.store.running.get(game).map_or(0, |r| r.seconds);
        if seconds >= saved.saturating_add(CHECKPOINT_SECONDS) {
            self.store.running.insert(
                game.into(),
                Running {
                    seconds,
                    at: now_ms(),
                },
            );
            self.save();
        }
    }
    pub fn finish(&mut self, game: &str, seconds: u64) {
        self.store.running.remove(game);
        self.played(game, seconds, now_ms());
        self.save();
    }
    /// Totals include the running session, when there is one.
    pub fn playtime(&self, game: &str, session: Option<u64>) -> Value {
        let now = now_ms();
        let week: u64 = self
            .store
            .events
            .iter()
            .filter(|e| {
                e.game_id == game && e.kind == "played" && e.at >= now.saturating_sub(WEEK_MS)
            })
            .filter_map(|e| e.params["seconds"].as_u64())
            .fold(0, u64::saturating_add);
        let totals = self.store.totals.get(game);
        let total = totals.map_or(0, |t| t.total_seconds);
        let current = session.unwrap_or(0);
        json!({
            "total_seconds": total.saturating_add(current),
            "week_seconds": week.saturating_add(current),
            "last_played_at": if session.is_some() { Some(now) } else { totals.and_then(|t| t.last_played_at) },
            "session_seconds": session,
        })
    }
    /// The newest events first.
    pub fn recent(&self) -> Value {
        json!(self
            .store
            .events
            .iter()
            .rev()
            .take(RECENT)
            .collect::<Vec<_>>())
    }
}
