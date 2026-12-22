//! Rules the views follow: the primary button, snapshot ordering, the
//! experimental gate, queued play and what changed between two snapshots.

use super::{GameState, Job, Msg, Snapshot};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet, VecDeque};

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
    /// Files are missing: download them again.
    Repair,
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
        return (Primary::Starting, !busy);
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
    // Unattended jobs never block: the engine gives way to the user.
    let blocking = job.is_some_and(|j| !j.automatic && (session_job(j) || j.game_id.is_none()));
    if blocking {
        return (Primary::Preparing, false);
    }
    let button = if g.recovery_needed {
        Primary::Recover
    } else if !g.game_installed && g.repairable() {
        Primary::Repair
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

/// Whether the game can also be started as installed, skipping the update the
/// primary action would do first.
pub fn offers_plain(snap: &Snapshot, id: &str, loaded: bool) -> bool {
    snap.games
        .get(id)
        .is_some_and(|g| g.game_installed && (g.update_available() || g.prepared))
        && matches!(
            primary(snap, id, loaded, false).0,
            Primary::UpdateAndPlay | Primary::ConnectAndPlay
        )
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

/// A play the user asked for that cannot be sent yet.
#[derive(Clone, Debug, PartialEq)]
pub struct Pending {
    pub id: String,
    /// Start as installed, without updating.
    pub plain: bool,
    /// The sign-in dialog was opened for it: it lives only while that is open.
    pub dialog: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Queued {
    Wait,
    Fire,
    /// Nothing will connect by itself: ask the user to sign in.
    NeedLogin,
}

/// What a queued play can do now. `covered` is any overlay other than sign-in.
pub fn queued(snap: &Snapshot, id: &str, busy: bool, covered: bool, login_open: bool) -> Queued {
    let job = snap.user_job();
    if busy || job.is_some_and(|j| matches!(j.kind.as_str(), "restore_account" | "renew_session")) {
        return Queued::Wait;
    }
    if !snap.connected {
        return if job.is_some() || login_open {
            Queued::Wait
        } else {
            Queued::NeedLogin
        };
    }
    if covered || primary(snap, id, true, false).0 == Primary::Preparing {
        Queued::Wait
    } else {
        Queued::Fire
    }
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

pub fn stop_signature(id: &str, game: &GameState) -> Option<String> {
    let stop = game.stop.as_ref().filter(|s| !s.running)?;
    Some(format!("stop:{id}:{}", stop.error.as_ref()?.key))
}

/// The failures the snapshot still carries. A dismissal is forgotten once its
/// failure is gone, so the next one of the same kind shows again.
pub fn failures(snap: &Snapshot) -> HashSet<String> {
    snap.job
        .as_ref()
        .and_then(error_signature)
        .into_iter()
        .chain(
            snap.games
                .iter()
                .filter_map(|(id, g)| stop_signature(id, g)),
        )
        .collect()
}

/// The requests sent, so a retry repeats one with its whole payload.
#[derive(Default)]
pub struct Calls(HashMap<(String, String), Call>);

impl Calls {
    fn key(kind: &str, game: Option<&str>) -> (String, String) {
        // Account and prefix jobs never carry a game.
        let game = game.filter(|_| !matches!(kind, "bootstrap" | "renew_session"));
        (kind.into(), game.unwrap_or_default().into())
    }

    pub fn record(&mut self, call: &Call) {
        self.0
            .insert(Self::key(&call.action, call.game_id()), call.clone());
    }

    pub fn get(&self, kind: &str, game: Option<&str>) -> Option<&Call> {
        self.0.get(&Self::key(kind, game))
    }
}

/// "Check for updates" over every installed game, one job after another.
#[derive(Default)]
pub struct CheckRun {
    queue: VecDeque<String>,
    pub current: Option<String>,
    pub failures: Vec<(String, Msg)>,
    /// A check ended without its result being seen.
    pub unconfirmed: bool,
}

impl CheckRun {
    pub fn new(games: impl IntoIterator<Item = String>) -> Self {
        Self {
            queue: games.into_iter().collect(),
            ..Self::default()
        }
    }

    /// The next game to check.
    pub fn next_game(&mut self) -> Option<String> {
        self.unconfirmed |= self.current.is_some();
        self.current = self.queue.pop_front();
        self.current.clone()
    }

    /// Takes the result of the current check from a finished job.
    pub fn observe(&mut self, snap: &Snapshot) {
        let Some(job) = snap
            .job
            .as_ref()
            .filter(|j| !j.running && j.kind == "check_updates" && j.game_id == self.current)
        else {
            return;
        };
        if let Some(id) = self.current.take() {
            match &job.error {
                Some(error) => self.failures.push((id, error.clone())),
                None => self.unconfirmed |= job.result_flag("cancelled"),
            }
        }
    }

    /// The engine refused to start the current check.
    pub fn rejected(&mut self, error: Msg) {
        if let Some(id) = self.current.take() {
            self.failures.push((id, error));
        }
    }
}

/// Whether the location was just prepared, which the wizard never asks again.
pub fn bootstrap_succeeded(prev: &Snapshot, next: &Snapshot) -> bool {
    prev.job_running().is_some_and(|j| j.kind == "bootstrap")
        && next.job.as_ref().is_some_and(|j| {
            j.kind == "bootstrap" && !j.running && j.error.is_none() && !j.result_flag("cancelled")
        })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Location,
    Connect,
    Install,
    Done,
}

/// The wizard step. `relocate` is an explicit wish to choose a location again,
/// `prepared` that this wizard already prepared one.
pub fn wizard_step(
    game: &GameState,
    connected: bool,
    preparing: bool,
    relocate: bool,
    prepared: bool,
) -> Step {
    let destination =
        prepared || game.fresh_destination || game.prepared || game.resumable_download.is_some();
    if preparing || relocate {
        Step::Location
    } else if game.game_installed {
        Step::Done
    } else if !destination {
        Step::Location
    } else if !connected {
        Step::Connect
    } else {
        Step::Install
    }
}
