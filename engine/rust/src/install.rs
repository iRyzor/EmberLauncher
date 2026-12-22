use crate::{fs, games, require, Error, Result};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
#[derive(Clone)]
pub struct Installation {
    pub root: PathBuf,
    pub prefix: PathBuf,
    pub game: &'static games::Game,
    /// The game's install data; creation fails for news-only games.
    pub install: &'static games::Install,
}
impl Installation {
    /// The primary catalog game's installation (test convenience).
    #[cfg(test)]
    pub fn discover(path: &Path) -> Result<Self> {
        Self::discover_for(games::primary(), path)
    }
    pub fn discover_for(game: &'static games::Game, path: &Path) -> Result<Self> {
        let install = game.install()?;
        let root = fs::physical(path)?;
        if cfg!(windows) {
            return Ok(Self {
                prefix: root.clone(),
                root,
                game,
                install,
            });
        }
        let prefix = root
            .ancestors()
            .find(|p| p.join("drive_c").is_dir())
            .ok_or_else(|| Error::new("errors.install.mustBeInWinePrefix"))?
            .to_owned();
        Ok(Self {
            root,
            prefix,
            game,
            install,
        })
    }
    pub fn game_dir(&self) -> PathBuf {
        self.root.join("Games").join(&self.install.folder)
    }
    /// `WebView2Loader.dll` next to the game's SDK.
    pub fn webview2_loader(&self) -> PathBuf {
        self.game_dir().join(self.install.webview2_loader())
    }
    pub fn executable(&self) -> Result<PathBuf> {
        let loader = Path::new(&self.install.loader);
        let bin = self
            .game_dir()
            .join(loader.parent().unwrap_or(Path::new("")));
        let name = loader.file_name().unwrap_or_default().to_string_lossy();
        let mut found = Vec::new();
        for entry in std::fs::read_dir(&bin)? {
            let p = entry?.path();
            if p.file_name()
                .unwrap()
                .to_string_lossy()
                .eq_ignore_ascii_case(&name)
            {
                found.push(p);
            }
        }
        require(found.len() == 1, "errors.protocol.loaderNotUnique")?;
        Ok(found.remove(0))
    }
    pub fn windows(&self, path: &Path) -> Result<String> {
        let path = fs::physical(path)?;
        if cfg!(windows) {
            return Ok(path.to_string_lossy().trim_start_matches(r"\\?\").into());
        }
        let relative = path
            .strip_prefix(self.prefix.join("drive_c"))
            .map_err(|_| Error::new("errors.install.pathOutsideDriveC"))?;
        Ok(format!(
            "C:\\{}",
            relative.to_string_lossy().replace('/', "\\")
        ))
    }
    #[cfg(test)]
    pub fn fresh(path: &Path) -> Result<Self> {
        Self::fresh_for(games::primary(), path)
    }
    pub fn fresh_for(game: &'static games::Game, path: &Path) -> Result<Self> {
        let result = Self::discover_for(game, path)?;
        if !cfg!(windows) {
            require(
                result.root.starts_with(result.prefix.join("drive_c")),
                "errors.install.selectFolderInDriveC",
            )?;
            require(
                result.prefix.join("system.reg").is_file(),
                "errors.install.selectInitializedPrefix",
            )?;
        }
        require(
            std::fs::symlink_metadata(result.game_dir()).is_err(),
            "errors.install.gameFolderExists",
        )?;
        Ok(result)
    }
}
pub fn config() -> PathBuf {
    location("config")
}
pub fn cache() -> PathBuf {
    location("cache")
}
pub fn data() -> PathBuf {
    location("data")
}
#[cfg(test)]
pub static TEST_LOCATION: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);
fn location(kind: &str) -> PathBuf {
    if let Some(path) = std::env::var_os(format!("EMBER_{}_DIR", kind.to_uppercase())) {
        return PathBuf::from(path);
    }
    #[cfg(test)]
    if let Some(root) = TEST_LOCATION.lock().unwrap().as_ref() {
        return root.join(kind);
    }
    let home = directories::BaseDirs::new()
        .map(|d| d.home_dir().to_owned())
        .unwrap_or_else(|| PathBuf::from("."));
    if cfg!(target_os = "linux") {
        let (env, fallback) = match kind {
            "config" => ("XDG_CONFIG_HOME", home.join(".config")),
            "cache" => ("XDG_CACHE_HOME", home.join(".cache")),
            _ => ("XDG_DATA_HOME", home.join(".local/share")),
        };
        return std::env::var_os(env)
            .map(PathBuf::from)
            .unwrap_or(fallback)
            .join("ember-launcher");
    }
    if cfg!(windows) {
        return std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or(home.join("AppData/Local"))
            .join("EmberLauncher")
            .join(if kind == "cache" { "Cache" } else { "" });
    }
    home.join(if kind == "cache" {
        "Library/Caches"
    } else {
        "Library/Application Support"
    })
    .join("EmberLauncher")
}
pub fn default_root() -> PathBuf {
    data().join(if cfg!(windows) {
        "library/Smilegate"
    } else {
        "prefix/drive_c/Smilegate"
    })
}
pub fn settings() -> Value {
    fs::json(&config().join("settings.json")).unwrap_or(json!({}))
}
/// Parses `KEY=VALUE` lines (blank lines and `#` comments ignored).
pub fn parse_env(text: &str) -> Result<Vec<(String, String)>> {
    let mut vars = Vec::new();
    for line in text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
    {
        let (key, value) = line
            .split_once('=')
            .ok_or_else(|| Error::new("errors.install.invalidEnvVarFormat"))?;
        let key = key.trim();
        require(
            !key.is_empty()
                && !key.starts_with(|c: char| c.is_ascii_digit())
                && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'),
            "errors.install.invalidEnvVarName",
        )?;
        require(key != "WINEPREFIX", "errors.install.wineprefixManaged")?;
        vars.push((key.into(), value.trim().into()));
    }
    Ok(vars)
}
pub fn extra_env() -> Vec<(String, String)> {
    settings()["env"]
        .as_str()
        .and_then(|text| parse_env(text).ok())
        .unwrap_or_default()
}
/// A per-game override from `settings.json` (`games.<id>.<key>`); `None` means "use the default".
pub fn game_override(settings: &Value, id: &str, key: &str) -> Option<String> {
    settings["games"][id][key].as_str().map(String::from)
}
/// Whether updates for a game are downloaded automatically.
pub fn auto_update(settings: &Value, id: &str) -> bool {
    settings["games"][id]["auto_update"] == true
}
/// The environment a game runs with: its own override, else the global default.
pub fn env_for(id: &str) -> Vec<(String, String)> {
    let settings = settings();
    match game_override(&settings, id, "env") {
        Some(text) => parse_env(&text).unwrap_or_default(),
        None => extra_env(),
    }
}
/// Applies per-game overrides. `overrides` holds `runner` and/or `env`; a string sets the
/// override and `null` (or an empty runner) removes it so the global default applies again.
pub fn save_game_overrides(id: &str, overrides: &Value) -> Result<()> {
    let mut value = settings();
    match overrides.get("auto_update") {
        None => {}
        Some(Value::Bool(true)) => value["games"][id]["auto_update"] = json!(true),
        Some(Value::Bool(false) | Value::Null) => {
            if let Some(game) = value["games"][id].as_object_mut() {
                game.remove("auto_update");
            }
        }
        Some(_) => return Err(Error::new("errors.request.invalid")),
    }
    for key in ["runner", "env"] {
        let Some(item) = overrides.get(key) else {
            continue;
        };
        match item.as_str() {
            Some(text) if key == "env" => {
                parse_env(text)?;
                value["games"][id][key] = json!(text);
            }
            Some(text) if !text.is_empty() => {
                require(
                    cfg!(windows) || crate::runtime::resolve(text).is_some(),
                    "errors.runtime.wineNotFound",
                )?;
                value["games"][id][key] = json!(text);
            }
            _ if item.is_null() || item.as_str() == Some("") => {
                if let Some(game) = value["games"][id].as_object_mut() {
                    game.remove(key);
                }
            }
            _ => return Err(Error::new("errors.request.invalid")),
        }
    }
    if let Some(games) = value["games"].as_object_mut() {
        games.retain(|_, v| v.as_object().is_some_and(|o| !o.is_empty()));
        if games.is_empty() {
            value.as_object_mut().unwrap().remove("games");
        }
    }
    fs::atomic_json(&config().join("settings.json"), &value)
}
pub fn save_env(text: &str) -> Result<()> {
    parse_env(text)?;
    let mut value = settings();
    value["env"] = json!(text);
    fs::atomic_json(&config().join("settings.json"), &value)
}
pub fn save_settings(installation: &Installation, runner: &str) -> Result<()> {
    let mut value = settings();
    value["root"] = json!(installation.root);
    value["runner"] = json!(runner);
    fs::atomic_json(&config().join("settings.json"), &value)
}
pub fn create_prefix(
    path: &Path,
    runner: &crate::runtime::Runner,
    game: &'static games::Game,
) -> Result<Installation> {
    let prefix = fs::physical(path)?;
    require(
        prefix.parent().is_some()
            && Some(prefix.as_path())
                != directories::BaseDirs::new().as_ref().map(|d| d.home_dir()),
        "errors.install.selectNewPrefixFolder",
    )?;
    let marker = prefix.join(".ember-prefix.json");
    if prefix.exists() {
        require(
            fs::json(&marker)?["owner"] == "ember-launcher",
            "errors.install.targetNotEmberPrefix",
        )?;
    } else {
        fs::directory(&prefix, true)?;
        fs::atomic_json(&marker, &json!({"owner":"ember-launcher","schema":1}))?;
    }
    let dir = fs::directory(&prefix, false)?;
    let _lock = fs::Lock::at(&dir, ".ember-bootstrap.lock")?;
    if cfg!(windows) {
        return Installation::fresh_for(game, &prefix.join("Smilegate"));
    }
    if !prefix.join("system.reg").is_file() || !prefix.join("drive_c/windows").is_dir() {
        let mut command = crate::runtime::command(runner, &prefix, "wineboot.exe");
        command
            .arg("--init")
            .env("WINEARCH", "win64")
            .env("WINEDLLOVERRIDES", "mscoree,mshtml=");
        require(
            crate::runtime::run(&mut command, 120)?.success(),
            "errors.install.winePrefixFailedRetry",
        )?;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while !prefix.join("system.reg").is_file() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
    }
    require(
        prefix.join("system.reg").is_file() && prefix.join("drive_c/windows").is_dir(),
        "errors.install.winePrefixIncomplete",
    )?;
    Installation::fresh_for(game, &prefix.join("drive_c/Smilegate"))
}
