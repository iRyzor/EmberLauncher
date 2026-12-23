//! Engine-owned background work, driven by `poll`: once per run, check installed games and
//! then download (never apply) updates for those with automatic updates. Enabling automatic
//! updates or connecting again checks those games once more.
use super::{Engine, GameState, Shared};
use crate::{install, require, runtime, text, updates, Error, Result};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, VecDeque},
    path::Path,
    sync::atomic::Ordering,
    time::{Duration, Instant},
};
/// How long a user action waits for an automatic job to stop or finish.
const PREEMPT_WAIT: Duration = Duration::from_secs(12);
/// How long the result of a user's job stays before automatic work may replace it.
const QUIET: Duration = Duration::from_secs(30);
/// Games still to check and, after all checks, to download.
#[derive(Default)]
pub(super) struct Automation {
    started: bool,
    checks: VecDeque<&'static str>,
    downloads: VecDeque<&'static str>,
    /// The running automatic download was cancelled to make room for a user action.
    preempted: bool,
    /// When the last job the user asked for finished.
    user_finished: Option<Instant>,
}
fn enqueue(queue: &mut VecDeque<&'static str>, id: &'static str) {
    if !queue.contains(&id) {
        queue.push_back(id);
    }
}
impl Automation {
    pub(super) fn check_soon(&mut self, id: &'static str) {
        enqueue(&mut self.checks, id);
    }
    /// A new connection: games with automatic updates are checked again.
    pub(super) fn connected(&mut self, games: &BTreeMap<&'static str, GameState>) {
        if !self.started {
            return;
        }
        let settings = install::settings();
        for id in games.keys() {
            if install::auto_update(&settings, id) {
                self.check_soon(id);
            }
        }
    }
}
impl Engine {
    /// Starts the next automatic job when the engine is connected and idle.
    pub(super) fn automate(&mut self, shared: &Shared) -> Result<()> {
        if self.session.is_none() || self.image.is_some() || self.busy() || self.any_active()? {
            return Ok(());
        }
        // What a user's job left behind is not overwritten: an error stays until the user
        // does something else, any other result for a while.
        let failed =
            self.job.is_object() && self.job["automatic"] != true && !self.job["error"].is_null();
        if failed
            || self
                .automation
                .user_finished
                .is_some_and(|t| t.elapsed() < QUIET)
        {
            return Ok(());
        }
        let settings = install::settings();
        if !self.automation.started {
            self.automation.started = true;
            let all = crate::preferences::read(&settings)["check_on_start"] == true;
            for id in self.games.keys() {
                if all || install::auto_update(&settings, id) {
                    self.automation.check_soon(id);
                }
            }
        }
        while let Some(id) = self.automation.checks.pop_front() {
            if self.games.get(id).is_some_and(GameState::installed) {
                enqueue(&mut self.automation.downloads, id);
                self.start_automatic(shared, "check_updates", id);
                return Ok(());
            }
        }
        while let Some(id) = self.automation.downloads.pop_front() {
            let Some(g) = self.games.get(id) else {
                continue;
            };
            // The setting or the state may have changed since the check.
            if g.prepared.is_none()
                && g.updates["update_available"] == true
                && install::auto_update(&settings, id)
                && !updates::recovery(g.installation.as_ref())
            {
                self.start_automatic(shared, "prepare", id);
                break;
            }
        }
        Ok(())
    }
    /// A job that cannot start is dropped for this run and never reported to the caller.
    fn start_automatic(&mut self, shared: &Shared, kind: &str, id: &'static str) {
        let Some(game) = self.games.get(id).map(|g| g.game) else {
            return;
        };
        if self
            .start_job(shared, kind, Some(game), &json!({ "game_id": id }))
            .is_ok()
        {
            // The worker cannot finish before the caller releases the engine lock.
            self.job["automatic"] = json!(true);
        }
    }
    /// Called once a job has released the slot.
    pub(super) fn job_finished(&mut self, cancelled: bool) {
        let preempted = std::mem::take(&mut self.automation.preempted);
        if self.job["kind"] == "restore_account" {
            // Signing in by itself leaves nothing to read.
        } else if self.job["automatic"] != true {
            self.automation.user_finished = Some(Instant::now());
        } else if preempted && cancelled {
            // It resumes once the engine is idle again; failures are not retried.
            let id = self.job["game_id"].as_str().unwrap_or("");
            if let Some((id, _)) = self.games.get_key_value(id) {
                self.automation.downloads.push_front(id);
            }
        }
    }
    #[cfg(test)]
    pub(crate) fn age_user_job(&mut self, seconds: u64) {
        self.automation.user_finished = Instant::now().checked_sub(Duration::from_secs(seconds));
    }
    /// User actions take precedence over automatic jobs: a download is cancelled (it is
    /// resumed later), a check is short and left to finish. Either way the caller waits,
    /// without the lock, for the slot. An invalid request returns its error instead and
    /// disturbs nothing.
    pub(super) fn preempt_automatic(
        shared: &Shared,
        action: &str,
        payload: &Value,
    ) -> Option<Error> {
        let automatic = |e: &Engine| e.busy() && e.job["automatic"] == true;
        {
            let Ok(mut e) = shared.lock() else {
                return None;
            };
            if !automatic(&e) {
                return None;
            }
            match e.needs_slot(action, payload) {
                Ok(true) => {}
                Ok(false) => return None,
                Err(error) => return Some(error),
            }
            if e.job["kind"] == "prepare" {
                e.automation.preempted = true;
                e.cancel.store(true, Ordering::Relaxed);
                e.job["cancelling"] = json!(true);
            }
        }
        let deadline = Instant::now() + PREEMPT_WAIT;
        // On timeout the action reports the usual busy error; a cancellation stands.
        while Instant::now() < deadline && shared.lock().is_ok_and(|e| automatic(&e)) {
            std::thread::sleep(Duration::from_millis(20));
        }
        None
    }
    /// Whether `action` is a user action that needs the job slot. Fails for a request that
    /// would be refused anyway, checking only what does not depend on the slot.
    fn needs_slot(&mut self, action: &str, payload: &Value) -> Result<bool> {
        const CLOSE_GAME: &str = "errors.processes.closeGameBeforeModify";
        match action {
            "launch"
            | "update"
            | "prepare"
            | "apply_update"
            | "recover_update"
            | "verify"
            | "uninstall"
            | "prepare_dependencies"
            | "settings"
            | "check_updates" => {
                let id = self.game_key(payload)?;
                if action == "update" {
                    self.check_update_request(id, payload)?;
                }
                if matches!(action, "launch" | "update" | "prepare" | "check_updates") {
                    require(self.session.is_some(), "auth.connectToContinue")?;
                }
                let session = self.session.is_some();
                let any_active = matches!(action, "prepare_dependencies") && self.any_active()?;
                let g = self.game_mut(id)?;
                let fresh = g.local["distribution_version"].as_u64().unwrap_or(0) == 0;
                match action {
                    "launch" => {
                        g.game.require_accepted(payload)?;
                        require(!g.active()?, "errors.launch.alreadyRunning")?;
                        require(g.installation.is_some(), "errors.install.select")?;
                    }
                    "update" => require(!g.active()?, CLOSE_GAME)?,
                    "prepare" | "check_updates" => {
                        require(
                            g.installation.is_some(),
                            "errors.install.selectInSettingsShort",
                        )?;
                        if action == "prepare" && fresh {
                            g.game.require_accepted(payload)?;
                        }
                    }
                    "apply_update" => {
                        require(!g.active()?, CLOSE_GAME)?;
                        require(g.prepared.is_some(), "errors.updates.prepareFilesFirst")?;
                    }
                    "recover_update" => {
                        require(!g.active()?, CLOSE_GAME)?;
                        require(
                            g.installation.is_some(),
                            "errors.install.selectInSettingsShort",
                        )?;
                    }
                    "verify" => {
                        require(
                            g.installation.is_some(),
                            "errors.install.selectInSettingsShort",
                        )?;
                        require(!fresh, "errors.updates.unknownInstalledVersion")?;
                    }
                    "uninstall" => {
                        require(payload["confirmed"] == true, "errors.uninstall.confirmPath")?;
                        require(!session, "errors.uninstall.disconnectFirst")?;
                        require(!g.active()?, CLOSE_GAME)?;
                        require(
                            g.prepared.is_none() && !updates::recovery(g.installation.as_ref()),
                            "errors.uninstall.finishPendingUpdate",
                        )?;
                    }
                    "prepare_dependencies" => {
                        require(!any_active, CLOSE_GAME)?;
                        require(
                            g.installation.is_some(),
                            "errors.install.selectInSettingsShort",
                        )?;
                    }
                    _ => return self.settings_need_slot(id, payload),
                }
            }
            "bootstrap" => {
                let game = self
                    .optional_game(payload)?
                    .or_else(|| self.first_installable())
                    .ok_or_else(|| Error::new("errors.install.notSupported"))?;
                game.require_accepted(payload)?;
                require(!self.any_active()?, "errors.install.closeGameForNewPrefix")?;
                require(
                    !text(payload, "prefix").is_empty() && !text(payload, "runner").is_empty(),
                    "errors.install.specifyPrefixAndWine",
                )?;
                require(
                    cfg!(windows) || runtime::resolve(&text(payload, "runner")).is_some(),
                    "errors.runtime.wineNotFound",
                )?;
            }
            "new_installation" => {
                let game = self.optional_game(payload)?;
                if let Some(game) = game {
                    game.require_accepted(payload)?;
                }
                let root = text(payload, "root");
                self.check_root_request(&root, &text(payload, "runner"), payload)?;
                self.fresh_installation(Path::new(&root), game)?
                    .game
                    .require_accepted(payload)?;
            }
            "renew_session" => {
                self.optional_game(payload)?;
                require(self.session.is_some(), "auth.connectToContinue")?;
            }
            "account_settings" => {
                require(!self.any_active()?, "errors.engine.waitForOperation")?;
                return Ok(payload["remember_session"].is_boolean());
            }
            "logout" => require(
                !self.any_active()?,
                "errors.session.closeGameBeforeDisconnect",
            )?,
            "login" => {
                require(!self.any_active()?, "errors.session.closeGameBeforeSwitch")?;
                if self.client.is_none() {
                    self.protocol_client()?;
                }
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
    fn settings_need_slot(&mut self, id: &'static str, payload: &Value) -> Result<bool> {
        let overrides = payload.get("overrides").and_then(Value::as_object);
        let root_change = overrides.is_none() || payload.get("root").is_some();
        let edits = overrides.is_some_and(|o| o.keys().any(|k| k != "auto_update"));
        if let Some(overrides) = overrides.filter(|_| edits) {
            require(
                !self.game_mut(id)?.active()?,
                "errors.engine.waitForOperation",
            )?;
            if let Some(env) = overrides.get("env").and_then(Value::as_str) {
                install::parse_env(env)?;
            }
            if let Some(runner) = overrides.get("runner").and_then(Value::as_str) {
                require(
                    cfg!(windows) || runner.is_empty() || runtime::resolve(runner).is_some(),
                    "errors.runtime.wineNotFound",
                )?;
            }
        }
        if root_change {
            let root = text(payload, "root");
            self.check_root_request(&root, &text(payload, "runner"), payload)?;
            self.existing_installation(Path::new(&root), id)?;
        }
        Ok(edits || root_change)
    }
}
