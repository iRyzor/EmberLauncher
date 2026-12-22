//! games/catalog.json: the only per-game data the UI knows.

use serde_json::Value;
use std::sync::OnceLock;

#[derive(Clone, Debug, Default)]
pub struct Game {
    pub id: String,
    pub stove_id: String,
    pub title: String,
    pub publisher: String,
    pub hero: Vec<String>,
    pub artwork: Option<String>,
    pub experimental: bool,
    /// Display name of the anti-cheat.
    pub anticheat: Option<String>,
    pub terms_url: Option<String>,
    pub news_page: Option<String>,
    pub categories: Vec<String>,
    pub installable: bool,
}

pub fn parse(raw: &str) -> Vec<Game> {
    let value: Value = serde_json::from_str(raw).unwrap_or_default();
    let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
    value["games"]
        .as_array()
        .map(|games| {
            games
                .iter()
                .map(|g| {
                    let mut categories: Vec<String> = Vec::new();
                    for board in g["news"]["boards"].as_array().into_iter().flatten() {
                        let c = text(&board["category"]);
                        if !categories.contains(&c) {
                            categories.push(c);
                        }
                    }
                    Game {
                        id: text(&g["id"]),
                        stove_id: text(&g["stove_id"]),
                        title: text(&g["title"]),
                        publisher: text(&g["brand"]["publisher"]),
                        hero: g["brand"]["hero"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .map(text)
                            .collect(),
                        artwork: g["brand"]["artwork"].as_str().map(Into::into),
                        experimental: g["experimental"] == true,
                        anticheat: g["install"]["anticheat"].as_str().map(|a| {
                            match a {
                                "stove-shield" => "STOVE Shield",
                                "xigncode3" => "XIGNCODE3",
                                other => other,
                            }
                            .into()
                        }),
                        terms_url: g["terms_url"].as_str().map(Into::into),
                        news_page: g["news"]["page"].as_str().map(Into::into),
                        categories,
                        installable: g["install"].is_object(),
                    }
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn games() -> &'static [Game] {
    static GAMES: OnceLock<Vec<Game>> = OnceLock::new();
    GAMES.get_or_init(|| parse(include_str!("../../../games/catalog.json")))
}

pub fn get(id: &str) -> Option<&'static Game> {
    games().iter().find(|g| g.id == id)
}
