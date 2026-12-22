//! Public editorial content. Independent worker/cache; never uses account sessions.
use crate::{
    fs,
    games::{self, Game, News},
    install, msg, news_read, require, Error, Result,
};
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
/// A game's catalog id together with its news configuration.
#[derive(Clone, Copy)]
struct Source<'a> {
    game: &'a str,
    news: &'a News,
}
fn source_of(game: &Game) -> Option<Source<'_>> {
    game.news.as_ref().map(|news| Source {
        game: &game.id,
        news,
    })
}
/// Key for the in-memory store and, with `.json`, the file under `cache/news/<game>/`.
fn store_key(game: &str, name: &str) -> String {
    format!("{game}/{name}")
}
fn cache_path(game: &str, name: &str) -> std::path::PathBuf {
    install::cache()
        .join("news")
        .join(game)
        .join(format!("{name}.json"))
}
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
fn source(n: Source, id: u64) -> String {
    format!("{}{id}", n.news.page)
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
fn official(n: Source, v: &Value) -> bool {
    v["channel_seq"].as_u64() == Some(n.news.channel)
        && n.news.boards.iter().any(|b| {
            v["board_seq"].as_u64() == Some(b.id)
                && v["user_info"]["channel_grade_code"]
                    .as_str()
                    .is_some_and(|grade| b.grades.iter().any(|g| g == grade))
        })
}
const IMAGE_HOST: &str = "d2x8kymwjom7h7.cloudfront.net";
/// STOVE serves thumbnails through `image.onstove.com/<W>x<H>//<origin host>/<path>`.
/// The proxy is unwrapped here so only the CDN origin ever reaches the UI.
fn unwrap_proxy(absolute: &str) -> Option<String> {
    let url = reqwest::Url::parse(absolute).ok()?;
    if url.scheme() != "https"
        || url.host_str() != Some("image.onstove.com")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
    {
        return None;
    }
    let rest = absolute.strip_prefix("https://image.onstove.com/")?;
    let (size, inner) = rest.split_once("//")?;
    let (w, h) = size.split_once('x')?;
    let digits = |s: &str| !s.is_empty() && s.len() <= 5 && s.bytes().all(|b| b.is_ascii_digit());
    (digits(w) && digits(h)).then(|| format!("https://{inner}"))
}
pub fn image_url(value: &str) -> Option<String> {
    let absolute = if value.starts_with("//") {
        format!("https:{value}")
    } else {
        value.to_string()
    };
    let absolute = unwrap_proxy(&absolute).unwrap_or(absolute);
    let url = reqwest::Url::parse(&absolute).ok()?;
    (url.scheme() == "https"
        && url.host_str() == Some(IMAGE_HOST)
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
fn item(n: Source, v: &Value) -> Result<Value> {
    require(official(n, v), "errors.news.unofficialArticle")?;
    let id = number(&v["article_id"])
        .filter(|v| *v > 0 && *v <= 9_007_199_254_740_991)
        .ok_or_else(|| Error::new("errors.news.invalidArticle"))?;
    Ok(
        json!({"id":id,"title":bounded(v,"title",300),"summary":bounded(v,"summary",600),"category":n.news.boards.iter().find(|b|v["board_seq"].as_u64()==Some(b.id)).unwrap().category,"published_at":number(&v["create_datetime"]).filter(|v|*v<=253_402_300_799_999).unwrap_or(0),"updated_at":number(&v["update_datetime"]).unwrap_or(0),"image":image_url(v["media_thumbnail_url"].as_str().unwrap_or("")),"url":source(n,id)}),
    )
}
fn feed(n: Source<'static>, previous: Option<Value>) -> Result<Value> {
    let workers:Vec<_>=n.news.boards.iter().map(|b|{let id=b.id;std::thread::spawn(move||public_get(&format!("/cwms/v3.0/article_group/BOARD/{id}/article/list?content_yn=Y&summary_yn=Y&sort_type_code=LATEST&translation_yn=N&page=1&size=6")))}).collect();
    let results = n
        .news
        .boards
        .iter()
        .zip(workers)
        .map(|(board, worker)| {
            let category = board.category.as_str();
            let items = worker
                .join()
                .ok()
                .and_then(|r| r.ok())
                .and_then(|v| v["list"].as_array().cloned())
                .map(|list| list.iter().filter_map(|v| item(n, v).ok()).collect());
            (category, items)
        })
        .collect();
    combine(n.game, results, previous.as_ref())
}
/// Assembles the feed. A failed board (`None`) reuses that category from `previous`.
fn combine(
    game: &str,
    results: Vec<(&str, Option<Vec<Value>>)>,
    previous: Option<&Value>,
) -> Result<Value> {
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
    Ok(json!({"game_id":game,"items":items,"partial":failures>0,"fetched_at":crate::now()*1000.0}))
}
fn article(n: Source, id: u64) -> Result<Value> {
    let v = public_get(&format!(
        "/cwms/v3.0/article?article_id={id}&translation_yn=N&request_id=CM"
    ))?;
    article_from(n, &v, id)
}
fn article_from(n: Source, v: &Value, id: u64) -> Result<Value> {
    let mut result = item(n, v)?;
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
fn valid_cache(n: Source, v: &Value, id: Option<u64>) -> bool {
    let valid_item = |item: &Value| {
        item["id"]
            .as_u64()
            .is_some_and(|id| id > 0 && id <= 9_007_199_254_740_991)
            && item["title"].as_str().is_some_and(|s| s.len() <= 1200)
            && item["summary"].as_str().is_some_and(|s| s.len() <= 2400)
            && item["category"]
                .as_str()
                .is_some_and(|s| n.news.boards.iter().any(|b| s == b.category))
            && item["published_at"]
                .as_u64()
                .is_some_and(|v| v <= 253_402_300_799_999)
            && item["url"].as_str() == item["id"].as_u64().map(|id| source(n, id)).as_deref()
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
            v["game_id"] == n.game
                && v["items"]
                    .as_array()
                    .is_some_and(|items| items.len() <= 24 && items.iter().all(valid_item))
        }
}
/// Also allows the static host STOVE uses for some artwork; only the image cache uses it.
pub(crate) fn download_url(value: &str) -> Option<String> {
    image_url(value).or_else(|| {
        let url = reqwest::Url::parse(value).ok()?;
        (url.scheme() == "https"
            && url.host_str() == Some("static-pubcomm.onstove.com")
            && url.username().is_empty()
            && url.password().is_none()
            && url.port().is_none())
        .then(|| url.to_string())
    })
}
/// Ids of the feed currently known for a game, from memory or the disk cache.
pub(crate) fn feed_ids(game: &Game) -> Vec<u64> {
    let ids = |v: &Value| -> Vec<u64> {
        v["items"]
            .as_array()
            .map(|a| a.iter().filter_map(|i| i["id"].as_u64()).collect())
            .unwrap_or_default()
    };
    let memory = STORE.get().and_then(|store| {
        let state = store.lock().ok()?;
        let entry = state.entries.get(&store_key(&game.id, "feed"))?;
        entry.value.as_ref().map(ids)
    });
    memory.unwrap_or_else(|| {
        fs::json(&cache_path(&game.id, "feed"))
            .ok()
            .zip(source_of(game))
            .filter(|(v, n)| valid_cache(*n, v, None))
            .map(|(v, _)| ids(&v))
            .unwrap_or_default()
    })
}
/// Returns immediately. Network operations run outside both engine and store locks.
pub fn request(payload: &Value) -> Value {
    let Some(game) = payload["game_id"].as_str().and_then(games::get) else {
        return json!({"error":msg("errors.news.notConfigured")});
    };
    request_game(game, payload)
}
fn request_game(game: &'static Game, payload: &Value) -> Value {
    let Some(n) = source_of(game) else {
        return json!({"error":msg("errors.news.notConfigured")});
    };
    let feed_key = store_key(&game.id, "feed");
    let id = payload["article_id"].as_u64();
    if !payload["article_id"].is_null() && id.is_none() {
        return json!({"error":msg("errors.news.invalidArticle")});
    }
    let name = id
        .map(|v| format!("article-{v}"))
        .unwrap_or_else(|| "feed".into());
    let key = store_key(&game.id, &name);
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
            .get(&feed_key)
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
            .filter(|(k, e)| !k.ends_with("/feed") && !e.loading)
            .min_by_key(|(_, e)| e.attempted)
            .map(|(k, _)| k.clone());
        if let Some(oldest) = oldest {
            state.entries.remove(&oldest);
        }
    }
    // Public cache only. Filenames are generated from a validated numeric ID.
    let path = cache_path(&game.id, &name);
    let e = state.entries.entry(key.clone()).or_default();
    if e.value.is_none() {
        if let Ok(bytes) = fs::read(&path, 2 * 1024 * 1024) {
            if let Ok(v) = serde_json::from_slice::<Value>(&bytes) {
                if valid_cache(n, &v, id) {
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
                    article(n, id)
                } else {
                    feed(n, previous)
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
    let mut result = json!({"news":e.value,"loading":e.loading,"error":e.error,"cached":e.value.is_some() && e.loading});
    drop(state);
    if id.is_none() && result["news"].is_object() {
        result["unread"] = json!(news_read::annotate(&game.id, &mut result["news"]));
    }
    result
}
#[cfg(test)]
mod tests {
    use super::*;
    fn czn() -> Source<'static> {
        source_of(games::primary()).unwrap()
    }
    /// A second game built in the test, never part of the shipped catalog.
    fn other() -> &'static Game {
        static OTHER: OnceLock<Game> = OnceLock::new();
        OTHER.get_or_init(|| {
            games::parse(
                r#"{"games":[{"id":"other-game","stove_id":"STOVE_OTHER","title":"Other",
                "brand":{"publisher":"P","hero":["O"],"artwork":"/o.webp","tagline":{"en":"a","es":"b"}},
                "news":{"channel":777,"language":"en","page":"https://page.onstove.com/other/en/view/",
                "boards":[{"id":1,"category":"updates","grades":["official","partner"]},
                          {"id":2,"category":"announcements","grades":["official"]}]}}]}"#,
            )
            .unwrap()
            .games
            .remove(0)
        })
    }
    fn channel() -> u64 {
        czn().news.channel
    }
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
    fn onstove_image_proxy_is_unwrapped_to_the_cdn_origin() {
        for url in [
            "//image.onstove.com/300x200//d2x8kymwjom7h7.cloudfront.net/a/b.png?x=1",
            "https://image.onstove.com/300x200//d2x8kymwjom7h7.cloudfront.net/a/b.png?x=1",
        ] {
            assert_eq!(
                image_url(url).as_deref(),
                Some("https://d2x8kymwjom7h7.cloudfront.net/a/b.png?x=1")
            );
        }
        for url in [
            "//image.onstove.com/300x200//evil.example/a.png",
            "//image.onstove.com/300x200//d2x8kymwjom7h7.cloudfront.net.evil.example/a.png",
            "//image.onstove.com/300x200//u@d2x8kymwjom7h7.cloudfront.net/a.png",
            "//image.onstove.com/axb//d2x8kymwjom7h7.cloudfront.net/a.png",
            "//image.onstove.com/d2x8kymwjom7h7.cloudfront.net/a.png",
            "//image.onstove.com/300x200//http://evil.example/a.png",
            "http://image.onstove.com/300x200//d2x8kymwjom7h7.cloudfront.net/a.png",
            "//evil.example/300x200//d2x8kymwjom7h7.cloudfront.net/a.png",
        ] {
            assert!(image_url(url).is_none(), "{url}");
        }
    }
    #[test]
    fn only_editorial_boards_and_official_channel_are_accepted() {
        let n = czn();
        let mut v = json!({"channel_seq":channel(),"board_seq":139238,"article_id":12,"title":"Notice","user_info":{"channel_grade_code":"official"}});
        assert!(item(n, &v).is_ok());
        v["article_id"] = json!("12");
        assert_eq!(item(n, &v).unwrap()["id"], 12);
        v["channel_seq"] = json!(123);
        assert!(item(n, &v).is_err());
        v["channel_seq"] = json!(channel());
        v["user_info"]["channel_grade_code"] = json!("user");
        assert!(item(n, &v).is_err());
    }
    fn raw(id: u64, board: u64, ts: u64) -> Value {
        json!({"channel_seq":channel(),"board_seq":board,"article_id":id,"title":"T","summary":"S","create_datetime":ts,"user_info":{"channel_grade_code":"official"}})
    }
    fn items(ids: &[(u64, u64)], board: u64) -> Vec<Value> {
        ids.iter()
            .map(|&(id, ts)| item(czn(), &raw(id, board, ts)).unwrap())
            .collect()
    }
    fn feed_of(
        results: Vec<(&str, Option<Vec<Value>>)>,
        previous: Option<&Value>,
    ) -> Result<Value> {
        combine("chaos-zero-nightmare", results, previous)
    }
    #[test]
    fn large_articles_pass_and_oversized_are_rejected() {
        let mut v = raw(5, 142421, 1);
        v["content"] = json!("x".repeat(200 * 1024));
        let ok = article_from(czn(), &v, 5).unwrap();
        assert!(valid_cache(czn(), &ok, Some(5)));
        v["content"] = json!("x".repeat(ARTICLE_LIMIT + 1));
        assert_eq!(
            article_from(czn(), &v, 5).unwrap_err().message()["key"],
            "errors.news.articleTooLargeSeeOriginal"
        );
    }
    #[test]
    fn combine_reuses_previous_category_for_failed_board() {
        let prev = feed_of(
            vec![
                ("updates", Some(items(&[(1, 10), (2, 20)], 142421))),
                ("incidents", Some(items(&[(3, 30)], 142488))),
            ],
            None,
        )
        .unwrap();
        assert_eq!(prev["partial"], false);
        let v = feed_of(
            vec![
                ("updates", None),
                ("incidents", Some(items(&[(3, 30)], 142488))),
            ],
            Some(&prev),
        )
        .unwrap();
        assert_eq!(v["partial"], true);
        assert_eq!(v["items"].as_array().unwrap().len(), 3);
        assert!(valid_cache(czn(), &v, None));
        let v = feed_of(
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
        let err = feed_of(vec![("updates", None), ("incidents", None)], Some(&prev)).unwrap_err();
        assert_eq!(err.message()["key"], "errors.news.loadFailedKeepPlaying");
    }
    #[test]
    fn combine_dedups_sorts_and_caps() {
        let many: Vec<(u64, u64)> = (1..=30).map(|i| (i, i * 10)).collect();
        let v = feed_of(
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
        assert!(valid_cache(czn(), &v, None));
    }
    #[test]
    fn corrupted_cache_is_rejected() {
        assert!(!valid_cache(
            czn(),
            &json!({"game_id":games::primary().id,"items":[{"id":1}],"fetched_at":10}),
            None
        ));
        assert!(!valid_cache(
            czn(),
            &json!({"article":{"id":1,"content":"x"},"fetched_at":10}),
            Some(1)
        ));
    }
    #[test]
    fn unknown_games_and_unlisted_articles_never_fetch() {
        assert!(request(&json!({"game_id":"unknown"}))["error"]["key"].is_string());
        assert!(
            request(&json!({"game_id":games::primary().id,"article_id":999999999}))["error"]["key"]
                .is_string()
        );
    }
    #[test]
    fn games_without_news_are_not_configured() {
        let none = games::parse(
            r#"{"games":[{"id":"n","stove_id":"S","title":"N","brand":{"publisher":"P","hero":["N"],"artwork":"/n","tagline":{}}}]}"#,
        )
        .unwrap();
        assert!(source_of(&none.games[0]).is_none());
    }
    #[test]
    fn a_second_game_uses_its_own_channel_boards_page_and_grades() {
        let o = source_of(other()).unwrap();
        let article = |channel: u64, board: u64, grade: &str| json!({"channel_seq":channel,"board_seq":board,"article_id":9,"title":"T","user_info":{"channel_grade_code":grade}});
        // Its own boards and channel, including its own accepted grades.
        assert!(item(o, &article(777, 1, "official")).is_ok());
        assert!(item(o, &article(777, 1, "partner")).is_ok());
        assert_eq!(
            item(o, &article(777, 2, "official")).unwrap()["category"],
            "announcements"
        );
        assert_eq!(
            item(o, &article(777, 1, "official")).unwrap()["url"],
            "https://page.onstove.com/other/en/view/9"
        );
        // A board's grades are per board, and CZN's channel/boards are foreign here.
        assert!(item(o, &article(777, 2, "partner")).is_err());
        assert!(item(o, &article(channel(), 1, "official")).is_err());
        assert!(item(o, &article(777, 139238, "official")).is_err());
        // And the other way around: CZN never accepts the second game's articles.
        assert!(item(czn(), &article(777, 1, "official")).is_err());
        assert!(item(czn(), &article(channel(), 139238, "partner")).is_err());
        // Cached feeds do not cross games.
        let feed = combine(
            "other-game",
            vec![(
                "updates",
                Some(vec![item(o, &article(777, 1, "official")).unwrap()]),
            )],
            None,
        )
        .unwrap();
        assert_eq!(feed["game_id"], "other-game");
        assert!(valid_cache(o, &feed, None));
        assert!(!valid_cache(czn(), &feed, None));
    }
    #[test]
    fn cache_and_store_keys_are_namespaced_by_game() {
        let a = cache_path(&games::primary().id, "feed");
        let b = cache_path("other-game", "feed");
        assert_ne!(a, b);
        assert!(a.ends_with("news/chaos-zero-nightmare/feed.json"));
        assert!(cache_path("other-game", "article-4").ends_with("news/other-game/article-4.json"));
        assert_ne!(store_key("a", "feed"), store_key("b", "feed"));
    }
}
