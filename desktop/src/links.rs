//! Allowlists for everything that leaves the app, and news HTML sanitising.
//! The rules mirror src-tauri/src/main.rs and src/newsContent.ts.

use crate::model::catalog::Game;
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    process::Command,
};

pub const CREATOR: &str = "https://github.com/iRyzor";
const IMAGE_HOSTS: [&str; 2] = [
    "d2x8kymwjom7h7.cloudfront.net",
    "static-pubcomm.onstove.com",
];

/// A news link is `<catalog news page><digits>`.
pub fn news_link_allowed(url: &str, games: &[Game]) -> bool {
    games
        .iter()
        .filter_map(|g| g.news_page.as_deref())
        .any(|page| {
            page.starts_with("https://page.onstove.com/")
                && page.ends_with('/')
                && url.strip_prefix(page).is_some_and(|id| {
                    !id.is_empty() && id.len() <= 20 && id.bytes().all(|b| b.is_ascii_digit())
                })
        })
}

fn terms_url_valid(url: &str, stove_id: &str) -> bool {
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

pub fn terms_link(game: &Game) -> Option<&str> {
    let url = game.terms_url.as_deref()?;
    terms_url_valid(url, &game.stove_id).then_some(url)
}

fn host_path(url: &str) -> Option<(&str, &str)> {
    let rest = url.strip_prefix("https://")?;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    Some((&rest[..end], &rest[end..]))
}

/// The absolute form of an image the engine may download, else None.
pub fn image_url(value: &str) -> Option<String> {
    let absolute = if value.starts_with("//") {
        format!("https:{value}")
    } else {
        value.to_string()
    };
    if absolute.len() > 2048 || absolute.chars().any(|c| c.is_control() || c == ' ') {
        return None;
    }
    let (host, path) = host_path(&absolute)?;
    if IMAGE_HOSTS.contains(&host) {
        return Some(absolute);
    }
    // STOVE's resizing proxy wraps an allowed origin; the engine unwraps it.
    if host == "image.onstove.com" {
        let (size, inner) = path.strip_prefix('/')?.split_once("//")?;
        let (w, h) = size.split_once('x')?;
        let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        let inner_host = inner.split(['/', '?', '#']).next()?;
        if digits(w) && digits(h) && IMAGE_HOSTS.contains(&inner_host) {
            return Some(absolute);
        }
    }
    None
}

pub struct Article {
    pub html: String,
    pub images: Vec<String>,
}

/// Start and end of every `<name ...>` tag, honouring quoted attribute values.
fn tags<'a>(html: &'a str, name: &str) -> Vec<(usize, &'a str)> {
    let open = format!("<{name}");
    let mut found = Vec::new();
    for (start, _) in html.match_indices(&open) {
        let mut quoted = false;
        for (i, c) in html[start..].char_indices() {
            match c {
                '"' => quoted = !quoted,
                '>' if !quoted => {
                    found.push((start, &html[start..start + i + 1]));
                    break;
                }
                _ => {}
            }
        }
    }
    found
}

/// Keeps the document structure, official images and official links only.
pub fn sanitize(content: &str, games: &[Game]) -> Article {
    let allowed: HashSet<&str> = [
        "p",
        "div",
        "span",
        "h1",
        "h2",
        "h3",
        "h4",
        "h5",
        "h6",
        "strong",
        "b",
        "em",
        "i",
        "u",
        "s",
        "br",
        "hr",
        "ul",
        "ol",
        "li",
        "blockquote",
        "table",
        "thead",
        "tbody",
        "tr",
        "th",
        "td",
        "img",
        "a",
    ]
    .into();
    let attributes: HashMap<&str, HashSet<&str>> = [
        ("img", ["src", "alt", "title"].into()),
        ("a", ["href", "title"].into()),
        ("th", ["colspan", "rowspan"].into()),
        ("td", ["colspan", "rowspan"].into()),
    ]
    .into();
    let games = games.to_vec();
    let mut builder = ammonia::Builder::default();
    builder
        .tags(allowed)
        .tag_attributes(attributes)
        .generic_attributes(HashSet::new())
        .url_schemes(["https"].into())
        .link_rel(None)
        .attribute_filter(
            move |element, attribute, value| match (element, attribute) {
                ("img", "src") => image_url(value).map(Cow::Owned),
                ("a", "href") => news_link_allowed(value, &games).then(|| value.into()),
                _ => Some(value.into()),
            },
        );
    let mut html = builder.clean(content).to_string();
    // Images without an allowed source are dropped altogether.
    let dropped: Vec<(usize, usize)> = tags(&html, "img")
        .into_iter()
        .filter(|(_, tag)| !tag.contains(" src=\""))
        .map(|(start, tag)| (start, tag.len()))
        .collect();
    for (start, len) in dropped.into_iter().rev() {
        html.replace_range(start..start + len, "");
    }
    let mut images = Vec::new();
    for (_, tag) in tags(&html, "img") {
        if let Some((_, rest)) = tag.split_once(" src=\"")
            && let Some((src, _)) = rest.split_once('"')
        {
            let src = src.replace("&amp;", "&");
            if !images.contains(&src) {
                images.push(src);
            }
        }
    }
    Article { html, images }
}

