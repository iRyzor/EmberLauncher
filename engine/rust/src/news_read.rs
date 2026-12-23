//! Read state of the news feed (`data()/news-read.json`): for each game a baseline date,
//! older than which everything counts as read, plus the ids read since.
use crate::{fs, games, install, news, now, require, Error, Result};
use serde_json::{json, Value};
use std::sync::Mutex;
const MAX_IDS: usize = 200;
const BASELINE_AGE_MS: u64 = 7 * 24 * 3600 * 1000;
static FILE: Mutex<()> = Mutex::new(());
fn path() -> std::path::PathBuf {
    install::data().join("news-read.json")
}
fn load() -> Value {
    fs::json(&path())
        .ok()
        .filter(|v| v["games"].is_object())
        .unwrap_or_else(|| json!({"games":{}}))
}
/// Adds `read` to every feed item and returns the unread count.
pub(crate) fn annotate(game: &str, feed: &mut Value) -> u64 {
    let _guard = FILE.lock();
    let mut state = load();
    let entry = &mut state["games"][game];
    if entry["baseline"].as_u64().is_none() {
        let baseline = ((now() * 1000.0) as u64).saturating_sub(BASELINE_AGE_MS);
        *entry = json!({"baseline":baseline,"read":[]});
        // An unwritable file only means the baseline is taken again next time.
        let _ = fs::atomic_json(&path(), &state);
    }
    let entry = &state["games"][game];
    let baseline = entry["baseline"].as_u64().unwrap_or(0);
    let read = entry["read"].as_array();
    let mut unread = 0;
    if let Some(items) = feed["items"].as_array_mut() {
        for item in items {
            let seen = item["published_at"].as_u64().unwrap_or(0) < baseline
                || read.is_some_and(|ids| ids.contains(&item["id"]));
            item["read"] = json!(seen);
            unread += u64::from(!seen);
        }
    }
    unread
}
fn mark(game: &str, ids: &[u64]) -> Result<()> {
    let _guard = FILE.lock();
    let mut state = load();
    let entry = &mut state["games"][game];
    if entry["baseline"].as_u64().is_none() {
        let baseline = ((now() * 1000.0) as u64).saturating_sub(BASELINE_AGE_MS);
        *entry = json!({"baseline":baseline,"read":[]});
    }
    let mut read: Vec<u64> = entry["read"]
        .as_array()
        .map(|v| v.iter().filter_map(Value::as_u64).collect())
        .unwrap_or_default();
    for id in ids {
        if !read.contains(id) {
            read.push(*id);
        }
    }
    let excess = read.len().saturating_sub(MAX_IDS);
    read.drain(..excess);
    entry["read"] = json!(read);
    fs::atomic_json(&path(), &state)
}
fn apply(payload: &Value) -> Result<()> {
    let game = payload["game_id"]
        .as_str()
        .and_then(games::get)
        .filter(|g| g.news.is_some())
        .ok_or_else(|| Error::new("errors.news.notConfigured"))?;
    let ids: Vec<u64> = if payload["all"] == true {
        news::feed_ids(game)
    } else {
        let list = payload["ids"]
            .as_array()
            .filter(|v| v.len() <= MAX_IDS)
            .ok_or_else(|| Error::new("errors.request.invalid"))?;
        let ids: Vec<u64> = list.iter().filter_map(Value::as_u64).collect();
        require(ids.len() == list.len(), "errors.request.invalid")?;
        ids
    };
    mark(&game.id, &ids)
}
pub fn request(payload: &Value) -> Value {
    match apply(payload) {
        Ok(()) => json!({"ok":true}),
        Err(error) => json!({"error":error.message()}),
    }
}
