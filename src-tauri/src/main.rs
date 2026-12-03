#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader, Write},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::Mutex,
};
use tauri::{Manager, State};
struct Engine {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}
impl Drop for Engine {
    fn drop(&mut self) {
        let _ = writeln!(self.input, "{}", json!({"action":"shutdown"}));
        let _ = self.input.flush();
        // The engine may finish a bounded session-token rotation before shutting down.
        for _ in 0..250 {
            if self.child.try_wait().ok().flatten().is_some() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
/// Rejections reach the UI as `{"key","params"}` catalog messages, never prose.
fn fail(key: &str) -> Value {
    json!({"key":key,"params":{}})
}
#[tauri::command]
async fn engine_request(
    state: State<'_, Mutex<Engine>>,
    action: String,
    payload: Option<Value>,
) -> Result<Value, Value> {
    const ACTIONS: &[&str] = &[
        "state",
        "news",
        "login",
        "poll",
        "logout",
        "renew_session",
        "account_settings",
        "restore_session",
        "launch",
        "stop_game",
        "force_stop_game",
        "check_updates",
        "prepare",
        "cancel_download",
        "apply_update",
        "recover_update",
        "verify",
        "settings",
        "new_installation",
        "uninstall",
        "bootstrap",
        "prepare_dependencies",
    ];
    if !ACTIONS.contains(&action.as_str()) {
        return Err(fail("errors.engine.operationUnavailable"));
    }
    let mut engine = state
        .lock()
        .map_err(|_| fail("errors.engine.unavailable"))?;
    let request = json!({"action":action,"payload":payload});
    writeln!(engine.input, "{}", request).map_err(|_| fail("errors.engine.contactFailed"))?;
    engine
        .input
        .flush()
        .map_err(|_| fail("errors.engine.unavailable"))?;
    let mut response = String::new();
    engine
        .output
        .read_line(&mut response)
        .map_err(|_| fail("errors.engine.responseUnavailable"))?;
    if response.len() > 1048576 {
        return Err(fail("errors.engine.responseTooLarge"));
    }
    serde_json::from_str(&response).map_err(|_| fail("errors.engine.invalidResponse"))
}
/// News pages come from the compiled-in game catalog; nothing else may be opened.
fn news_link_allowed(url: &str, catalog: &str) -> bool {
    let Ok(catalog) = serde_json::from_str::<Value>(catalog) else {
        return false;
    };
    let Some(games) = catalog["games"].as_array() else {
        return false;
    };
    games
        .iter()
        .filter_map(|game| game["news"]["page"].as_str())
        .any(|page| {
            page.starts_with("https://page.onstove.com/")
                && page.ends_with('/')
                && url.strip_prefix(page).is_some_and(|id| {
                    !id.is_empty() && id.len() <= 20 && id.bytes().all(|b| b.is_ascii_digit())
                })
        })
}
#[tauri::command]
fn open_news_link(url: String) -> Result<(), Value> {
    if !news_link_allowed(&url, include_str!("../../games/catalog.json")) {
        return Err(fail("errors.news.linkNotAllowed"));
    }
    open_external(&url)
}
/// Same rules as the engine's `games::terms_url_valid`: the game's terms page on
/// policy.onstove.com, with the game's own id and nothing else.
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
/// The terms page of a catalog game, or None when the game is unknown, has none
/// or its entry does not validate.
fn terms_link(game_id: &str, catalog: &str) -> Option<String> {
    let catalog = serde_json::from_str::<Value>(catalog).ok()?;
    let game = catalog["games"]
        .as_array()?
        .iter()
        .find(|game| game["id"].as_str() == Some(game_id))?;
    let url = game["terms_url"].as_str()?;
    terms_url_valid(url, game["stove_id"].as_str()?).then(|| url.to_string())
}
#[tauri::command]
fn open_terms(game_id: String) -> Result<(), Value> {
    let url = terms_link(&game_id, include_str!("../../games/catalog.json"))
        .ok_or_else(|| fail("errors.games.termsUnavailable"))?;
    open_external(&url)
}
#[tauri::command]
fn open_creator_profile() -> Result<(), Value> {
    open_external("https://github.com/iRyzor")
}
fn open_external(url: &str) -> Result<(), Value> {
    #[cfg(target_os = "linux")]
    let result = Command::new("xdg-open").arg(&url).spawn();
    #[cfg(target_os = "macos")]
    let result = Command::new("open").arg(&url).spawn();
    #[cfg(target_os = "windows")]
    let result = Command::new("rundll32.exe")
        .arg("url.dll,FileProtocolHandler")
        .arg(&url)
        .spawn();
    result
        .map(|_| ())
        .map_err(|_| fail("errors.browser.openFailed"))
}
fn main() {
    // XWayland is the verified backend on this machine. Explicit user choices win.
    if cfg!(target_os = "linux")
        && std::env::var_os("GDK_BACKEND").is_none()
        && std::env::var_os("DISPLAY").is_some()
    {
        std::env::set_var("GDK_BACKEND", "x11");
    }
    if cfg!(target_os = "linux") && std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none() {
        std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
    }
    tauri::Builder::default()
        .setup(|app| {
            let resource = app.path().resource_dir()?;
            let dev = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
            let adjacent = std::env::current_exe()?
                .parent()
                .ok_or("Executable directory unavailable")?
                .to_path_buf();
            let engine_name = if cfg!(target_os = "windows") {
                "stove-engine.exe"
            } else {
                "stove-engine"
            };
            let engine_relative = std::path::PathBuf::from("engine").join(engine_name);
            let executable = if cfg!(debug_assertions) {
                dev.join(&engine_relative)
            } else if adjacent.join(&engine_relative).is_file() {
                adjacent.join(&engine_relative)
            } else {
                resource.join(&engine_relative)
            };
            let helper = if cfg!(debug_assertions) {
                dev.join("../engine/native/pipe-bridge.exe")
            } else {
                if adjacent.join("native/pipe-bridge.exe").is_file() {
                    adjacent.join("native/pipe-bridge.exe")
                } else {
                    resource.join("native/pipe-bridge.exe")
                }
            };
            let mut command = Command::new(executable);
            #[cfg(target_os = "windows")]
            {
                use std::os::windows::process::CommandExt;
                command.creation_flags(0x08000000);
            }
            let mut child = command
                .arg("--helper")
                .arg(helper)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()?;
            let input = child.stdin.take().ok_or("stdin unavailable")?;
            let output = BufReader::new(child.stdout.take().ok_or("stdout unavailable")?);
            app.manage(Mutex::new(Engine {
                child,
                input,
                output,
            }));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            engine_request,
            open_news_link,
            open_terms,
            open_creator_profile
        ])
        .run(tauri::generate_context!())
        .expect("failed to run Ember Launcher");
}

#[cfg(test)]
mod tests {
    use super::{news_link_allowed, terms_link};
    const CATALOG: &str = include_str!("../../games/catalog.json");
    const TWO: &str = r#"{"games":[{"news":{"page":"https://page.onstove.com/a/en/view/"}},{"id":"x"},{"news":{"page":"https://page.onstove.com/b/en/view/"}}]}"#;
    #[test]
    fn only_catalog_pages_with_numeric_ids_open() {
        assert!(news_link_allowed(
            "https://page.onstove.com/chaoszeronightmare/en/view/12345",
            CATALOG
        ));
        assert!(news_link_allowed(
            "https://page.onstove.com/b/en/view/9",
            TWO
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
            assert!(!news_link_allowed(url, CATALOG), "{url}");
        }
        assert!(!news_link_allowed(
            "https://page.onstove.com/a/en/view/1",
            "{}"
        ));
        assert!(!news_link_allowed(
            "https://page.onstove.com/a/en/view/1",
            "not json"
        ));
    }
    #[test]
    fn only_catalog_games_open_their_validated_terms_page() {
        assert_eq!(
            terms_link("epic-seven", CATALOG).as_deref(),
            Some("https://policy.onstove.com?inflow_path=CP_PAGE&game_id=STOVE_EPIC7")
        );
        assert!(terms_link("chaos-zero-nightmare", CATALOG).is_some());
        assert!(terms_link("unknown", CATALOG).is_none());
        assert!(terms_link("epic-seven", "not json").is_none());
        let game = |url: &str| {
            format!(
                r#"{{"games":[{{"id":"x","stove_id":"STOVE_X","terms_url":"{url}"}},{{"id":"none","stove_id":"STOVE_N"}}]}}"#
            )
        };
        assert!(terms_link("x", &game("https://policy.onstove.com?game_id=STOVE_X")).is_some());
        assert!(terms_link("none", &game("https://policy.onstove.com?game_id=STOVE_X")).is_none());
        for url in [
            "http://policy.onstove.com?game_id=STOVE_X",
            "https://evil.example?game_id=STOVE_X",
            "https://policy.onstove.com.evil.example?game_id=STOVE_X",
            "https://policy.onstove.com@evil.example?game_id=STOVE_X",
            "https://policy.onstove.com?game_id=STOVE_Y",
            "https://policy.onstove.com?game_id=STOVE_X&game_id=STOVE_Y",
            "https://policy.onstove.com?game_id=STOVE_X#f",
        ] {
            assert!(terms_link("x", &game(url)).is_none(), "{url}");
        }
    }
}
