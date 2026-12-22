//! Background download and on-disk cache of news images (`cache()/news-images/`).
//! Requests return immediately; nothing here runs under the engine lock.
use crate::{fs, install, msg, news, require, Error, Result};
use serde_json::{json, Map, Value};
use std::{
    collections::{HashMap, VecDeque},
    io::Read,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
    time::{Duration, Instant, SystemTime},
};
const MAX_URLS: usize = 20;
const MAX_WORKERS: usize = 4;
const MAX_QUEUE: usize = 200;
const IMAGE_LIMIT: u64 = 8 * 1024 * 1024;
const CACHE_LIMIT: u64 = 200 * 1024 * 1024;
const RETRY: Duration = Duration::from_secs(60);
const EXTENSIONS: [&str; 4] = ["png", "jpg", "gif", "webp"];
struct Job {
    url: String,
    key: String,
    folder: PathBuf,
}
enum Entry {
    Loading,
    Failed(Instant, Value),
}
#[derive(Default)]
struct Queue {
    entries: HashMap<String, Entry>,
    waiting: VecDeque<Job>,
    workers: usize,
}
static QUEUE: Mutex<Option<Queue>> = Mutex::new(None);
fn queue() -> MutexGuard<'static, Option<Queue>> {
    QUEUE.lock().unwrap_or_else(|e| e.into_inner())
}
/// The image type, decided by its magic bytes and never by the address or headers.
fn sniff(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("png")
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("jpg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("gif")
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("webp")
    } else {
        None
    }
}
fn cached(folder: &Path, key: &str) -> Option<PathBuf> {
    EXTENSIONS
        .iter()
        .map(|ext| folder.join(format!("{key}.{ext}")))
        .find(|p| std::fs::symlink_metadata(p).is_ok_and(|m| m.is_file()))
}
/// Removes the oldest files until the folder fits in `limit`; `keep` survives.
fn prune(folder: &Path, keep: &Path, limit: u64) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    let mut files: Vec<(SystemTime, u64, PathBuf)> = entries
        .flatten()
        .filter_map(|e| {
            let m = e.path().symlink_metadata().ok()?;
            m.is_file().then(|| {
                (
                    m.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                    m.len(),
                    e.path(),
                )
            })
        })
        .collect();
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    files.sort();
    for (_, size, path) in files {
        if total <= limit {
            break;
        }
        if path != keep && std::fs::remove_file(&path).is_ok() {
            total -= size;
        }
    }
}
fn download(job: &Job) -> Result<()> {
    let response = reqwest::blocking::Client::builder()
        .https_only(!cfg!(test))
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|_| Error::new("errors.news.imageFailed"))?
        .get(crate::outbound(job.url.clone()))
        .send()
        .map_err(|_| Error::new("errors.news.imageFailed"))?;
    require(response.status().as_u16() == 200, "errors.news.imageFailed")?;
    let mut bytes = Vec::new();
    response
        .take(IMAGE_LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Error::new("errors.news.imageFailed"))?;
    require(
        bytes.len() as u64 <= IMAGE_LIMIT,
        "errors.news.imageTooLarge",
    )?;
    let extension = sniff(&bytes).ok_or_else(|| Error::new("errors.news.imageInvalid"))?;
    let path = job.folder.join(format!("{}.{extension}", job.key));
    fs::atomic(&path, &bytes)?;
    prune(&job.folder, &path, CACHE_LIMIT);
    Ok(())
}
fn work() {
    loop {
        let job = {
            let mut guard = queue();
            let state = guard.get_or_insert_with(Queue::default);
            match state.waiting.pop_front() {
                Some(job) => job,
                None => {
                    state.workers -= 1;
                    return;
                }
            }
        };
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| download(&job)))
            .unwrap_or_else(|_| Err(Error::new("errors.news.imageFailed")));
        let mut guard = queue();
        let state = guard.get_or_insert_with(Queue::default);
        match result {
            Ok(()) => state.entries.remove(&job.key),
            Err(error) => state
                .entries
                .insert(job.key, Entry::Failed(Instant::now(), error.message())),
        };
    }
}
fn status(folder: &Path, value: &str) -> Value {
    let done = |path: Option<PathBuf>, loading: bool, error: Value| json!({"path":path,"loading":loading,"error":error});
    let Some(url) = news::download_url(value) else {
        return done(None, false, msg("errors.news.imageNotAllowed"));
    };
    let key = fs::sha(url.as_bytes());
    if let Some(path) = cached(folder, &key) {
        return done(Some(path), false, Value::Null);
    }
    let mut guard = queue();
    let state = guard.get_or_insert_with(Queue::default);
    match state.entries.get(&key) {
        Some(Entry::Loading) => return done(None, true, Value::Null),
        Some(Entry::Failed(at, error)) if at.elapsed() < RETRY => {
            return done(None, false, error.clone())
        }
        _ => {}
    }
    // A full queue leaves the URL for a later request.
    if state.waiting.len() < MAX_QUEUE {
        state
            .entries
            .retain(|_, e| !matches!(e, Entry::Failed(at, _) if at.elapsed() >= RETRY));
        state.entries.insert(key.clone(), Entry::Loading);
        state.waiting.push_back(Job {
            url,
            key,
            folder: folder.to_owned(),
        });
        if state.workers < MAX_WORKERS {
            state.workers += 1;
            std::thread::spawn(work);
        }
    }
    done(None, true, Value::Null)
}
pub fn request(payload: &Value) -> Value {
    let game = payload["game_id"]
        .as_str()
        .and_then(crate::games::get)
        .filter(|g| g.news.is_some());
    if game.is_none() {
        return json!({"error":msg("errors.news.notConfigured")});
    }
    let Some(urls) = payload["urls"]
        .as_array()
        .filter(|v| v.len() <= MAX_URLS && v.iter().all(Value::is_string))
    else {
        return json!({"error":msg("errors.request.invalid")});
    };
    let folder = install::cache().join("news-images");
    let images: Map<String, Value> = urls
        .iter()
        .filter_map(Value::as_str)
        .map(|url| (url.to_string(), status(&folder, url)))
        .collect();
    json!({ "images": images })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn content_is_sniffed_by_magic_bytes() {
        assert_eq!(sniff(b"\x89PNG\r\n\x1a\nrest"), Some("png"));
        assert_eq!(sniff(&[0xff, 0xd8, 0xff, 0xe0]), Some("jpg"));
        assert_eq!(sniff(b"GIF89a"), Some("gif"));
        assert_eq!(sniff(b"RIFF\0\0\0\0WEBPVP8 "), Some("webp"));
        for bytes in [&b"<svg></svg>"[..], b"<html>", b"RIFF\0\0\0\0WAVE", b""] {
            assert_eq!(sniff(bytes), None);
        }
    }
    #[test]
    fn pruning_removes_the_oldest_files_and_keeps_the_new_one() {
        let temp = tempfile::tempdir().unwrap();
        let file = |name: &str, age: u64| {
            let path = temp.path().join(name);
            std::fs::write(&path, [0u8; 10]).unwrap();
            let time = SystemTime::now() - Duration::from_secs(age);
            std::fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(time)
                .unwrap();
            path
        };
        let (old, mid, new) = (file("old", 300), file("mid", 200), file("new", 100));
        prune(temp.path(), &new, 20);
        assert!(!old.exists() && mid.exists() && new.exists());
        prune(temp.path(), &new, 0);
        assert!(!mid.exists() && new.exists());
    }
}