/// Opens an already validated URL in the default browser.
pub fn open_external(url: &str) -> std::io::Result<()> {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    let mut command = Command::new("xdg-open");
    #[cfg(target_os = "macos")]
    let mut command = Command::new("open");
    #[cfg(target_os = "windows")]
    let mut command = {
        let mut c = Command::new("rundll32.exe");
        c.arg("url.dll,FileProtocolHandler");
        c
    };
    let mut child = command.arg(url).spawn()?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::catalog::{games, parse};

    #[test]
    fn only_catalog_pages_with_numeric_ids_open() {
        let two = parse(
            r#"{"games":[{"news":{"page":"https://page.onstove.com/a/en/view/"}},{"id":"x"},{"news":{"page":"https://page.onstove.com/b/en/view/"}}]}"#,
        );
        assert!(news_link_allowed(
            "https://page.onstove.com/chaoszeronightmare/en/view/12345",
            games()
        ));
        assert!(news_link_allowed(
            "https://page.onstove.com/b/en/view/9",
            &two
        ));
        for url in [
            "https://page.onstove.com/chaoszeronightmare/en/view/",
            "https://page.onstove.com/chaoszeronightmare/en/view/1a",
            "https://page.onstove.com/chaoszeronightmare/en/view/1?x=1",
            "https://page.onstove.com/chaoszeronightmare/en/view/123456789012345678901",
            "https://page.onstove.com/other/en/view/1",
            "http://page.onstove.com/chaoszeronightmare/en/view/1",
            "https://evil.example/https://page.onstove.com/chaoszeronightmare/en/view/1",
        ] {
            assert!(!news_link_allowed(url, games()), "{url}");
        }
        assert!(!news_link_allowed(
            "https://page.onstove.com/a/en/view/1",
            &parse("not json")
        ));
    }

    #[test]
    fn only_catalog_games_open_their_validated_terms_page() {
        assert_eq!(
            terms_link(crate::model::catalog::get("epic-seven").unwrap()),
            Some("https://policy.onstove.com?inflow_path=CP_PAGE&game_id=STOVE_EPIC7")
        );
        let game = |url: &str| Game {
            stove_id: "STOVE_X".into(),
            terms_url: Some(url.into()),
            ..Game::default()
        };
        assert!(terms_link(&game("https://policy.onstove.com?game_id=STOVE_X")).is_some());
        assert!(terms_link(&Game::default()).is_none());
        for url in [
            "http://policy.onstove.com?game_id=STOVE_X",
            "https://evil.example?game_id=STOVE_X",
            "https://policy.onstove.com.evil.example?game_id=STOVE_X",
            "https://policy.onstove.com@evil.example?game_id=STOVE_X",
            "https://policy.onstove.com?game_id=STOVE_Y",
            "https://policy.onstove.com?game_id=STOVE_X&game_id=STOVE_Y",
            "https://policy.onstove.com?game_id=STOVE_X#f",
        ] {
            assert!(terms_link(&game(url)).is_none(), "{url}");
        }
    }

    #[test]
    fn media_allowlist_rejects_credentials_and_misleading_domains() {
        assert!(image_url("//d2x8kymwjom7h7.cloudfront.net/a.png").is_some());
        assert!(image_url("https://static-pubcomm.onstove.com/a.png").is_some());
        assert!(
            image_url("//image.onstove.com/300x200//d2x8kymwjom7h7.cloudfront.net/a.png").is_some()
        );
        for url in [
            "javascript:alert(1)",
            "http://d2x8kymwjom7h7.cloudfront.net/a",
            "https://evil.example/a",
            "https://user@d2x8kymwjom7h7.cloudfront.net/a",
            "https://d2x8kymwjom7h7.cloudfront.net:444/a",
            "https://d2x8kymwjom7h7.cloudfront.net.evil.example/a",
            "//image.onstove.com/300x200//evil.example/a.png",
        ] {
            assert!(image_url(url).is_none(), "{url}");
        }
    }

    #[test]
    fn editorial_html_cannot_run_scripts_or_navigate_elsewhere() {
        let clean = sanitize(
            r#"<p style="x" onclick="x()">Hi <script>alert(1)</script><a href="https://evil.example">there</a>
            <a href="https://page.onstove.com/chaoszeronightmare/en/view/7">next</a></p>
            <iframe src="https://evil.example"></iframe><form><input></form>
            <img src="//d2x8kymwjom7h7.cloudfront.net/a.png?x=1&y=2" onerror="x()">
            <img src="https://evil.example/b.png" alt="a > b"><img src="data:image/png;base64,AA==">"#,
            games(),
        );
        for bad in [
            "script", "alert", "evil", "onclick", "onerror", "style", "iframe", "form", "data:",
            "a > b",
        ] {
            assert!(!clean.html.contains(bad), "{bad}: {}", clean.html);
        }
        assert!(clean.html.contains("en/view/7"));
        assert_eq!(
            clean.images,
            vec!["https://d2x8kymwjom7h7.cloudfront.net/a.png?x=1&y=2".to_string()]
        );
    }
}
