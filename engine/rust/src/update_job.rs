//! The `update` job (check, download, apply, then launch) and the history entries that
//! finished jobs leave behind.
use super::{Engine, Shared, Worker};
use crate::{download, fs, require, text, updates, Error, Result};
use serde_json::{json, Value};
use std::{
    path::{Path, PathBuf},
    sync::atomic::Ordering,
};
/// Whether an `update` result changed the installed game.
pub(super) fn changed(result: &Value) -> bool {
    result["updated"] == true || result["repaired_files"].as_u64().unwrap_or(0) > 0
}
/// How many files a prepared plan creates, replaces or removes.
pub(super) fn file_changes(folder: &Path) -> u64 {
    fs::json(&folder.join("prepared.json"))
        .ok()
        .and_then(|receipt| {
            Some(
                receipt["entries"]
                    .as_array()?
                    .iter()
                    .filter(|x| {
                        x["kind"] != "D"
                            && matches!(
                                x["status"].as_str(),
                                Some("missing" | "modified" | "remove")
                            )
                    })
                    .count() as u64,
            )
        })
        .unwrap_or(0)
}
impl Engine {
    /// Refusals that are known before the job starts.
    pub(super) fn check_update_request(&mut self, id: &str, payload: &Value) -> Result<()> {
        for key in ["launch", "repair"] {
            require(
                payload.get(key).is_none_or(Value::is_boolean),
                "errors.request.invalid",
            )?;
        }
        let g = self.game_mut(id)?;
        if payload["launch"] == true || g.local["distribution_version"].as_u64().unwrap_or(0) == 0 {
            g.game.require_accepted(payload)?;
        }
        require(
            g.installation.is_some(),
            "errors.install.selectInSettingsShort",
        )?;
        require(
            !updates::recovery(g.installation.as_ref()),
            "errors.fs.updateNeedsRecovery",
        )
    }
    /// Launches once the update job has released the slot. A failure is carried by the
    /// job; the update stays applied.
    pub(super) fn launch_after_update(&mut self, id: &'static str, payload: &Value) {
        self.job["step"] = json!("launch");
        match self.launch_game(id, payload) {
            Ok(()) => self.job["result"]["launched"] = json!(true),
            Err(error) => {
                if error.expired {
                    self.expire();
                }
                self.job["error"] = error.message();
            }
        }
    }
    /// Adds a finished job to the local activity history.
    pub(super) fn record_job(&mut self, id: &str, action: &str, worker: &Worker, result: &Value) {
        let from = worker.local["distribution_version"]
            .as_u64()
            .filter(|v| *v > 0);
        let installed = || {
            let g = self.games.get(id)?;
            updates::installed(g.game, g.installation.as_ref()).ok()?["distribution_version"]
                .as_u64()
        };
        let event = match action {
            "verify" => Some((
                "verified",
                json!({"matching":result["matching"],"files":result["files"]}),
            )),
            "uninstall" => Some(("uninstalled", json!({}))),
            "apply_update" | "update" => {
                let repaired = if action == "update" {
                    result["repaired_files"].as_u64().unwrap_or(0)
                } else {
                    worker.changes
                };
                if action == "update" && !changed(result) {
                    None
                } else {
                    installed().and_then(|to| match from {
                        None => Some(("installed", json!({ "version": to }))),
                        Some(from) if from != to => Some(("updated", json!({"from":from,"to":to}))),
                        Some(_) if repaired > 0 => Some(("repaired", json!({ "files": repaired }))),
                        Some(_) => None,
                    })
                }
            }
            _ => None,
        };
        if let Some((kind, params)) = event {
            self.activity.record(id, kind, params);
        }
    }
}
impl Worker {
    pub(super) fn update(&mut self, shared: &Shared, payload: &Value) -> Result<Value> {
        let installed = self.local["distribution_version"]
            .as_u64()
            .filter(|v| *v > 0);
        let result = |to: Option<u64>, repaired: u64| json!({"updated":to.is_some() && to != installed,"from":installed,"to":to.or(installed),"repaired_files":repaired,"launched":false});
        match self.update_steps(shared, payload, installed) {
            Ok((to, repaired)) => Ok(result(to, repaired)),
            Err(error) if error.cancelled => {
                let mut value = result(None, 0);
                value["cancelled"] = json!(true);
                Ok(value)
            }
            Err(error) => Err(error),
        }
    }
    /// Returns the version applied (`None` when nothing was) and the repaired file count.
    fn update_steps(
        &mut self,
        shared: &Shared,
        payload: &Value,
        installed: Option<u64>,
    ) -> Result<(Option<u64>, u64)> {
        let i = self.installation()?.clone();
        // Without a known version only a fresh destination can be installed safely.
        require(
            installed.is_some() || !i.game_dir().exists(),
            "errors.updates.unknownInstalledVersion",
        )?;
        let published = self.published()?;
        download::cancel(&self.cancel)?;
        let version = published["published_version"]
            .as_u64()
            .ok_or_else(|| Error::new("errors.download.invalidVersion"))?;
        let repair = payload["repair"] == true;
        if let Some(current) = installed.filter(|v| !repair && version <= *v) {
            download::discard_pending(&i, &self.staging, current);
            return Ok((None, 0));
        }
        // A repair always plans again against the files on disk.
        let reusable = self.prepared.clone().filter(|p| {
            !repair
                && updates::summary(i.game, p).is_ok_and(|s| {
                    s["published_version"].as_u64() == Some(version)
                        && s["installed_version"].as_u64() == Some(installed.unwrap_or(0))
                })
        });
        let folder = match reusable {
            Some(folder) => folder,
            None => {
                self.step(shared, "download")?;
                let prepared = self.download(shared, &published)?;
                PathBuf::from(text(&prepared, "prepared_directory"))
            }
        };
        let changes = file_changes(&folder);
        let same_version = installed == Some(version);
        let summary = updates::summary(i.game, &folder)?;
        if same_version && summary["change_count"] == 0 {
            download::discard_pending(&i, &self.staging, version);
            return Ok((None, 0));
        }
        self.new_prepared = Some(folder.clone());
        self.step(shared, "apply")?;
        if let Err(error) = updates::apply(&i, &folder) {
            // These preparations can never apply; the next attempt downloads again.
            if matches!(
                error.key.as_str(),
                "errors.transaction.missingPreparedPackage"
                    | "errors.transaction.preparedPackageChanged"
            ) {
                self.new_prepared = None;
                self.discard_prepared(shared);
            }
            return Err(error);
        }
        self.new_prepared = None;
        self.discard_prepared(shared);
        download::discard_pending(&i, &self.staging, version);
        let repaired = if same_version { changes } else { 0 };
        Ok((Some(version), repaired))
    }
    /// Forgets the game's prepared pointer: it was applied, or it never can be.
    fn discard_prepared(&self, shared: &Shared) {
        let (Ok(mut e), Some(id)) = (shared.lock(), self.game_id) else {
            return;
        };
        if let Some(g) = e.games.get_mut(id) {
            g.prepared = None;
        }
        let _ = e.save_prepared(id);
    }
    /// Moves the job to its next step. Cancellation is decided under the same lock that
    /// accepts it, so nothing is cancelled once files start changing.
    fn step(&self, shared: &Shared, step: &str) -> Result<()> {
        let mut e = shared
            .lock()
            .map_err(|_| Error::new("errors.engine.unavailable"))?;
        if e.closed || self.cancel.load(Ordering::Relaxed) {
            return Err(Error::cancelled());
        }
        if step == "apply" {
            if let Some(g) = self.game_id.and_then(|id| e.games.get_mut(id)) {
                require(!g.active()?, "errors.processes.closeGameBeforeModify")?;
            }
        }
        e.job["step"] = json!(step);
        if step == "apply" {
            // The download figures no longer describe what the job is doing.
            if let Some(job) = e.job.as_object_mut() {
                job.remove("progress");
                job.remove("detail");
            }
        }
        Ok(())
    }
}
