//! Desktop RPC controller. Private sessions never enter snapshots. Optional refresh credentials use the OS vault.
//!
//! State is split in two. The STOVE account and the Wine prefix/root are platform wide and
//! live on `Engine`; everything that belongs to one game (installation, versions, prepared
//! update, running process) lives in that game's `GameState`. One heavy job at a time runs
//! globally because jobs share the disk, the network and the Wine prefix; the job carries the
//! id of the game it works on.
use crate::{
    activity::Activity,
    auth::{self, Client, Session},
    download, fs,
    games::Game,
    install::{self, Installation},
    launch::Launcher,
    msg, msg_with, preferences,
    processes::{self, Tracker},
    require,
    runtime::{self, Runner},
    text, updates, Error, Result,
};
use serde_json::{json, Map, Value};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};
#[path = "automation.rs"]
mod automation;
#[path = "open_folder.rs"]
mod open_folder;
#[path = "update_job.rs"]
mod update_job;
pub type Shared = Arc<Mutex<Engine>>;
/// Job kinds that use, and may rotate, the shared account session.
fn uses_session(kind: &str) -> bool {
    matches!(
        kind,
        "restore_account" | "renew_session" | "check_updates" | "prepare" | "update"
    )
}
/// Actions that act on one game and therefore require `payload.game_id`.
const GAME_ACTIONS: &[&str] = &[
    "launch",
    "stop_game",
    "force_stop_game",
    "check_updates",
    "prepare",
    "cancel_download",
    "apply_update",
    "recover_update",
    "verify",
    "uninstall",
    "prepare_dependencies",
    "settings",
    "update",
    "open_folder",
];
/// Everything that belongs to a single installable game.
pub struct GameState {
    pub game: &'static Game,
    pub installation: Option<Installation>,
    pub local: Value,
    pub updates: Value,
    pub prepared: Option<PathBuf>,
    pub launcher: Option<Launcher>,
    pub tracker: Option<Tracker>,
    /// The running or last close request. It does not use the global job slot so a game
    /// can always be closed, even while another game is downloading.
    pub stop: Value,
    /// When the running game process was first seen, for play time.
    pub playing: Option<Instant>,
}
impl GameState {
    fn new(game: &'static Game, root: &Path) -> Self {
        let installation = Installation::discover_for(game, root).ok();
        let local = updates::installed(game, installation.as_ref())
            .unwrap_or_else(|_| json!({"distribution_version":null}));
        Self {
            game,
            installation,
            local,
            updates: Value::Null,
            prepared: None,
            launcher: None,
            tracker: None,
            stop: Value::Null,
            playing: None,
        }
    }
    fn stopping(&self) -> bool {
        self.stop["running"] == true
    }
    /// A known version with its executable in place.
    fn installed(&self) -> bool {
        self.local["distribution_version"].as_u64().is_some()
            && self
                .installation
                .as_ref()
                .is_some_and(|i| i.executable().is_ok_and(|p| p.is_file()))
    }
    /// Whether the game is starting, running or being closed.
    fn active(&mut self) -> Result<bool> {
        let running = if let Some(t) = self.tracker.as_mut() {
            t.refresh()? || t.seen && !t.finished
        } else {
            false
        };
        Ok(running
            || self.stopping()
            || self.launcher.as_ref().is_some_and(|l| {
                !matches!(
                    l.snapshot()["phase"].as_str(),
                    Some("idle" | "launch_closed" | "launch_error")
                )
            }))
    }
}
pub struct Engine {
    pub root: PathBuf,
    pub runner: String,
    pub helper: PathBuf,
    pub client: Option<Client>,
    pub session: Option<Session>,
    pub phase: String,
    pub detail: Value,
    pub image: Option<String>,
    pub reauth: bool,
    pub remember_session: bool,
    pub account_warning: Option<Value>,
    restore_attempted: bool,
    saved_refresh_hash: Option<String>,
    /// Every catalog game, including news-only ones that have no installation.
    catalog: Vec<&'static Game>,
    /// Installable games by catalog id.
    pub games: BTreeMap<&'static str, GameState>,
    /// The single heavy job slot; `game_id` says which game it works on.
    pub job: Value,
    pub staging: PathBuf,
    cancel: Arc<AtomicBool>,
    last_poll: Option<Instant>,
    pub closed: bool,
    pub activity: Activity,
    automation: automation::Automation,
    /// Tests stop a launch after its account checks instead of starting anything.
    #[cfg(test)]
    pub test_launch: bool,
}
fn pending_path() -> PathBuf {
    install::config().join("pending-update.json")
}
/// Prepared-update pointers by game id. The previous single `{root, directory}` pointer
/// belonged to the first catalog game and is migrated on read.
pub fn pending_pointers() -> BTreeMap<String, Value> {
    let Ok(value) = fs::json(&pending_path()) else {
        return BTreeMap::new();
    };
    if let Some(games) = value["games"].as_object() {
        return games.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    }
    if value["root"].is_string() && value["directory"].is_string() {
        return BTreeMap::from([(crate::games::primary().id.clone(), value)]);
    }
    BTreeMap::new()
}
fn session_hash(session: &Option<Session>) -> Option<String> {
    session
        .as_ref()
        .map(|s| fs::sha(s.0["refresh_token"].as_str().unwrap_or("").as_bytes()))
}
impl Engine {
    pub fn new(root: Option<PathBuf>, helper: PathBuf) -> Self {
        Self::with_games(root, helper, crate::games::all().iter().collect())
    }
    pub fn with_games(root: Option<PathBuf>, helper: PathBuf, catalog: Vec<&'static Game>) -> Self {
        let settings = install::settings();
        let root = root
            .or_else(|| std::env::var_os("EMBER_GAME_ROOT").map(PathBuf::from))
            .or_else(|| settings["root"].as_str().map(PathBuf::from))
            .unwrap_or_else(install::default_root);
        let runner = std::env::var("EMBER_WINE_RUNNER").unwrap_or_else(|_| {
            settings["runner"]
                .as_str()
                .map(String::from)
                .unwrap_or_else(runtime::default_runner)
        });
        let games = catalog
            .iter()
            .filter(|g| g.install.is_some())
            .map(|g| (g.id.as_str(), GameState::new(g, &root)))
            .collect();
        let mut engine = Self {
            root,
            runner,
            helper,
            client: None,
            session: None,
            phase: "signed_out".into(),
            detail: msg("auth.connectToPlay"),
            image: None,
            reauth: false,
            remember_session: settings["remember_session"] == true,
            account_warning: None,
            restore_attempted: false,
            saved_refresh_hash: None,
            catalog,
            games,
            job: Value::Null,
            staging: install::cache().join("updates"),
            cancel: Arc::new(AtomicBool::new(false)),
            last_poll: None,
            closed: false,
            activity: Activity::load(install::data().join("activity.json")),
            automation: Default::default(),
            #[cfg(test)]
            test_launch: false,
        };
        let pointers = pending_pointers();
        for (id, game) in engine.games.iter_mut() {
            let (Some(i), Some(pointer)) = (&game.installation, pointers.get(*id)) else {
                continue;
            };
            if pointer["root"].as_str() != Some(i.root.to_string_lossy().as_ref()) {
                continue;
            }
            if let Some(path) = pointer["directory"].as_str() {
                let path = PathBuf::from(path);
                if path.starts_with(&engine.staging) && fs::physical(&path).is_ok() {
                    if let Ok(review) = updates::summary(i.game, &path) {
                        if review["installed_version"].as_u64()
                            == Some(game.local["distribution_version"].as_u64().unwrap_or(0))
                        {
                            game.prepared = Some(path);
                        }
                    }
                }
            }
        }
        engine
    }
    /// Validates `payload.game_id` against the installable games.
    fn game_key(&self, payload: &Value) -> Result<&'static str> {
        let id = payload["game_id"].as_str().unwrap_or("");
        if let Some((key, _)) = self.games.get_key_value(id) {
            return Ok(key);
        }
        match self.catalog.iter().find(|g| g.id == id) {
            Some(game) if game.install.is_none() => Err(Error::new("errors.install.notSupported")),
            _ => Err(Error::new("errors.games.unknown")),
        }
    }
    fn game_mut(&mut self, id: &str) -> Result<&mut GameState> {
        self.games
            .get_mut(id)
            .ok_or_else(|| Error::new("errors.games.unknown"))
    }
    /// Any game's installation: they all share the same root, prefix and protocol profile.
    fn any_installation(&self) -> Option<&Installation> {
        self.games.values().find_map(|g| g.installation.as_ref())
    }
    /// The runner and environment a game runs with: its own override, else the defaults.
    pub fn runner_for(&self, id: &str) -> Runner {
        let settings = install::settings();
        Runner::new(
            install::game_override(&settings, id, "runner").unwrap_or_else(|| self.runner.clone()),
            install::env_for(id),
        )
    }
    /// The first installable game in catalog order (the map itself is ordered by id).
    fn first_installable(&self) -> Option<&'static Game> {
        self.catalog
            .iter()
            .copied()
            .find(|g| self.games.contains_key(g.id.as_str()))
    }
    /// A protocol client built from the shared installation profile.
    pub fn protocol_client(&self) -> Result<Client> {
        let i = self.any_installation().ok_or_else(|| {
            Error::with(
                "errors.install.selectInSettings",
                json!({"game": self.first_installable().map(|g| g.title.as_str()).unwrap_or("")}),
            )
        })?;
        Client::new(i)
    }
    fn ready_client(&mut self) -> Result<()> {
        if self.client.is_none() {
            self.client = Some(self.protocol_client()?);
        }
        Ok(())
    }
    fn end_playtime(&mut self, id: &str) {
        if let Some(since) = self.games.get_mut(id).and_then(|g| g.playing.take()) {
            self.activity.finish(id, since.elapsed().as_secs());
        }
    }
    fn busy(&self) -> bool {
        self.job["running"] == true
    }
    /// Whether the running job uses (and may rotate) the shared account session.
    fn job_uses_session(&self) -> bool {
        self.busy() && self.job["kind"].as_str().is_some_and(uses_session)
    }
    /// A launch is blocked by a job on the same game, by one without a game (account and
    /// prefix jobs) and by any job using the session (a launch refreshes it too).
    fn launch_blocked(&self, id: &str) -> bool {
        self.busy()
            && (self.job_uses_session() || self.job["game_id"].as_str().is_none_or(|job| job == id))
    }
    /// Whether any game is starting, running or being closed.
    fn any_active(&mut self) -> Result<bool> {
        for game in self.games.values_mut() {
            if game.active()? {
                return Ok(true);
            }
        }
        Ok(false)
    }
    fn persist_session(&mut self) {
        if self.remember_session {
            if let Some(session) = &self.session {
                let hash = fs::sha(session.0["refresh_token"].as_str().unwrap_or("").as_bytes());
                if self.saved_refresh_hash.as_ref() == Some(&hash) {
                    return;
                }
                if crate::remember::save(session).is_err() {
                    // Never retry a potentially superseded refresh credential on the next start.
                    let _ = crate::remember::delete();
                    self.account_warning = Some(msg("warnings.session.vaultSaveFailed"));
                    let _ = self.set_remember(false);
                } else {
                    self.account_warning = None;
                    self.saved_refresh_hash = Some(hash);
                }
            }
        }
    }
    fn set_remember(&mut self, enabled: bool) -> Result<()> {
        let mut settings = install::settings();
        settings["remember_session"] = json!(enabled);
        fs::atomic_json(&install::config().join("settings.json"), &settings)?;
        self.remember_session = enabled;
        if !enabled {
            self.saved_refresh_hash = None;
        }
        Ok(())
    }
    fn expire(&mut self) {
        if self.remember_session {
            let _ = self.set_remember(false);
            if crate::remember::delete().is_err() {
                self.account_warning = Some(msg("warnings.session.vaultDeleteFailed"));
            }
        }
        self.session = None;
        self.reauth = true;
        self.phase = "session_expired".into();
        self.detail = msg("auth.reconnectToContinue");
    }
    /// Writes (or removes) this game's entry of the pending-update pointer.
    fn save_prepared(&self, id: &str) -> Result<()> {
        let game = self
            .games
            .get(id)
            .ok_or_else(|| Error::new("errors.games.unknown"))?;
        let mut pointers = pending_pointers();
        if let Some(p) = &game.prepared {
            let root = &game
                .installation
                .as_ref()
                .ok_or_else(|| Error::new("errors.install.notSelected"))?
                .root;
            pointers.insert(id.to_string(), json!({"root":root,"directory":p}));
        } else {
            pointers.remove(id);
        }
        let pointer = pending_path();
        if pointers.is_empty() {
            match std::fs::remove_file(pointer) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(e) => Err(e.into()),
            }
        } else {
            fs::atomic_json(&pointer, &json!({ "games": pointers }))
        }
    }
    pub fn snapshot(&mut self) -> Value {
        let mut closed = false;
        let mut launch: Option<(String, Value)> = None;
        let mut games = Map::new();
        let settings = install::settings();
        let signing_in =
            self.image.is_some() || matches!(self.phase.as_str(), "qr_pending" | "qr_expired");
        for (id, g) in self.games.iter_mut() {
            let mut running = false;
            let mut finished = false;
            if let Some(t) = g.tracker.as_mut() {
                running = t.refresh().unwrap_or(!t.owned.is_empty());
                finished = t.finished;
                if t.seen && !finished {
                    running = true;
                }
            }
            observe_playtime(&mut self.activity, id, g);
            // Before a finished launcher is dropped, so a confirmation is not lost.
            if g.launcher.as_ref().is_some_and(Launcher::sdk_confirmed)
                && g.local["sdk"].is_object()
            {
                g.local["sdk"]["tested"] = json!(true);
            }
            if finished && g.launcher.is_some() {
                g.launcher.take();
                g.tracker = None;
                closed = true;
            }
            if g.stopping() {
                running = true;
            }
            let snapshot = g.launcher.as_ref().map(Launcher::snapshot);
            let starting = snapshot.as_ref().is_some_and(|v| {
                matches!(
                    v["phase"].as_str(),
                    Some("launch_preparing" | "launch_waiting_sdk")
                )
            }) && !running;
            if let Some(l) = snapshot.as_ref().filter(|l| l["phase"] != "idle") {
                // A finished or failed launch must not hide the sign-in code.
                let over = matches!(l["phase"].as_str(), Some("launch_closed" | "launch_error"));
                if launch.is_none() && !(signing_in && over) {
                    launch = Some((text(l, "phase"), l["detail"].clone()));
                }
            }
            let review = g.prepared.as_ref().and_then(|p| {
                g.installation
                    .as_ref()
                    .and_then(|i| updates::summary(i.game, p).ok())
            });
            if review.is_none() && g.prepared.is_some() {
                g.prepared = None;
            }
            let i = g.installation.as_ref();
            let game_installed = i.is_some_and(|i| i.executable().is_ok_and(|p| p.is_file()));
            let runner_override = install::game_override(&settings, id, "runner");
            let env_override = install::game_override(&settings, id, "env");
            let resumable = download::pending(i, &self.staging);
            let version = g.local["distribution_version"].as_u64();
            let resumable_repair = resumable
                .as_ref()
                .is_some_and(|r| version.is_some() && r["published_version"].as_u64() == version);
            let repairable = version.is_some() && i.is_some_and(|i| i.game_dir().is_dir());
            games.insert(
                id.to_string(),
                json!({
                    "version":g.local["distribution_version"],
                    "sdk":g.local["sdk"],
                    "updates":g.updates,
                    "prepared":g.prepared.is_some(),
                    "resumable_download":resumable,
                    "resumable_repair":resumable_repair,
                    "repairable":repairable,
                    "prepared_summary":review,
                    "recovery_needed":updates::recovery(i),
                    "game_directory":i.map(Installation::game_dir),
                    "game_installed":game_installed,
                    "fresh_destination":i.is_some_and(|i|!i.game_dir().exists()),
                    "game_running":running,
                    "game_starting":starting,
                    "launch_phase":snapshot.as_ref().map(|l|l["phase"].clone()),
                    "stop":g.stop,
                    "runner":runner_override.clone().unwrap_or_else(||self.runner.clone()),
                    "env":env_override.clone().unwrap_or_else(||settings["env"].as_str().unwrap_or("").to_string()),
                    "runner_override":runner_override,
                    "env_override":env_override,
                    "auto_update":install::auto_update(&settings, id),
                    "playtime":self.activity.playtime(id, g.playing.map(|t| t.elapsed().as_secs())),
                }),
            );
        }
        if closed && !signing_in {
            self.phase = if self.session.is_some() {
                "ready"
            } else {
                "signed_out"
            }
            .into();
            self.detail = msg("state.gameClosed");
        }
        let (phase, detail) = launch.unwrap_or_else(|| (self.phase.clone(), self.detail.clone()));
        let default = install::default_root();
        let suggested = if cfg!(windows) {
            default.parent()
        } else {
            default.parent().and_then(Path::parent)
        };
        let region = crate::region::Region::load();
        let prefix = self.any_installation().map(|i| i.prefix.clone());
        json!({"preferences":preferences::read(&settings),"activity":self.activity.recent(),"remember_session":self.remember_session,"account_warning":self.account_warning,"country":region.country,"system_language":region.language,"phase":phase,"detail":detail,"image":self.image,"connected":self.session.is_some(),"reauth_required":self.reauth,"job":self.job,"root":self.root,"suggested_prefix":suggested,"platform":if cfg!(windows){"win32"}else if cfg!(target_os="macos"){"darwin"}else{"linux"},"native_game":cfg!(windows),"runtime_prefix":prefix,"runner":self.runner,"runners":if cfg!(windows){vec![]}else{runtime::runners_cached().into_iter().map(|(n,p,k)|json!({"name":n,"path":p,"kind":k})).collect()},"env":settings["env"].as_str().unwrap_or(""),"games":games})
    }
    /// Points every game at a new root. The STOVE account is platform wide, so the session
    /// is kept; only the protocol client (which belongs to the root's profile) is rebuilt.
    fn select_root(&mut self, root: &Path, runner: String) -> Result<()> {
        let mut staged = Vec::new();
        for (id, g) in &self.games {
            let i = Installation::discover_for(g.game, root).ok();
            let local = updates::installed(g.game, i.as_ref())
                .unwrap_or(json!({"distribution_version":null}));
            staged.push((*id, i, local));
        }
        let any = staged
            .iter()
            .find_map(|(_, i, _)| i.as_ref())
            .ok_or_else(|| Error::new("errors.install.mustBeInWinePrefix"))?;
        install::save_settings(any, &runner)?;
        self.root = any.root.clone();
        self.runner = runner;
        let installed = staged
            .iter()
            .any(|(_, _, local)| !local["distribution_version"].is_null());
        for (id, i, local) in staged {
            let g = self.game_mut(id)?;
            g.installation = i;
            g.local = local;
            g.prepared = None;
            g.updates = Value::Null;
            let _ = self.save_prepared(id);
        }
        self.client = None;
        self.image = None;
        self.job = Value::Null;
        self.phase = if self.session.is_some() {
            "ready"
        } else {
            "signed_out"
        }
        .into();
        self.detail = msg(if installed {
            "state.installationSelected"
        } else {
            "state.destinationSelected"
        });
        Ok(())
    }
    /// A fresh destination for `game`, or for any game when none is named.
    fn fresh_installation(&self, root: &Path, game: Option<&'static Game>) -> Result<Installation> {
        let candidates: Vec<&'static Game> = match game {
            Some(g) => vec![g],
            None => self.games.values().map(|g| g.game).collect(),
        };
        let mut first = None;
        for game in candidates {
            match Installation::fresh_for(game, root) {
                Ok(i) => return Ok(i),
                Err(e) => {
                    first.get_or_insert(e);
                }
            }
        }
        Err(first.unwrap_or_else(|| Error::new("errors.install.notSupported")))
    }
    /// An existing installation at `root`: the selected game's, else any other game's.
    fn existing_installation(&self, root: &Path, first: &str) -> Result<Installation> {
        let mut error = None;
        let order = self
            .games
            .iter()
            .filter(|(id, _)| **id == first)
            .chain(self.games.iter().filter(|(id, _)| **id != first));
        for (_, g) in order {
            match Installation::discover_for(g.game, root).and_then(|i| i.executable().map(|_| i)) {
                Ok(i) => return Ok(i),
                Err(e) => {
                    error.get_or_insert(e);
                }
            }
        }
        Err(error.unwrap_or_else(|| Error::new("errors.install.notSupported")))
    }
    pub fn dispatch(shared: &Shared, action: &str, payload: &Value) -> Value {
        if action == "restore_account" {
            return json!({"error":msg("errors.engine.operationUnavailable")});
        }
        if action == "news" {
            return crate::news::request(payload);
        }
        if action == "news_images" {
            return crate::news_images::request(payload);
        }
        if action == "news_read" {
            return crate::news_read::request(payload);
        }
        let refused = Self::preempt_automatic(shared, action, payload);
        let mut e = match shared.lock() {
            Ok(e) => e,
            Err(_) => return json!({"error":msg("errors.engine.unavailable")}),
        };
        if action == "shutdown" {
            e.close();
            return json!({"closed":true});
        }
        if action == "state" {
            return e.snapshot();
        }
        let result = match refused {
            Some(error) => Err(error),
            None => e.action(shared, action, payload),
        };
        match result {
            Ok(()) => e.snapshot(),
            Err(error) => {
                if error.expired {
                    e.expire();
                }
                let mut state = e.snapshot();
                state["error"] = error.message();
                state
            }
        }
    }
    fn action(&mut self, shared: &Shared, action: &str, payload: &Value) -> Result<()> {
        if GAME_ACTIONS.contains(&action) {
            let id = self.game_key(payload)?;
            return self.game_action(shared, action, id, payload);
        }
        match action {
            // Allowed while busy: nothing running depends on them.
            "preferences" => preferences::save(payload)?,
            "account_settings" => {
                require(
                    !self.busy() && !self.any_active()?,
                    "errors.engine.waitForOperation",
                )?;
                if let Some(enabled) = payload["remember_session"].as_bool() {
                    if !enabled {
                        crate::remember::delete()?;
                    }
                    self.set_remember(enabled)?;
                    self.account_warning = None;
                    self.persist_session();
                }
            }
            "restore_session" => {
                if (self.restore_attempted && payload["retry"] != true)
                    || !self.remember_session
                    || self.session.is_some()
                {
                    return Ok(());
                }
                require(
                    !self.busy() && !self.any_active()? && self.image.is_none(),
                    "errors.engine.waitForOperation",
                )?;
                self.ready_client()?;
                self.restore_attempted = true;
                // Reuse the background job path, keeping the UI responsive.
                return self.action(shared, "restore_account", payload);
            }
            "login" => {
                require(!self.any_active()?, "errors.session.closeGameBeforeSwitch")?;
                require(!self.busy(), "errors.engine.waitForOperation")?;
                self.ready_client()?;
                self.session = None;
                self.image = Some(self.client.as_mut().unwrap().begin()?);
                self.phase = "qr_pending".into();
                self.detail = msg("auth.qr.scanAndConfirm");
                self.last_poll = None;
            }
            "poll" => {
                if self.image.is_some()
                    && self
                        .last_poll
                        .is_none_or(|t| t.elapsed() >= Duration::from_secs(3))
                {
                    self.last_poll = Some(Instant::now());
                    let (status, session) = self
                        .client
                        .as_mut()
                        .ok_or_else(|| Error::new("errors.auth.generateNewQr"))?
                        .poll()?;
                    if status == 2 {
                        self.session = session;
                        self.automation.connected(&self.games);
                        self.image = None;
                        self.reauth = false;
                        self.persist_session();
                        self.phase = "ready".into();
                        self.detail = msg("state.accountConnected");
                    } else if matches!(status, 3 | 4) {
                        self.image = None;
                        self.phase = "qr_expired".into();
                        self.detail = msg("state.qrExpired");
                    }
                }
                // Background work never turns a poll into an error.
                let _ = self.automate(shared);
            }
            "logout" => {
                require(
                    !self.any_active()?,
                    "errors.session.closeGameBeforeDisconnect",
                )?;
                require(!self.busy(), "errors.engine.waitForOperation")?;
                let had_remembered = self.remember_session;
                self.set_remember(false)?;
                if had_remembered && crate::remember::delete().is_err() {
                    self.account_warning = Some(msg("warnings.session.vaultDeleteFailed"));
                }
                self.session = None;
                self.client = None;
                self.image = None;
                self.reauth = false;
                self.phase = "signed_out".into();
                self.detail = msg("state.sessionDisconnected");
            }
            "new_installation" => {
                let game = self.optional_game(payload)?;
                // The experimental warning comes before any environment check.
                if let Some(game) = game {
                    game.require_accepted(payload)?;
                }
                let root = text(payload, "root");
                let runner = text(payload, "runner");
                self.check_root_change(&root, &runner, payload)?;
                let i = self.fresh_installation(Path::new(&root), game)?;
                i.game.require_accepted(payload)?;
                match self.any_installation() {
                    Some(old) => auth::transfer(old, &i)?,
                    None => {
                        auth::profile(&i)?;
                    }
                }
                self.select_root(&i.root, runner)?;
                if let Some(env) = payload["env"].as_str() {
                    install::save_env(env)?;
                }
            }
            "restore_account" | "renew_session" | "bootstrap" => {
                let game = self.optional_game(payload)?;
                self.start_job(shared, action, game, payload)?;
            }
            _ => return Err(Error::new("errors.engine.operationUnavailable")),
        }
        Ok(())
    }
    /// `payload.game_id` when present (it must be valid), for root-level actions.
    fn optional_game(&self, payload: &Value) -> Result<Option<&'static Game>> {
        if payload.get("game_id").is_none_or(Value::is_null) {
            return Ok(None);
        }
        let id = self.game_key(payload)?;
        Ok(self.games.get(id).map(|g| g.game))
    }
    /// Shared checks before pointing the engine at another root.
    fn check_root_change(&mut self, root: &str, runner: &str, payload: &Value) -> Result<()> {
        require(!self.busy(), "errors.install.closeGameBeforeChangeInstall")?;
        self.check_root_request(root, runner, payload)
    }
    /// The part of `check_root_change` that does not depend on the job slot.
    fn check_root_request(&mut self, root: &str, runner: &str, payload: &Value) -> Result<()> {
        require(
            !root.is_empty() && !runner.is_empty(),
            "errors.install.specifyFolderAndWine",
        )?;
        require(
            !self.any_active()?,
            "errors.install.closeGameBeforeChangeInstall",
        )?;
        require(
            cfg!(windows) || runtime::resolve(runner).is_some(),
            "errors.runtime.wineNotFound",
        )?;
        if let Some(env) = payload["env"].as_str() {
            install::parse_env(env)?;
        }
        Ok(())
    }
    fn game_action(
        &mut self,
        shared: &Shared,
        action: &str,
        id: &'static str,
        payload: &Value,
    ) -> Result<()> {
        match action {
            "launch" => self.launch_game(id, payload)?,
            "stop_game" | "force_stop_game" => {
                self.start_stop(shared, id, action == "force_stop_game")?
            }
            "cancel_download" => {
                require(
                    self.busy()
                        && (self.job["kind"] == "prepare"
                            || self.job["kind"] == "update"
                                && matches!(self.job["step"].as_str(), Some("check" | "download")))
                        && self.job["game_id"].as_str() == Some(id),
                    "errors.updates.noDownloadInProgress",
                )?;
                self.cancel.store(true, Ordering::Relaxed);
                self.job["cancelling"] = json!(true);
            }
            "settings" => {
                let overrides = payload.get("overrides").filter(|v| v.is_object());
                if let Some(overrides) = overrides {
                    // The download preference touches nothing a job or a game is using.
                    let only_automatic = overrides
                        .as_object()
                        .is_some_and(|o| o.keys().all(|k| k == "auto_update"));
                    require(
                        only_automatic || !self.busy() && !self.game_mut(id)?.active()?,
                        "errors.engine.waitForOperation",
                    )?;
                    if let Some(env) = overrides["env"].as_str() {
                        install::parse_env(env)?;
                    }
                    let before = install::auto_update(&install::settings(), id);
                    install::save_game_overrides(id, overrides)?;
                    if !before && install::auto_update(&install::settings(), id) {
                        self.automation.check_soon(id);
                    }
                }
                if overrides.is_none() || payload.get("root").is_some() {
                    let root = text(payload, "root");
                    let runner = text(payload, "runner");
                    self.check_root_change(&root, &runner, payload)?;
                    let i = self.existing_installation(Path::new(&root), id)?;
                    if self.session.is_some() {
                        // The session was minted under the current profile; the new root
                        // must carry the same one.
                        if let Some(old) = self.any_installation() {
                            auth::transfer(old, &i)?;
                        }
                    }
                    self.select_root(&i.root, runner)?;
                    if let Some(env) = payload["env"].as_str() {
                        install::save_env(env)?;
                    }
                }
            }
            "open_folder" => open_folder::open(self.games[id].installation.as_ref())?,
            _ => self.start_job(shared, action, Some(self.games[id].game), payload)?,
        }
        Ok(())
    }
    /// The `launch` action, also used to start a game after `update`.
    fn launch_game(&mut self, id: &'static str, payload: &Value) -> Result<()> {
        self.game_mut(id)?.game.require_accepted(payload)?;
        require(self.session.is_some(), "auth.connectToPlay")?;
        require(!self.launch_blocked(id), "errors.engine.waitForOperation")?;
        require(
            !self.game_mut(id)?.active()?,
            "errors.launch.alreadyRunning",
        )?;
        let i = self
            .game_mut(id)?
            .installation
            .clone()
            .ok_or_else(|| Error::new("errors.install.select"))?;
        processes::idle(&i)?;
        // A previous session ends before its tracker is replaced.
        if let Some(g) = self.games.get_mut(id) {
            observe_playtime(&mut self.activity, id, g);
        }
        self.game_mut(id)?.launcher.take();
        #[cfg(test)]
        if self.test_launch {
            self.game_mut(id)?.launcher = Some(Launcher::testing());
            return Ok(());
        }
        let runner = self.runner_for(id);
        runtime::require_runtime(&i, &runner, &self.helper)?;
        self.ready_client()?;
        let result = self
            .client
            .as_ref()
            .unwrap()
            .authenticated(&mut self.session, |c, s| c.game(s, i.game));
        if !result.as_ref().is_err_and(|error| error.expired) {
            self.persist_session();
        }
        let tokens = result?;
        let gds = self.client.as_ref().unwrap().region.gds()?;
        let tracker = Tracker::new(i.clone())?;
        self.game_mut(id)?.tracker = Some(tracker);
        let launcher = Launcher::start(i, runner, self.helper.clone(), tokens, gds)?;
        self.game_mut(id)?.launcher = Some(launcher);
        Ok(())
    }
    /// Closes a game on its own thread; it never uses the global job slot.
    fn start_stop(&mut self, shared: &Shared, id: &'static str, force: bool) -> Result<()> {
        let kind = if force {
            "force_stop_game"
        } else {
            "stop_game"
        };
        let g = self.game_mut(id)?;
        require(!g.stopping(), "errors.engine.operationInProgress")?;
        require(
            g.launcher.is_some() && g.tracker.is_some(),
            "errors.launch.noEmberGame",
        )?;
        let mut tracker = g.tracker.take().unwrap();
        let mut launcher = g.launcher.take();
        g.stop = json!({"kind":kind,"running":true,"error":null,"result":null});
        let shared = shared.clone();
        std::thread::spawn(move || {
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                if !tracker.refresh()? {
                    if let Some(l) = launcher.as_mut() {
                        l.close();
                    }
                }
                tracker.stop(force)
            }))
            .unwrap_or_else(|_| Err(Error::new("errors.engine.operationFailedCheckRecovery")));
            if let Ok(mut e) = shared.lock() {
                let closed = outcome.as_ref().is_ok_and(|v| v["closed"] == true);
                if closed {
                    e.end_playtime(id);
                }
                let shutting_down = e.closed;
                let session = e.session.is_some();
                if let Some(g) = e.games.get_mut(id) {
                    if !closed {
                        g.tracker = Some(tracker);
                        g.launcher = launcher;
                    }
                    g.stop["running"] = json!(false);
                    if shutting_down {
                        return;
                    }
                    match outcome {
                        Ok(result) => g.stop["result"] = result,
                        Err(error) => g.stop["error"] = error.message(),
                    }
                }
                if closed && !shutting_down {
                    e.phase = if session { "ready" } else { "signed_out" }.into();
                    e.detail = msg("state.gameClosed");
                }
            }
        });
        Ok(())
    }
    /// Checks and starts the one heavy background job. `game` is the game it works on.
    fn start_job(
        &mut self,
        shared: &Shared,
        action: &str,
        game: Option<&'static Game>,
        payload: &Value,
    ) -> Result<()> {
        // Account and prefix jobs are global: they never carry a game in the job slot.
        let global = matches!(action, "bootstrap" | "renew_session" | "restore_account");
        let id = game.filter(|_| !global).map(|g| g.id.as_str());
        require(!self.busy(), "errors.engine.operationInProgress")?;
        if action == "restore_account" {
            require(
                self.restore_attempted
                    && self.remember_session
                    && self.session.is_none()
                    && self.image.is_none(),
                "errors.engine.operationUnavailable",
            )?;
        }
        if uses_session(action) && action != "restore_account" {
            require(self.session.is_some(), "auth.connectToContinue")?;
            self.ready_client()?;
        }
        if let Some(id) = id.filter(|_| {
            matches!(
                action,
                "apply_update" | "recover_update" | "uninstall" | "update"
            )
        }) {
            require(
                !self.game_mut(id)?.active()?,
                "errors.processes.closeGameBeforeModify",
            )?;
        }
        if action == "prepare_dependencies" {
            // Installers run in the Wine prefix shared by every game.
            require(
                !self.any_active()?,
                "errors.processes.closeGameBeforeModify",
            )?;
        }
        if action == "apply_update" {
            require(
                self.game_mut(id.unwrap_or(""))?.prepared.is_some(),
                "errors.updates.prepareFilesFirst",
            )?;
        }
        let mut bootstrap_game = None;
        let mut profile_source = None;
        if action == "bootstrap" {
            let target = game
                .or_else(|| self.first_installable())
                .ok_or_else(|| Error::new("errors.install.notSupported"))?;
            target.require_accepted(payload)?;
            require(!self.any_active()?, "errors.install.closeGameForNewPrefix")?;
            require(
                !text(payload, "prefix").is_empty() && !text(payload, "runner").is_empty(),
                "errors.install.specifyPrefixAndWine",
            )?;
            require(
                cfg!(windows) || runtime::resolve(&text(payload, "runner")).is_some(),
                "errors.runtime.wineNotFound",
            )?;
            bootstrap_game = Some(target);
            if self.session.is_some() {
                // A connected account keeps its identity under the new root.
                profile_source = self.any_installation().cloned();
            }
            self.image = None;
        }
        if action == "uninstall" {
            let id = id.unwrap_or("");
            require(payload["confirmed"] == true, "errors.uninstall.confirmPath")?;
            require(self.session.is_none(), "errors.uninstall.disconnectFirst")?;
            let g = self.game_mut(id)?;
            require(
                g.prepared.is_none() && !updates::recovery(g.installation.as_ref()),
                "errors.uninstall.finishPendingUpdate",
            )?;
            g.launcher.take();
            self.image = None;
        }
        if action == "update" {
            self.check_update_request(id.unwrap_or(""), payload)?;
        }
        if action == "prepare" {
            let id = id.unwrap_or("");
            // A fresh installation (nothing installed yet) needs the same acceptance.
            if self.game_mut(id)?.local["distribution_version"]
                .as_u64()
                .unwrap_or(0)
                == 0
            {
                self.game_mut(id)?.game.require_accepted(payload)?;
            }
            self.game_mut(id)?.prepared = None;
            self.save_prepared(id)?;
        }
        self.cancel.store(false, Ordering::Relaxed);
        let (installation, local, prepared) = match id.and_then(|id| self.games.get(id)) {
            Some(g) => (g.installation.clone(), g.local.clone(), g.prepared.clone()),
            None => (None, Value::Null, None),
        };
        let runner = match bootstrap_game {
            Some(game) => Runner::new(text(payload, "runner"), install::env_for(&game.id)),
            None => match id {
                Some(id) => self.runner_for(id),
                None => Runner::new(self.runner.clone(), install::extra_env()),
            },
        };
        let context = Worker {
            game_id: id.and_then(|id| self.games.get_key_value(id).map(|(k, _)| *k)),
            bootstrap_game,
            profile_source,
            installation,
            runner,
            helper: self.helper.clone(),
            staging: self.staging.clone(),
            prepared,
            local,
            client: self.client.as_ref().map(Client::requests_clone),
            session: self.session.clone(),
            session_start: session_hash(&self.session),
            cancel: self.cancel.clone(),
            new_installation: None,
            new_runner: None,
            new_updates: None,
            new_prepared: None,
            changes: 0,
        };
        self.job = json!({"kind":action,"game_id":id,"running":true,"error":null,"result":null,"automatic":false});
        if action == "update" {
            self.job["step"] = json!("check");
            self.job["launch"] = json!(payload["launch"] == true);
            self.job["repair"] = json!(payload["repair"] == true);
        }
        let action = action.to_owned();
        let payload = payload.clone();
        let shared = shared.clone();
        std::thread::spawn(move || {
            let mut worker = context;
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                worker.run(&shared, &action, &payload)
            }))
            .unwrap_or_else(|_| Err(Error::new("errors.engine.operationFailedCheckRecovery")));
            if let Ok(mut e) = shared.lock() {
                let uses_session = uses_session(&action);
                if let (Some(id), Ok(result)) = (worker.game_id, &outcome) {
                    e.record_job(id, &action, &worker, result);
                }
                // Whether the session is still the one this job started with.
                let session_unchanged = !uses_session
                    || e.session.is_none()
                    || session_hash(&e.session) == worker.session_start;
                if e.closed {
                    // Closing the window must not discard an already rotated refresh token.
                    if uses_session {
                        if outcome.as_ref().is_err_and(|error| error.expired) {
                            e.expire();
                        } else {
                            e.session = worker.session.take();
                            e.persist_session();
                            e.session = None;
                        }
                    }
                    e.job["running"] = json!(false);
                    return;
                }
                if uses_session {
                    // Another game may have launched meanwhile and rotated the credential;
                    // the newer session wins.
                    let theirs = worker.session.take();
                    if session_hash(&e.session) == worker.session_start {
                        e.session = theirs;
                    }
                    if !outcome.as_ref().is_err_and(|error| error.expired) {
                        e.persist_session();
                    }
                    if action == "restore_account" && e.session.is_some() {
                        e.phase = "ready".into();
                        e.detail = msg("state.accountConnected");
                        e.reauth = false;
                        let e = &mut *e;
                        e.automation.connected(&e.games);
                    }
                }
                if let Some(id) = worker.game_id {
                    if let Some(v) = worker.new_updates.take() {
                        if let Some(g) = e.games.get_mut(id) {
                            g.updates = v;
                        }
                    }
                    if let Some(p) = worker.new_prepared.take() {
                        if let Some(g) = e.games.get_mut(id) {
                            g.prepared = Some(p);
                        }
                        if e.save_prepared(id).is_err() {
                            if let Some(g) = e.games.get_mut(id) {
                                g.prepared = None;
                            }
                        }
                    }
                }
                if let Some(i) = worker.new_installation.take() {
                    let refused = match e.any_active() {
                        Ok(false) => None,
                        other => Some(other.err().unwrap_or_else(|| {
                            Error::new("errors.install.closeGameBeforeChangeInstall")
                        })),
                    };
                    // Selecting the root empties the slot; the finished job stays.
                    let finished = e.job.clone();
                    let failed = refused.or_else(|| {
                        let runner = worker.new_runner.take().unwrap_or_else(|| e.runner.clone());
                        e.select_root(&i.root, runner).err()
                    });
                    e.job = finished;
                    if let Some(error) = failed {
                        e.job["running"] = json!(false);
                        e.job["error"] = error.message();
                        e.job_finished(false);
                        return;
                    }
                }
                let changed = match (&outcome, action.as_str()) {
                    (Ok(_), "apply_update" | "recover_update" | "uninstall") => true,
                    (Ok(result), "update") => update_job::changed(result),
                    _ => false,
                };
                if let (Some(id), true) = (worker.game_id, changed) {
                    if let Some(g) = e.games.get_mut(id) {
                        g.local = updates::installed(g.game, g.installation.as_ref())
                            .unwrap_or(json!({"distribution_version":null}));
                        g.prepared = None;
                        if action == "uninstall" {
                            g.updates = Value::Null;
                        } else if g.updates.is_object() {
                            g.updates["distribution_version"] =
                                g.local["distribution_version"].clone();
                            g.updates["update_available"] = json!(
                                g.updates["published_version"].as_u64()
                                    > g.local["distribution_version"].as_u64()
                            );
                        }
                    }
                    let _ = e.save_prepared(id);
                    if action == "uninstall" {
                        e.phase = "signed_out".into();
                        e.detail = msg("uninstall.result.trashed");
                    }
                }
                e.job["running"] = json!(false);
                let cancelled = outcome.as_ref().is_err_and(|error| error.cancelled);
                match outcome {
                    Ok(result) => {
                        let launch = action == "update"
                            && payload["launch"] == true
                            && result["cancelled"] != true;
                        e.job["result"] = result;
                        // The slot is released: the usual launch checks apply.
                        if let (Some(id), true) = (worker.game_id, launch) {
                            e.launch_after_update(id, &payload);
                        }
                    }
                    Err(error) if error.cancelled => e.job["result"] = json!({"cancelled":true}),
                    Err(error) => {
                        if error.expired && session_unchanged {
                            e.expire();
                        }
                        e.job["error"] = error.message();
                    }
                }
                e.job_finished(cancelled);
            }
        });
        Ok(())
    }
    pub fn authentication_pending(&self) -> bool {
        self.remember_session && self.job_uses_session()
    }
    pub fn close(&mut self) {
        self.closed = true;
        self.cancel.store(true, Ordering::Relaxed);
        let ids: Vec<_> = self.games.keys().copied().collect();
        for id in ids {
            self.end_playtime(id);
        }
        for game in self.games.values_mut() {
            game.launcher.take();
        }
        self.session = None;
        self.client = None;
        self.image = None;
    }
}
struct Worker {
    game_id: Option<&'static str>,
    bootstrap_game: Option<&'static Game>,
    /// Installation whose protocol profile a bootstrapped prefix inherits (connected account).
    profile_source: Option<Installation>,
    installation: Option<Installation>,
    runner: Runner,
    helper: PathBuf,
    staging: PathBuf,
    prepared: Option<PathBuf>,
    local: Value,
    client: Option<Client>,
    session: Option<Session>,
    session_start: Option<String>,
    cancel: Arc<AtomicBool>,
    new_installation: Option<Installation>,
    new_runner: Option<String>,
    new_updates: Option<Value>,
    new_prepared: Option<PathBuf>,
    /// File changes of the plan a manual apply used, for the activity history.
    changes: u64,
}
impl Worker {
    fn run(&mut self, shared: &Shared, action: &str, payload: &Value) -> Result<Value> {
        if action == "bootstrap" {
            let game = self
                .bootstrap_game
                .ok_or_else(|| Error::new("errors.install.notSupported"))?;
            let installation =
                install::create_prefix(Path::new(&text(payload, "prefix")), &self.runner, game)?;
            runtime::prepare(&installation, &self.runner, &self.helper, |v| {
                progress(shared, v)
            })?;
            match &self.profile_source {
                Some(source) => auth::transfer(source, &installation)?,
                None => {
                    auth::profile(&installation)?;
                }
            }
            self.new_runner = Some(self.runner.path.clone());
            self.new_installation = Some(installation);
            return Ok(json!({"prefix_created":true}));
        }
        if action == "restore_account" {
            if let Some(saved) = crate::remember::load()? {
                self.session = Some(
                    self.client
                        .as_ref()
                        .ok_or_else(Error::expired)?
                        .restore(&saved)?,
                );
                return Ok(json!({"session_restored":true}));
            }
            return Ok(json!({"session_restored":false}));
        }
        if action == "renew_session" {
            let session = self.session.as_ref().ok_or_else(Error::expired)?;
            self.session = Some(
                self.client
                    .as_ref()
                    .ok_or_else(Error::expired)?
                    .refresh(session)?,
            );
            return Ok(json!({"session_renewed":true}));
        }
        if action == "update" {
            return self.update(shared, payload);
        }
        let i = &self.installation()?.clone();
        match action {
            "check_updates" | "prepare" => {
                let published = self.published()?;
                if action == "prepare" {
                    let result = self.download(shared, &published)?;
                    self.new_prepared = Some(PathBuf::from(text(&result, "prepared_directory")));
                    Ok(result)
                } else {
                    Ok(self.new_updates.clone().unwrap_or(Value::Null))
                }
            }
            "apply_update" => {
                let folder = self
                    .prepared
                    .as_deref()
                    .ok_or_else(|| Error::new("errors.updates.prepareFirst"))?;
                self.changes = update_job::file_changes(folder);
                let result = updates::apply(i, folder)?;
                if let Some(version) = result["version"].as_u64() {
                    download::discard_pending(i, &self.staging, version);
                }
                Ok(result)
            }
            "recover_update" => updates::recover(i),
            "verify" => {
                let version = self.local["distribution_version"]
                    .as_u64()
                    .ok_or_else(|| Error::new("errors.updates.unknownInstalledVersion"))?;
                let raw = crate::manifest::fetch(i.game, version, None)?;
                let plan = crate::manifest::plan(i.game, &i.game_dir(), &raw, version)?;
                let files = plan["entries"].as_array().unwrap();
                Ok(
                    json!({"matching":files.iter().filter(|x|x["kind"]=="F"&&x["status"]=="matching").count(),"files":files.iter().filter(|x|x["kind"]=="F").count(),"download_bytes":plan["download_bytes"],"blocked":plan["blocked"]}),
                )
            }
            "prepare_dependencies" => {
                runtime::prepare(i, &self.runner, &self.helper, |v| progress(shared, v))
            }
            "uninstall" => uninstall(i, &text(payload, "path")),
            _ => Err(Error::new("errors.engine.operationUnavailable")),
        }
    }
}
impl Worker {
    fn installation(&self) -> Result<&Installation> {
        self.installation
            .as_ref()
            .ok_or_else(|| Error::new("errors.install.selectInSettingsShort"))
    }
    /// Asks STOVE for the published version and remembers its public part.
    fn published(&mut self) -> Result<Value> {
        let i = self
            .installation
            .as_ref()
            .ok_or_else(|| Error::new("errors.install.selectInSettingsShort"))?;
        let installed = self.local["distribution_version"].as_u64().unwrap_or(0);
        let raw = self
            .client
            .as_ref()
            .ok_or_else(Error::expired)?
            .authenticated(&mut self.session, |c, s| c.published(s, i.game, installed))?;
        let published = updates::published(i.game, &raw, installed)?;
        let mut public = published.clone();
        public.as_object_mut().unwrap().remove("project_url");
        self.new_updates = Some(public);
        Ok(published)
    }
    /// Downloads and verifies what `published` needs, reporting progress in the job.
    fn download(&self, shared: &Shared, published: &Value) -> Result<Value> {
        let mut sample = (Instant::now(), 0u64, 0f64, String::new());
        download::prepare(
            self.installation()?,
            published,
            &self.staging,
            &self.cancel,
            |mut value| {
                let key = format!("{}:{}", value["phase"], value["package_index"]);
                let received = value["downloaded_bytes"].as_u64().unwrap_or(0);
                if key != sample.3 || received < sample.1 {
                    sample = (Instant::now(), received, 0.0, key);
                } else if sample.0.elapsed().as_secs_f64() >= 0.25 {
                    sample.2 = (received - sample.1) as f64 / sample.0.elapsed().as_secs_f64();
                    sample.0 = Instant::now();
                    sample.1 = received;
                }
                let speed = if value["phase"] == "download" {
                    sample.2
                } else {
                    0.0
                };
                value["bytes_per_second"] = json!(speed);
                value["eta_seconds"] = if speed > 0.0 {
                    json!(
                        value["total_bytes"]
                            .as_u64()
                            .unwrap_or(0)
                            .saturating_sub(received) as f64
                            / speed
                    )
                } else {
                    Value::Null
                };
                progress(shared, value);
            },
        )
    }
}
/// Starts and ends play time from what the game's tracker currently reports.
fn observe_playtime(activity: &mut Activity, id: &str, g: &mut GameState) {
    let alive = g.tracker.as_ref().is_some_and(|t| t.seen && !t.finished);
    // While closing, the tracker lives on the closing thread.
    let ended = g.tracker.as_ref().map_or(!g.stopping(), |t| t.finished);
    match g.playing {
        None if alive => g.playing = Some(Instant::now()),
        Some(since) if ended => {
            g.playing = None;
            activity.finish(id, since.elapsed().as_secs());
        }
        Some(since) => activity.checkpoint(id, since.elapsed().as_secs()),
        None => {}
    }
}
fn progress(shared: &Shared, value: Value) {
    if let Ok(mut e) = shared.lock() {
        if e.closed {
            return;
        }
        if value["phase"] == "runtime_download" {
            let downloaded = value["downloaded_bytes"].as_f64().unwrap_or(0.0) / 1048576.0;
            let total = value["total_bytes"].as_f64().unwrap_or(0.0) / 1048576.0;
            e.job["detail"] = if total > 0.0 {
                msg_with(
                    "runtime.webview2DownloadingProgress",
                    json!({"downloaded":format!("{downloaded:.0}"),"total":format!("{total:.0}")}),
                )
            } else {
                msg_with(
                    "runtime.webview2Downloading",
                    json!({"downloaded":format!("{downloaded:.0}")}),
                )
            };
        } else if value["phase"] == "runtime_install" {
            e.job["detail"] = json!("runtime.installingWebview2");
        } else {
            e.job["progress"] = value;
        }
    }
}
pub fn uninstall(i: &Installation, confirmed: &str) -> Result<Value> {
    let game = i.game_dir();
    require(
        confirmed == game.to_string_lossy(),
        "errors.install.selectedChanged",
    )?;
    fs::physical(&game)?;
    require(
        game.is_dir()
            && updates::installed(i.game, Some(i))?["distribution_version"]
                .as_u64()
                .is_some(),
        "errors.install.selectedVerifyFailed",
    )?;
    i.executable()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let parent = game.parent().unwrap().metadata()?;
        let meta = game.metadata()?;
        require(
            parent.dev() == meta.dev() && parent.ino() != meta.ino(),
            "errors.uninstall.mountPoint",
        )?;
    }
    processes::idle(i)?;
    let _lock = fs::Lock::game(&game)?;
    processes::idle(i)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let current = game.join(".stove-update.lock").symlink_metadata()?;
        let held = _lock.0.metadata()?;
        require(
            current.dev() == held.dev() && current.ino() == held.ino(),
            "errors.install.changedDuringOperation",
        )?;
    }
    if cfg!(target_os = "linux") {
        let executable =
            which::which("gio").map_err(|_| Error::new("errors.uninstall.gioRequired"))?;
        let mut c = std::process::Command::new(executable);
        c.arg("trash")
            .arg("--")
            .arg(&game)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        require(
            runtime::run(&mut c, 30)?.success(),
            "errors.uninstall.trashFailed",
        )?;
    } else {
        trash::delete(&game).map_err(|_| Error::new("errors.uninstall.trashFailed"))?;
    }
    require(
        std::fs::symlink_metadata(&game).is_err(),
        "errors.uninstall.trashFailedReview",
    )?;
    Ok(json!({"uninstalled":true,"trashed":true,"path":game}))
}
