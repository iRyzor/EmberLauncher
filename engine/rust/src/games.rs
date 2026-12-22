//! Compiled-in game catalog (`games/catalog.json`). It is the only source of per-game
//! data: every allowlist (CDN host, manifest path, news boards) derives from it. SDK
//! hashes are informational only. It is embedded at build time and never read from disk
//! at runtime.
use crate::{Error, Result};
use serde::Deserialize;
use std::{collections::BTreeMap, sync::OnceLock};

const CATALOG: &str = include_str!("../../../games/catalog.json");

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Catalog {
    pub games: Vec<Game>,
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Game {
    pub id: String,
    pub stove_id: String,
    pub title: String,
    pub brand: Brand,
    pub news: Option<News>,
    /// Where the user accepts the game's current Terms of Use (see `terms_url_valid`).
    pub terms_url: Option<String>,
    pub install: Option<Install>,
    /// Untested on Linux: installing and launching need an explicit acceptance.
    #[serde(default)]
    pub experimental: bool,
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Brand {
    pub publisher: String,
    pub hero: Vec<String>,
    pub artwork: Option<String>,
    #[serde(default)]
    pub tagline: BTreeMap<String, String>,
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct News {
    pub channel: u64,
    pub language: String,
    pub page: String,
    pub boards: Vec<Board>,
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Board {
    pub id: u64,
    pub category: String,
    pub grades: Vec<String>,
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Upf {
    pub locale: String,
    pub type_code: u64,
}
/// How the distribution manifest is parsed and planned.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub enum ManifestFormat {
    #[serde(rename = "dpms-v1")]
    DpmsV1,
}
/// How the game is started once the SDK channel is ready.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub enum LaunchStrategy {
    /// The STOVE loader started with `install.launch_args`.
    #[serde(rename = "stove-loader")]
    StoveLoader,
}
/// The anti-cheat the game ships; it decides how risky running under Wine is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub enum Anticheat {
    #[serde(rename = "stove-shield")]
    StoveShield,
    #[serde(rename = "xigncode3")]
    Xigncode3,
}
/// Extra runtime components a game needs inside its Wine prefix.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub enum Dependency {
    #[serde(rename = "webview2")]
    Webview2,
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Install {
    pub folder: String,
    pub loader: String,
    pub sdk: String,
    pub boot_files: Vec<String>,
    pub cdn: String,
    /// SDK hashes seen to work in a real launch. Informational: it never gates
    /// updating, installing or launching.
    #[serde(default)]
    pub sdk_tested: Vec<String>,
    pub process_hints: Vec<String>,
    pub upf: Upf,
    pub manifest_format: ManifestFormat,
    pub launch: LaunchStrategy,
    /// Game-directory relative paths (forward slashes) handed to the loader.
    #[serde(default)]
    pub launch_args: Vec<String>,
    pub anticheat: Anticheat,
    pub dependencies: Vec<Dependency>,
}
impl Install {
    pub fn sdk_tested(&self, hash: &str) -> bool {
        self.sdk_tested.iter().any(|h| h == hash)
    }
    /// The loader arguments as Windows paths.
    pub fn windows_launch_args(&self) -> Vec<String> {
        self.launch_args
            .iter()
            .map(|a| a.replace('/', "\\"))
            .collect()
    }
    /// `WebView2Loader.dll` ships next to the SDK, relative to the game directory.
    pub fn webview2_loader(&self) -> std::path::PathBuf {
        std::path::Path::new(&self.sdk).with_file_name("WebView2Loader.dll")
    }
    pub fn needs(&self, dependency: Dependency) -> bool {
        self.dependencies.contains(&dependency)
    }
}
impl Game {
    /// Experimental games run only when the caller explicitly accepted the risk.
    pub fn require_accepted(&self, payload: &serde_json::Value) -> Result<()> {
        crate::require(
            !self.experimental || payload["accept_experimental"] == true,
            "errors.games.experimentalNotAccepted",
        )
    }
    /// Install data, or a clear error for news-only games.
    pub fn install(&self) -> Result<&Install> {
        self.install
            .as_ref()
            .ok_or_else(|| Error::new("errors.install.notSupported"))
    }
}
/// A terms page is `https://policy.onstove.com?...&game_id=<stove id>` and nothing
/// else: no credentials, port, fragment or odd characters.
pub fn terms_url_valid(url: &str, stove_id: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://policy.onstove.com") else {
        return false;
    };
    let Some(query) = rest.strip_prefix('?').or_else(|| rest.strip_prefix("/?")) else {
        return false;
    };
    if !query
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'=' | b'&'))
    {
        return false;
    }
    let mut ids = query.split('&').filter_map(|p| p.strip_prefix("game_id="));
    ids.next() == Some(stove_id) && ids.next().is_none()
}
pub fn parse(text: &str) -> std::result::Result<Catalog, serde_json::Error> {
    serde_json::from_str(text)
}
pub fn all() -> &'static [Game] {
    static CACHE: OnceLock<Catalog> = OnceLock::new();
    &CACHE
        .get_or_init(|| parse(CATALOG).expect("games/catalog.json is validated by tests"))
        .games
}
pub fn get(id: &str) -> Option<&'static Game> {
    all().iter().find(|g| g.id == id)
}
/// The first catalog game: the default for command-line tools and for state written
/// before games had ids (the pending-update pointer).
pub fn primary() -> &'static Game {
    all().first().expect("the catalog lists at least one game")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    const EN: &str = include_str!("../../../src/locales/en.json");
    const ES: &str = include_str!("../../../src/locales/es.json");
    fn hostname(host: &str) -> bool {
        !host.is_empty()
            && host.len() <= 253
            && host.split('.').count() >= 2
            && host.split('.').all(|label| {
                !label.is_empty()
                    && !label.starts_with('-')
                    && !label.ends_with('-')
                    && label
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            })
    }
    fn relative(path: &str) -> bool {
        !path.is_empty()
            && !path.starts_with('/')
            && !path.contains('\\')
            && !path.contains(':')
            && path
                .split('/')
                .all(|part| !part.is_empty() && part != "." && part != "..")
    }
    fn sha256(hash: &str) -> bool {
        hash.len() == 64 && hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    }
    fn folder(name: &str) -> bool {
        relative(name) && !name.contains('/')
    }
    #[test]
    fn catalog_is_valid() {
        let en: serde_json::Value = serde_json::from_str(EN).unwrap();
        let es: serde_json::Value = serde_json::from_str(ES).unwrap();
        assert!(!all().is_empty());
        assert_eq!(primary().id, "chaos-zero-nightmare");
        let mut ids = HashSet::new();
        let mut stove = HashSet::new();
        for g in all() {
            assert!(ids.insert(&g.id), "duplicate id");
            assert!(stove.insert(&g.stove_id), "duplicate stove id");
            assert!(get(&g.id).is_some());
            assert!(
                !g.id.is_empty()
                    && g.id
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            );
            assert!(
                !g.stove_id.is_empty()
                    && g.stove_id
                        .bytes()
                        .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
            );
            assert!(!g.title.is_empty());
            assert!(!g.brand.publisher.is_empty() && !g.brand.hero.is_empty());
            if let Some(artwork) = &g.brand.artwork {
                assert!(artwork.starts_with('/') && relative(&artwork[1..]));
            }
            // The tagline is optional, but when present it covers both languages.
            if !g.brand.tagline.is_empty() {
                for language in ["en", "es"] {
                    assert!(
                        g.brand.tagline.get(language).is_some_and(|t| !t.is_empty()),
                        "{} tagline {language}",
                        g.id
                    );
                }
            }
            if let Some(news) = &g.news {
                assert!(
                    news.page.starts_with("https://page.onstove.com/")
                        && news.page.ends_with('/')
                        && !news.page.contains(['?', '#', '\\', ' '])
                        && news.page.len() > "https://page.onstove.com//".len()
                );
                assert!(news.channel > 0 && !news.language.is_empty());
                assert!(!news.boards.is_empty());
                let mut boards = HashSet::new();
                for b in &news.boards {
                    assert!(boards.insert(b.id), "duplicate board");
                    assert!(!b.grades.is_empty() && b.grades.iter().all(|g| !g.is_empty()));
                    let key = format!("news.category.{}", b.category);
                    assert!(en.get(&key).is_some(), "en lacks {key}");
                    assert!(es.get(&key).is_some(), "es lacks {key}");
                }
            }
            if let Some(url) = &g.terms_url {
                assert!(terms_url_valid(url, &g.stove_id), "{} terms_url", g.id);
            }
            if let Some(i) = &g.install {
                assert!(folder(&i.folder));
                assert!(relative(&i.loader) && relative(&i.sdk));
                assert!(hostname(&i.cdn));
                assert!(i.sdk_tested.iter().all(|h| sha256(h)));
                assert!(i
                    .boot_files
                    .iter()
                    .all(|f| relative(f) && *f == f.to_lowercase()));
                assert!(!i.process_hints.is_empty());
                assert!(i
                    .process_hints
                    .iter()
                    .all(|h| !h.is_empty() && *h == h.to_lowercase()));
                assert!(i.upf.locale.len() == 2);
                for arg in &i.launch_args {
                    assert!(relative(arg), "unsafe launch arg {arg}");
                    assert!(
                        i.boot_files.contains(&arg.to_lowercase()),
                        "launch arg {arg} is not a boot file"
                    );
                }
                if i.anticheat != Anticheat::StoveShield {
                    assert!(g.experimental, "{} needs experimental", g.id);
                }
            }
        }
    }
    #[test]
    fn terms_urls_are_restricted_to_the_policy_site_and_the_game() {
        let ok = "https://policy.onstove.com?inflow_path=CP_PAGE&game_id=STOVE_X";
        assert!(terms_url_valid(ok, "STOVE_X"));
        assert!(terms_url_valid(
            "https://policy.onstove.com/?game_id=STOVE_X",
            "STOVE_X"
        ));
        assert!(!terms_url_valid(ok, "STOVE_Y"));
        for url in [
            "http://policy.onstove.com?game_id=STOVE_X",
            "https://policy.onstove.com.evil.example?game_id=STOVE_X",
            "https://evil.example?game_id=STOVE_X",
            "https://user@policy.onstove.com?game_id=STOVE_X",
            "https://policy.onstove.com@evil.example?game_id=STOVE_X",
            "https://policy.onstove.com:8443?game_id=STOVE_X",
            "https://policy.onstove.com?game_id=STOVE_X#frag",
            "https://policy.onstove.com/other?game_id=STOVE_X",
            "https://policy.onstove.com?game_id=STOVE_X&game_id=STOVE_Y",
            "https://policy.onstove.com?game_id=STOVE_XY",
            "https://policy.onstove.com?game_id=STOVE_X%20",
            "https://policy.onstove.com?inflow_path=CP_PAGE",
            "https://policy.onstove.com",
        ] {
            assert!(!terms_url_valid(url, "STOVE_X"), "{url}");
        }
        let mismatched = parse(&format!(
            r#"{{"games":[{{"id":"x","stove_id":"STOVE_X","title":"X","brand":{{"publisher":"P","hero":["X"]}},"terms_url":"{ok}"}}]}}"#
        ))
        .unwrap();
        assert_eq!(mismatched.games[0].terms_url.as_deref(), Some(ok));
    }
    #[test]
    fn news_only_games_reject_install_paths() {
        let synthetic = parse(
            r#"{"games":[{"id":"x","stove_id":"STOVE_X","title":"X","brand":{"publisher":"P","hero":["X"],"artwork":"/x.webp","tagline":{"en":"a","es":"b"}}}]}"#,
        )
        .unwrap();
        let game = &synthetic.games[0];
        assert_eq!(
            game.install().unwrap_err().key,
            "errors.install.notSupported"
        );
        assert!(parse(r#"{"games":[{"unknown":1}]}"#).is_err());
    }
}
