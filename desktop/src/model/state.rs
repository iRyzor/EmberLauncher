//! Rules the views follow: the primary button, snapshot ordering, the
//! experimental gate, queued play and what changed between two snapshots.

use super::{GameState, Job, Snapshot};
use serde_json::{Value, json};
use std::collections::HashSet;

/// Keeps a late poll from overwriting the result of a newer action.
#[derive(Default)]
pub struct Sync {
    revision: u64,
    inflight: bool,
    polling: bool,
}

impl Sync {
    /// Returns the revision to hand back to `end_poll`, or None to skip this tick.
    pub fn begin_poll(&mut self) -> Option<u64> {
        if self.polling || self.inflight {
            return None;
        }
        self.polling = true;
        Some(self.revision)
    }

    /// Whether the polled snapshot is still current.
    pub fn end_poll(&mut self, started: u64) -> bool {
        self.polling = false;
        !self.inflight && self.revision == started
    }

    pub fn begin_action(&mut self) -> bool {
        if self.inflight {
            return false;
        }
        self.inflight = true;
        self.revision += 1;
        true
    }

    pub fn end_action(&mut self) {
        self.inflight = false;
    }

    pub fn busy(&self) -> bool {
        self.inflight
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Primary {
    Loading,
    NewsOnly,
    Install,
    ContinueInstall,
    ConnectAndPlay,
    UpdateAndPlay,
    Play,
    /// A job on this game; the progress bar shows it and may offer cancel.
    Progress,
    /// Another job holds the account session.
    Preparing,
    Starting,
    CloseGame,
    Closing,
    Recover,
}

fn session_job(job: &Job) -> bool {
    matches!(
        job.kind.as_str(),
        "restore_account" | "renew_session" | "check_updates" | "prepare" | "update"
    )
}

/// The button and whether it can be pressed now.
pub fn primary(snap: &Snapshot, id: &str, loaded: bool, busy: bool) -> (Primary, bool) {
    if !loaded {
        return (Primary::Loading, false);
    }
    let Some(g) = snap.games.get(id) else {
        return (Primary::NewsOnly, false);
    };
    if g.stopping() {
        return (Primary::Closing, false);
    }
    if g.game_starting {
        return (Primary::Starting, false);
    }
    if g.game_running {
        return (Primary::CloseGame, !busy);
    }
    let job = snap.job_running();
    if let Some(job) = job
        && job.game_id.as_deref() == Some(id)
        && !job.automatic
    {
        return (Primary::Progress, false);
    }
    // Unattended jobs never block: the engine cancels a download for the user,
    // and a press during a check is queued until it ends.
    let blocking = job.is_some_and(|j| !j.automatic && (session_job(j) || j.game_id.is_none()));
    if blocking {
        return (Primary::Preparing, false);
    }
    let button = if g.recovery_needed {
        Primary::Recover
    } else if !g.game_installed {
        if g.prepared || g.resumable_download.is_some() || g.fresh_destination {
            Primary::ContinueInstall
        } else {
            Primary::Install
        }
    } else if !snap.connected {
        Primary::ConnectAndPlay
    } else if g.prepared || g.update_available() {
        Primary::UpdateAndPlay
    } else {
        Primary::Play
    };
    (button, !busy)
}

/// `update` only when there is something to fetch, else `launch`.
pub fn play_action(game: &GameState) -> &'static str {
    if game.update_available() || game.prepared || !game.game_installed {
        "update"
    } else {
        "launch"
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Call {
    pub action: String,
    pub payload: Value,
}

impl Call {
    pub fn new(action: &str, payload: Value) -> Self {
        Self {
            action: action.into(),
            payload,
        }
    }

    pub fn game(action: &str, id: &str) -> Self {
        Self::new(action, json!({ "game_id": id }))
    }

    pub fn with(mut self, key: &str, value: impl Into<Value>) -> Self {
        self.payload[key] = value.into();
        self
    }

    pub fn game_id(&self) -> Option<&str> {
        self.payload["game_id"].as_str()
    }
}

/// Play request for a game, with the update chosen from the latest state.
pub fn play_call(game: &GameState, id: &str) -> Call {
    match play_action(game) {
        "update" => Call::game("update", id)
            .with("launch", true)
            .with("repair", false),
        action => Call::game(action, id),
    }
}

/// Experimental games are confirmed once per run.
#[derive(Default)]
pub struct Gate {
    accepted: HashSet<String>,
}

impl Gate {
    const GATED: [&'static str; 5] = [
        "launch",
        "update",
        "prepare",
        "bootstrap",
        "new_installation",
    ];

    /// The call to send now, or Err(call) when it must be confirmed first.
    pub fn pass(&self, call: Call, experimental: bool) -> Result<Call, Call> {
        if !experimental || !Self::GATED.contains(&call.action.as_str()) {
            return Ok(call);
        }
        if self.accepted.contains(call.game_id().unwrap_or_default()) {
            Ok(call.with("accept_experimental", true))
        } else {
            Err(call)
        }
    }

    pub fn accept(&mut self, call: Call) -> Call {
        self.accepted
            .insert(call.game_id().unwrap_or_default().into());
        call.with("accept_experimental", true)
    }
}

/// Whether a queued play can run: connected and no automatic check in the way.
pub fn pending_ready(snap: &Snapshot) -> bool {
    snap.connected
        && !snap
            .job_running()
            .is_some_and(|j| j.automatic && j.kind == "check_updates")
}

#[derive(Clone, Debug, PartialEq)]
pub enum Transition {
    Connected,
    SessionExpired,
    UpdateAvailable(String),
    GameStarted(String),
    GameClosed(String),
    JobDone(String),
}

pub fn changes(prev: &Snapshot, next: &Snapshot) -> Vec<Transition> {
    let mut out = Vec::new();
    if !prev.connected && next.connected {
        out.push(Transition::Connected);
    }
    if !prev.reauth_required && next.reauth_required {
        out.push(Transition::SessionExpired);
    }
    for (id, g) in &next.games {
        let Some(old) = prev.games.get(id) else {
            continue;
        };
        if !old.update_available() && g.update_available() {
            out.push(Transition::UpdateAvailable(id.clone()));
        }
        let (was, is) = (
            old.game_running || old.game_starting,
            g.game_running || g.game_starting,
        );
        if !was && is {
            out.push(Transition::GameStarted(id.clone()));
        }
        if was && !is {
            out.push(Transition::GameClosed(id.clone()));
        }
    }
    if let (Some(old), Some(job)) = (prev.job_running(), &next.job)
        && !job.running
        && job.kind == old.kind
        && job.game_id == old.game_id
    {
        out.push(Transition::JobDone(job.kind.clone()));
    }
    out
}

/// Stable identity of a finished job's error, so a dismissal sticks.
pub fn error_signature(job: &Job) -> Option<String> {
    let error = job.error.as_ref().filter(|_| !job.running)?;
    Some(format!(
        "{}:{}:{}",
        job.kind,
        job.game_id.as_deref().unwrap_or_default(),
        error.key
    ))
}

/// The request that repeats a finished job.
pub fn retry_call(job: &Job) -> Call {
    let mut call = Call::new(&job.kind, json!({}));
    if let Some(id) = &job.game_id {
        call = call.with("game_id", id.clone());
    }
    if job.kind == "update" {
        call = call.with("launch", job.launch).with("repair", job.repair);
    }
    call
}
