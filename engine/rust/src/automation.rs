//! Engine-owned background work, driven by `poll`: once per run, check installed games and
//! then download (never apply) updates for those with automatic updates.
use super::{Engine, Shared};
use crate::{install, updates, Result};
use serde_json::{json, Value};
use std::{
    collections::VecDeque,
    sync::atomic::Ordering,
    time::{Duration, Instant},
};
/// How long a user action waits for a cancelled automatic download to stop.
const PREEMPT_WAIT: Duration = Duration::from_secs(12);
/// Queues of games still to handle; `None` until that stage starts.
#[derive(Default)]
pub(super) struct Automation {
    checks: Option<VecDeque<&'static str>>,
    downloads: Option<VecDeque<&'static str>>,
}
impl Engine {
    /// Starts the next automatic job when the engine is connected and idle.
    pub(super) fn automate(&mut self, shared: &Shared) -> Result<()> {
        if self.session.is_none() || self.image.is_some() || self.busy() || self.any_active()? {
            return Ok(());
        }
        let settings = install::settings();
        if self.automation.checks.is_none() {
            let enabled = crate::preferences::read(&settings)["check_on_start"] == true;
            self.automation.checks = Some(
                self.games
                    .iter()
                    .filter(|(_, g)| {
                        enabled
                            && g.local["distribution_version"].as_u64().is_some()
                            && g.installation
                                .as_ref()
                                .is_some_and(|i| i.executable().is_ok_and(|p| p.is_file()))
                    })
                    .map(|(id, _)| *id)
                    .collect(),
            );
        }
        if let Some(id) = self
            .automation
            .checks
            .as_mut()
            .and_then(VecDeque::pop_front)
        {
            self.start_automatic(shared, "check_updates", id);
            return Ok(());
        }
        if self.automation.downloads.is_none() {
            self.automation.downloads = Some(
                self.games
                    .iter()
                    .filter(|(id, g)| {
                        g.updates["update_available"] == true && install::auto_update(&settings, id)
                    })
                    .map(|(id, _)| *id)
                    .collect(),
            );
        }
        while let Some(id) = self
            .automation
            .downloads
            .as_mut()
            .and_then(VecDeque::pop_front)
        {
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
    /// `launch` and `update` take precedence over an automatic download: cancel it (it can
    /// be resumed) and wait, without the lock, for the slot.
    pub(super) fn preempt_download(shared: &Shared, payload: &Value) {
        let automatic =
            |e: &Engine| e.busy() && e.job["automatic"] == true && e.job["kind"] == "prepare";
        {
            let Ok(mut e) = shared.lock() else {
                return;
            };
            if !automatic(&e) || e.session.is_none() || e.game_key(payload).is_err() {
                return;
            }
            e.cancel.store(true, Ordering::Relaxed);
            e.job["cancelling"] = json!(true);
        }
        let deadline = Instant::now() + PREEMPT_WAIT;
        // On timeout the action reports the usual busy error; the cancellation stands.
        while Instant::now() < deadline && shared.lock().is_ok_and(|e| automatic(&e)) {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
