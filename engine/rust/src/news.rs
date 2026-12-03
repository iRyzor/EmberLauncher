//! Public editorial content. Independent worker/cache; never uses account sessions.
use crate::{fs, install, msg, require, Error, Result};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    io::Read,
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};
const LIMIT: u64 = 2 * 1024 * 1024;
const ARTICLE_LIMIT: usize = 512 * 1024;
const TTL: Duration = Duration::from_secs(900);
pub const GAME_KEY: &str = "chaos-zero-nightmare";
const CHANNEL: u64 = 11034;
const BOARDS: &[(u64, &str)] = &[
    (142421, "updates"),
    (142488, "incidents"),
    (139238, "announcements"),
    (139239, "teamNotes"),
];
#[derive(Default)]
struct Entry {
    value: Option<Value>,
    loading: bool,
    error: Option<Value>,
    attempted: Option<Instant>,
    partial: bool,
}
#[derive(Default)]
struct Store {
    entries: HashMap<String, Entry>,
}
static STORE: OnceLock<Arc<Mutex<Store>>> = OnceLock::new();
fn source(id: u64) -> String {
    format!("https://page.onstove.com/chaoszeronightmare/en/view/{id}")
}
fn public_get(path: &str) -> Result<Value> {
    let response = reqwest::blocking::Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(12))
        .build()
        .map_err(|_| Error::new("errors.news.queryFailed"))?
        .get(format!("https://api.onstove.com{path}"))
        .header("Accept", "application/json")
        .send()
        .map_err(|_| Error::new("errors.news.queryFailed"))?;
    require(
        response.status().is_success(),
        "errors.news.stoveQueryFailed",
    )?;
    let mut bytes = Vec::new();
    response.take(LIMIT + 1).read_to_end(&mut bytes)?;
    require(bytes.len() as u64 <= LIMIT, "errors.news.articleTooLarge")?;
    let envelope: Value = serde_json::from_slice(&bytes)?;
    require(
        envelope["code"].as_i64() == Some(0),
        "errors.news.stoveFailed",
    )?;
    Ok(envelope["value"].clone())
}
fn bounded(v: &Value, key: &str, max: usize) -> String {
    v[key].as_str().unwrap_or("").chars().take(max).collect()
}
fn official(v: &Value) -> bool {
    v["channel_seq"].as_u64() == Some(CHANNEL)
        && BOARDS
            .iter()
            .any(|(id, _)| v["board_seq"].as_u64() == Some(*id))
        && v["user_info"]["channel_grade_code"] == "official"
}
pub fn image_url(value: &str) -> Option<String> {
    let absolute = if value.starts_with("//") {
        format!("https:{value}")
    } else {
        value.to_string()
    };
    let url = reqwest::Url::parse(&absolute).ok()?;
    (url.scheme() == "https"
        && url.host_str() == Some("d2x8kymwjom7h7.cloudfront.net")
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none())
    .then_some(absolute)
}
fn number(v: &Value) -> Option<u64> {
    v.as_u64().or_else(|| {
        v.as_str()
            .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|s| s.parse().ok())
    })
}
fn item(v: &Value) -> Result<Value> {
    require(official(v), "errors.news.unofficialArticle")?;
    let id = number(&v["article_id"])
        .filter(|v| *v > 0 && *v <= 9_007_199_254_740_991)
        .ok_or_else(|| Error::new("errors.news.invalidArticle"))?;
    Ok(
        json!({"id":id,"title":bounded(v,"title",300),"summary":bounded(v,"summary",600),"category":BOARDS.iter().find(|(id,_)|v["board_seq"].as_u64()==Some(*id)).unwrap().1,"published_at":number(&v["create_datetime"]).filter(|v|*v<=253_402_300_799_999).unwrap_or(0),"updated_at":number(&v["update_datetime"]).unwrap_or(0),"image":image_url(v["media_thumbnail_url"].as_str().unwrap_or("")),"url":source(id)}),
    )
}
fn feed(previous: Option<Value>) -> Result<Value> {
    let workers:Vec<_>=BOARDS.iter().map(|&(id,_)|std::thread::spawn(move||public_get(&format!("/cwms/v3.0/article_group/BOARD/{id}/article/list?content_yn=Y&summary_yn=Y&sort_type_code=LATEST&translation_yn=N&page=1&size=6")))).collect();
    let results = BOARDS
        .iter()
        .zip(workers)
        .map(|(&(_, category), worker)| {
            let items = worker
                .join()
                .ok()
                .and_then(|r| r.ok())
                .and_then(|v| v["list"].as_array().cloned())
                .map(|list| list.iter().filter_map(|v| item(v).ok()).collect());
            (category, items)
        })
        .collect();
    combine(results, previous.as_ref())
}
/// Assembles the feed. A failed board (`None`) reuses that category from `previous`.
fn combine(results: Vec<(&str, Option<Vec<Value>>)>, previous: Option<&Value>) -> Result<Value> {
    let failures = results.iter().filter(|(_, items)| items.is_none()).count();
    require(
        failures < results.len(),
        "errors.news.loadFailedKeepPlaying",
    )?;
    let mut items = Vec::new();
    for (category, fetched) in results {
        match fetched {
            Some(list) => items.extend(list),
            None => {
                if let Some(old) = previous.and_then(|p| p["items"].as_array()) {
                    items.extend(
                        old.iter()
                            .filter(|v| v["category"].as_str() == Some(category))
                            .cloned(),
                    );
                }
            }
        }
    }
    items.sort_by_key(|v| std::cmp::Reverse(v["published_at"].as_u64().unwrap_or(0)));
    let mut seen = std::collections::HashSet::new();
    items.retain(|v| seen.insert(v["id"].as_u64()));
    items.truncate(24);
    Ok(
        json!({"game_id":GAME_KEY,"items":items,"partial":failures>0,"fetched_at":crate::now()*1000.0}),
    )
}
fn article(id: u64) -> Result<Value> {
    let v = public_get(&format!(
        "/cwms/v3.0/article?article_id={id}&translation_yn=N&request_id=CM"
    ))?;
    article_from(&v, id)
}
fn article_from(v: &Value, id: u64) -> Result<Value> {
    let mut result = item(v)?;
    require(
        result["id"].as_u64() == Some(id),
        "errors.news.unexpectedArticle",
    )?;
    let content = v["content"]
        .as_str()
        .ok_or_else(|| Error::new("errors.news.contentUnavailable"))?;
    require(
        content.len() <= ARTICLE_LIMIT,
        "errors.news.articleTooLargeSeeOriginal",
    )?;
    result["content"] = json!(content);
    Ok(json!({"article":result,"fetched_at":crate::now()*1000.0}))
}
fn valid_cache(v: &Value, id: Option<u64>) -> bool {
    let valid_item = |item: &Value| {
        item["id"]
            .as_u64()
            .is_some_and(|id| id > 0 && id <= 9_007_199_254_740_991)
            && item["title"].as_str().is_some_and(|s| s.len() <= 1200)
            && item["summary"].as_str().is_some_and(|s| s.len() <= 2400)
            && item["category"]
                .as_str()
                .is_some_and(|s| BOARDS.iter().any(|(_, label)| s == *label))
            && item["published_at"]
                .as_u64()
                .is_some_and(|v| v <= 253_402_300_799_999)
            && item["url"].as_str() == item["id"].as_u64().map(source).as_deref()
            && (item["image"].is_null()
                || item["image"]
                    .as_str()
                    .is_some_and(|s| image_url(s).is_some()))
    };
    v["fetched_at"]
        .as_f64()
        .is_some_and(|n| n > 0.0 && n <= 253_402_300_799_999.0)
        && if let Some(id) = id {
            v["article"]["id"].as_u64() == Some(id)
                && valid_item(&v["article"])
                && v["article"]["content"]
                    .as_str()
                    .is_some_and(|s| s.len() <= ARTICLE_LIMIT)
        } else {
            v["game_id"] == GAME_KEY
                && v["items"]
                    .as_array()
                    .is_some_and(|items| items.len() <= 24 && items.iter().all(valid_item))
        }
}
/// Returns immediately. Network operations run outside both engine and store locks.
pub fn request(payload: &Value) -> Value {
    if payload["game_id"].as_str() != Some(GAME_KEY) {
        return json!({"error":msg("errors.news.notConfigured")});
    }
    let id = payload["article_id"].as_u64();
    if !payload["article_id"].is_null() && id.is_none() {
        return json!({"error":msg("errors.news.invalidArticle")});
    }
    let key = id
        .map(|v| format!("article-{v}"))
        .unwrap_or_else(|| "feed".into());
    let store = STORE
        .get_or_init(|| Arc::new(Mutex::new(Store::default())))
        .clone();
    let mut state = match store.lock() {
        Ok(v) => v,
        Err(_) => return json!({"error":msg("errors.news.unavailable")}),
    };
    if let Some(id) = id {
        let known = state
            .entries
            .get("feed")
            .and_then(|e| e.value.as_ref())
            .and_then(|v| v["items"].as_array())
            .is_some_and(|a| a.iter().any(|v| v["id"].as_u64() == Some(id)));
        if !known {
            return json!({"error":msg("errors.news.selectArticle")});
        }
    }
    if !state.entries.contains_key(&key) && state.entries.len() >= 50 {
        let oldest = state
            .entries
            .iter()
            .filter(|(k, e)| k.as_str() != "feed" && !e.loading)
            .min_by_key(|(_, e)| e.attempted)
            .map(|(k, _)| k.clone());
        if let Some(oldest) = oldest {
            state.entries.remove(&oldest);
        }
    }
    // Public cache only. Filenames are generated from a validated numeric ID.
    let path = install::cache().join("news").join(format!("{key}.json"));
    let e = state.entries.entry(key.clone()).or_default();
    if e.value.is_none() {
        if let Ok(bytes) = fs::read(&path, 2 * 1024 * 1024) {
            if let Ok(v) = serde_json::from_slice::<Value>(&bytes) {
                if valid_cache(&v, id) {
                    e.value = Some(v);
                }
            }
        }
    }
    let forced = payload["refresh"] == true;
    let degraded = e.error.is_some() || e.partial;
    let refresh = !e.loading
        && e.attempted.is_none_or(|t| {
            t.elapsed() >= TTL
                || (forced && t.elapsed() >= Duration::from_secs(10))
                || (degraded && t.elapsed() >= Duration::from_secs(30))
        });
    let previous = if id.is_none() { e.value.clone() } else { None };
    if refresh {
        e.loading = true;
        e.attempted = Some(Instant::now());
        e.error = None;
        let store = store.clone();
        std::thread::spawn(move || {
            let result = std::panic::catch_unwind(|| {
                if let Some(id) = id {
                    article(id)
                } else {
                    feed(previous)
                }
            })
            .unwrap_or_else(|_| Err(Error::new("errors.news.loadFailed")));
            if let Ok(value) = &result {
                if let Some(parent) = path.parent() {
                    if fs::directory(parent, true).is_ok() {
                        let _ = fs::atomic_json(&path, value);
                    }
                }
            }
            if let Ok(mut state) = store.lock() {
                if let Some(e) = state.entries.get_mut(&key) {
                    e.loading = false;
                    match result {
                        Ok(v) => {
                            e.partial = v["partial"] == true;
                            e.value = Some(v);
                        }
                        Err(err) => e.error = Some(err.message()),
                    }
                }
            }
        });
    }
    json!({"news":e.value,"loading":e.loading,"error":e.error,"cached":e.value.is_some() && e.loading})
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn media_rejects_external_credentials_and_schemes() {
        assert!(image_url("//d2x8kymwjom7h7.cloudfront.net/a.png").is_some());
        for url in [
            "javascript:alert(1)",
            "http://d2x8kymwjom7h7.cloudfront.net/a",
            "https://evil.example/a",
            "https://user@d2x8kymwjom7h7.cloudfront.net/a",
        ] {
            assert!(image_url(url).is_none());
        }
    }
    #[test]
    fn only_editorial_boards_and_official_channel_are_accepted() {
        let mut v = json!({"channel_seq":CHANNEL,"board_seq":139238,"article_id":12,"title":"Notice","user_info":{"channel_grade_code":"official"}});
        assert!(item(&v).is_ok());
        v["article_id"] = json!("12");
        assert_eq!(item(&v).unwrap()["id"], 12);
        v["channel_seq"] = json!(123);
        assert!(item(&v).is_err());
        v["channel_seq"] = json!(CHANNEL);
        v["user_info"]["channel_grade_code"] = json!("user");
        assert!(item(&v).is_err());
    }
    fn raw(id: u64, board: u64, ts: u64) -> Value {
        json!({"channel_seq":CHANNEL,"board_seq":board,"article_id":id,"title":"T","summary":"S","create_datetime":ts,"user_info":{"channel_grade_code":"official"}})
    }
    fn items(ids: &[(u64, u64)], board: u64) -> Vec<Value> {
        ids.iter()
            .map(|&(id, ts)| item(&raw(id, board, ts)).unwrap())
            .collect()
    }
    #[test]
    fn large_articles_pass_and_oversized_are_rejected() {
        let mut v = raw(5, 142421, 1);
        v["content"] = json!("x".repeat(200 * 1024));
        let ok = article_from(&v, 5).unwrap();
        assert!(valid_cache(&ok, Some(5)));
        v["content"] = json!("x".repeat(ARTICLE_LIMIT + 1));
        assert_eq!(
            article_from(&v, 5).unwrap_err().message()["key"],
            "errors.news.articleTooLargeSeeOriginal"
        );
    }
    #[test]
    fn combine_reuses_previous_category_for_failed_board() {
        let prev = combine(
            vec![
                ("updates", Some(items(&[(1, 10), (2, 20)], 142421))),
                ("incidents", Some(items(&[(3, 30)], 142488))),
            ],
            None,
        )
        .unwrap();
        assert_eq!(prev["partial"], false);
        let v = combine(
            vec![
                ("updates", None),
                ("incidents", Some(items(&[(3, 30)], 142488))),
            ],
            Some(&prev),
        )
        .unwrap();
        assert_eq!(v["partial"], true);
        assert_eq!(v["items"].as_array().unwrap().len(), 3);
        assert!(valid_cache(&v, None));
        let v = combine(
            vec![
                ("updates", None),
                ("incidents", Some(items(&[(3, 30)], 142488))),
            ],
            None,
        )
        .unwrap();
        assert_eq!(v["partial"], true);
        assert_eq!(v["items"].as_array().unwrap().len(), 1);
    }
    #[test]
    fn combine_fails_when_all_boards_fail() {
        let prev = json!({"items":[]});
        let err = combine(vec![("updates", None), ("incidents", None)], Some(&prev)).unwrap_err();
        assert_eq!(err.message()["key"], "errors.news.loadFailedKeepPlaying");
    }
    #[test]
    fn combine_dedups_sorts_and_caps() {
        let many: Vec<(u64, u64)> = (1..=30).map(|i| (i, i * 10)).collect();
        let v = combine(
            vec![
                ("updates", Some(items(&many, 142421))),
                ("incidents", Some(items(&[(5, 999)], 142488))),
            ],
            None,
        )
        .unwrap();
        let list = v["items"].as_array().unwrap();
        assert_eq!(list.len(), 24);
        let ids: std::collections::HashSet<_> = list.iter().map(|v| v["id"].as_u64()).collect();
        assert_eq!(ids.len(), 24);
        assert!(list
            .windows(2)
            .all(|w| w[0]["published_at"].as_u64() >= w[1]["published_at"].as_u64()));
        assert!(valid_cache(&v, None));
    }
    #[test]
    fn corrupted_cache_is_rejected() {
        assert!(!valid_cache(
            &json!({"game_id":GAME_KEY,"items":[{"id":1}],"fetched_at":10}),
            None
        ));
        assert!(!valid_cache(
            &json!({"article":{"id":1,"content":"x"},"fetched_at":10}),
            Some(1)
        ));
    }
    #[test]
    fn unknown_games_and_unlisted_articles_never_fetch() {
        assert!(request(&json!({"game_id":"unknown"}))["error"]["key"].is_string());
        assert!(
            request(&json!({"game_id":GAME_KEY,"article_id":999999999}))["error"]["key"]
                .is_string()
        );
    }
}
