//! Application state and everything that talks to the engine.

use crate::{
    assets::Bitmaps,
    engine::{self, Engine, EngineError, Priority},
    i18n::{self, Lang},
    links,
    model::{
        self, Call, Calls, CheckRun, Gate, Pending, Primary, Queued, Snapshot, Sync, Transition,
        catalog,
    },
    shell::instance::Request,
    views::{self, Inputs, Wizard},
};
use futures::{StreamExt, channel::mpsc};
use gpui_kit::component::input::InputEvent;
use gpui_kit::*;
use serde_json::json;
use std::{
    collections::HashSet,
    sync::{Arc, Mutex},
    time::Duration,
};

actions!(
    ember,
    [OpenPalette, Dismiss, Quit, LeaveNext, LeavePrevious]
);

/// Shared with `main`, which shuts the engine down after the window is gone.
pub type EngineSlot = Arc<Mutex<Option<Engine>>>;

#[derive(Clone, Debug, PartialEq)]
pub enum Page {
    Library,
    Game(String),
    Activity,
    Settings,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Overlay {
    Palette,
    Options(String),
    Reader(String, u64),
    Login,
    Account,
    Wizard(String),
}

/// What the error on screen came from.
#[derive(Clone, Debug, PartialEq)]
pub enum Failure {
    /// The last request, or something the app itself did.
    Action,
    /// The finished job, by signature.
    Job(String),
    /// Closing a game.
    Stop { id: String, signature: String },
}

pub struct Toast {
    pub text: String,
    /// Offer to play this game; such a toast stays until closed.
    pub play: Option<String>,
    age: u32,
}

/// The open drop-down list.
pub struct Dropdown {
    pub id: String,
    /// The choice the arrow keys or the pointer are on.
    pub at: usize,
    /// What had the focus before, to return to.
    pub button: Option<FocusHandle>,
}

pub struct Ember {
    slot: EngineSlot,
    pub engine_failure: Option<EngineError>,
    pub snap: Snapshot,
    pub loaded: bool,
    pub sync: Sync,
    pub lang: Lang,
    pub page: Page,
    pub overlay: Option<Overlay>,
    /// Where the login dialog returns to.
    after_login: Option<Overlay>,
    /// An experimental game waiting for confirmation.
    pub ask: Option<Call>,
    gate: Gate,
    pub error: Option<model::Msg>,
    /// The request `error` answers, if it answers one.
    pub error_call: Option<Call>,
    /// The game `error` is about, when its text must name it.
    pub error_game: Option<String>,
    calls: Calls,
    pub dismissed: HashSet<String>,
    /// A play to send once connected and unobstructed.
    pub pending: Option<Pending>,
    /// The sign-in dialog waits for the engine before asking for a code.
    pub login_queued: bool,
    /// `--play`, waiting for the first snapshot and the session restore.
    start_play: Option<String>,
    restore_checked: bool,
    pub toast: Option<Toast>,
    pub check: Option<CheckRun>,
    /// The last "check for updates" could not check every game.
    pub check_incomplete: bool,
    /// The game whose download the user asked to cancel.
    cancel_requested: Option<String>,
    minimized: bool,
    pub news: views::NewsStore,
    pub bitmaps: Bitmaps,
    pub inputs: Inputs,
    pub wizard: Wizard,
    pub selected: usize,
    pub category: String,
    pub shown: usize,
    pub dropdown: Option<Dropdown>,
    pub dropdown_focus: FocusHandle,
    pub dropdown_scroll: ScrollHandle,
    pub viewport: Size<Pixels>,
    pub uninstall_confirm: bool,
    pub env_editing: bool,
    pub changes_open: bool,
    /// The decoded login code.
    pub qr: Option<(String, Arc<Image>)>,
    pub focus: FocusHandle,
    pub overlay_focus: FocusHandle,
    pub ask_focus: FocusHandle,
    pub scroll: ScrollHandle,
    pub sheet_scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-k", OpenPalette, None),
        KeyBinding::new("cmd-k", OpenPalette, None),
        KeyBinding::new("escape", Dismiss, None),
        KeyBinding::new("tab", LeaveNext, Some("Choices")),
        KeyBinding::new("shift-tab", LeavePrevious, Some("Choices")),
    ]);
    if cfg!(target_os = "macos") {
        cx.bind_keys([KeyBinding::new("cmd-q", Quit, None)]);
    }
    // Closing the window shuts the engine down and quits.
    cx.on_action(|_: &Quit, cx| {
        for window in cx.windows() {
            let _ = window.update(cx, |_, window, _| window.remove_window());
        }
    });
}

impl Ember {
    pub fn new(
        slot: EngineSlot,
        start: Request,
        mut requests: Option<mpsc::UnboundedReceiver<Request>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let lang = i18n::detect("system", &i18n::environment(), None);
        let inputs = Inputs::new(lang, window, cx);
        let query = inputs.query.clone();
        let prefix = inputs.wizard_prefix.clone();
        let subscriptions =
            vec![
                cx.subscribe_in(&query, window, |this, _, event: &InputEvent, window, cx| {
                    match event {
                        InputEvent::Change => {
                            this.selected = 0;
                            cx.notify();
                        }
                        InputEvent::PressEnter { .. } => this.accept_command(window, cx),
                        _ => {}
                    }
                }),
                cx.subscribe_in(
                    &prefix,
                    window,
                    |this, _, event: &InputEvent, window, cx| {
                        if matches!(event, InputEvent::Change) {
                            this.derive_root(window, cx);
                        }
                    },
                ),
            ];
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                if this
                    .update_in(cx, |this, window, cx| this.tick(window, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        if let Some(mut receiver) = requests.take() {
            cx.spawn_in(window, async move |this, cx| {
                while let Some(request) = receiver.next().await {
                    if this
                        .update_in(cx, |this, window, cx| this.external(request, window, cx))
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .detach();
        }
        let mut app = Self {
            slot,
            engine_failure: None,
            snap: Snapshot::default(),
            loaded: false,
            sync: Sync::default(),
            lang,
            page: catalog::games()
                .iter()
                .find(|g| g.installable)
                .map_or(Page::Library, |g| Page::Game(g.id.clone())),
            overlay: None,
            after_login: None,
            ask: None,
            gate: Gate::default(),
            error: None,
            error_call: None,
            error_game: None,
            calls: Calls::default(),
            dismissed: HashSet::new(),
            pending: None,
            login_queued: false,
            start_play: start.play,
            restore_checked: false,
            toast: None,
            check: None,
            check_incomplete: false,
            cancel_requested: None,
            minimized: false,
            news: Default::default(),
            bitmaps: Default::default(),
            inputs,
            wizard: Wizard::default(),
            selected: 0,
            category: "all".into(),
            shown: 4,
            qr: None,
            dropdown: None,
            dropdown_focus: cx.focus_handle(),
            dropdown_scroll: ScrollHandle::new(),
            viewport: window.viewport_size(),
            uninstall_confirm: false,
            env_editing: false,
            changes_open: false,
            focus: cx.focus_handle(),
            overlay_focus: cx.focus_handle(),
            ask_focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            sheet_scroll: ScrollHandle::new(),
            _subscriptions: subscriptions,
        };
        app.focus.focus(window, cx);
        app.start_engine(window, cx);
        app
    }

    // ---- engine ----

    pub fn start_engine(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (executable, helper) = engine::discover();
        self.engine_failure = None;
        self.sync = Sync::default();
        self.restore_checked = false;
        self.loaded = false;
        self.clear_error();
        self.calls = Calls::default();
        let started = Engine::spawn(&executable, &helper);
        let previous = {
            let mut slot = self.slot.lock().unwrap();
            match started {
                Ok(engine) => slot.replace(engine),
                Err(_) => {
                    self.engine_failure = Some(EngineError::Dead);
                    slot.take()
                }
            }
        };
        // Its shutdown may wait; never on the UI thread.
        cx.background_executor()
            .spawn(async move { drop(previous) })
            .detach();
        self.observe("state", window, cx);
        cx.notify();
    }

    pub fn request(
        &self,
        priority: Priority,
        action: &str,
        payload: serde_json::Value,
    ) -> Option<futures::channel::oneshot::Receiver<engine::Reply>> {
        self.slot
            .lock()
            .unwrap()
            .as_ref()
            .map(|e| e.request(priority, action, payload))
    }

    fn observe(&mut self, action: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        if self.engine_failure.is_some() {
            return;
        }
        let Some(revision) = self.sync.begin_poll() else {
            return;
        };
        let Some(reply) = self.request(Priority::Poll, action, json!(null)) else {
            return;
        };
        cx.spawn_in(window, async move |this, cx| {
            let reply = reply.await.unwrap_or(Err(EngineError::Dead));
            let _ = this.update_in(cx, |this, window, cx| {
                let current = this.sync.end_poll(revision);
                match reply.map(serde_json::from_value::<Snapshot>) {
                    Ok(Ok(snapshot)) if current => this.apply(snapshot, window, cx),
                    Ok(Ok(_)) => {}
                    Ok(Err(_)) => this.fail(EngineError::InvalidResponse, cx),
                    Err(error) => this.fail(error, cx),
                }
            });
        })
        .detach();
    }

    fn fail(&mut self, error: EngineError, cx: &mut Context<Self>) {
        if error == EngineError::Dead {
            self.engine_failure = Some(error);
            self.pending = None;
            self.login_queued = false;
            self.check = None;
        } else {
            self.show_error(model::Msg::new(error.key()));
        }
        cx.notify();
    }

    /// Shows an error that no request can be repeated for.
    pub fn show_error(&mut self, error: model::Msg) {
        self.clear_error();
        self.error = Some(error);
    }

    fn clear_error(&mut self) {
        self.error = None;
        self.error_call = None;
        self.error_game = None;
    }

    /// Sends a user action; one at a time.
    fn send(&mut self, call: Call, window: &mut Window, cx: &mut Context<Self>) {
        if self.engine_failure.is_some() || !self.sync.begin_action() {
            return;
        }
        match call.action.as_str() {
            "logout" => {
                self.pending = None;
                self.login_queued = false;
                self.check = None;
            }
            "cancel_download" => self.cancel_requested = call.game_id().map(String::from),
            _ => self.calls.record(&call),
        }
        self.clear_error();
        let Some(reply) = self.request(Priority::User, &call.action, call.payload.clone()) else {
            self.sync.end_action();
            return;
        };
        cx.spawn_in(window, async move |this, cx| {
            let reply = reply.await.unwrap_or(Err(EngineError::Dead));
            let _ = this.update_in(cx, |this, window, cx| {
                this.sync.end_action();
                match reply.map(serde_json::from_value::<Snapshot>) {
                    Ok(Ok(snapshot)) => {
                        let refused = snapshot.error.clone();
                        if let Some(error) = &refused
                            && call.action == "check_updates"
                            && let Some(run) = &mut this.check
                            && run.current.as_deref() == call.game_id()
                        {
                            run.rejected(error.clone());
                        }
                        let ok = refused.is_none();
                        this.apply(snapshot, window, cx);
                        if ok {
                            this.acknowledged(&call, cx);
                        } else if this.error == refused {
                            this.error_call = Some(call);
                        }
                    }
                    Ok(Err(_)) => this.fail(EngineError::InvalidResponse, cx),
                    Err(error) => {
                        this.fail(error, cx);
                        this.error_call = Some(call);
                    }
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn acknowledged(&mut self, call: &Call, cx: &mut Context<Self>) {
        if matches!(call.action.as_str(), "settings" | "new_installation") {
            self.wizard.relocate = false;
            self.say(self.lang.t("settings.saved"), None, cx);
        }
    }

    /// Sends a call, asking first when it starts an experimental game.
    pub fn perform(&mut self, call: Call, window: &mut Window, cx: &mut Context<Self>) {
        let experimental = call
            .game_id()
            .and_then(catalog::get)
            .is_some_and(|g| g.experimental);
        match self.gate.pass(call, experimental) {
            Ok(call) => self.send(call, window, cx),
            Err(call) => {
                self.ask = Some(call);
                self.ask_focus.focus(window, cx);
                cx.notify();
            }
        }
    }

    pub fn confirm_experimental(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(call) = self.ask.take() {
            let call = self.gate.accept(call);
            self.restore_focus(window, cx);
            self.send(call, window, cx);
        }
    }

    pub fn call(
        &mut self,
        action: &str,
        payload: serde_json::Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.perform(Call::new(action, payload), window, cx);
    }

    pub fn game_call(
        &mut self,
        action: &str,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.perform(Call::game(action, id), window, cx);
    }

    /// The error to show, the game it is about and where it came from.
    pub fn current_error(&self) -> Option<(model::Msg, Option<String>, Failure)> {
        if let Some(error) = &self.error {
            let game = self.error_call.as_ref().and_then(Call::game_id);
            return Some((error.clone(), game.map(String::from), Failure::Action));
        }
        // A failed session restore is a notice, not an error; checks of a running
        // "check for updates" are summed up when it ends.
        if let Some(job) = self.snap.job.as_ref().filter(|j| {
            !j.automatic
                && j.kind != "restore_account"
                && !(j.kind == "check_updates" && self.check.is_some())
        }) && let Some(signature) = model::error_signature(job)
            && !self.dismissed.contains(&signature)
        {
            return job
                .error
                .clone()
                .map(|e| (e, job.game_id.clone(), Failure::Job(signature)));
        }
        self.snap.games.iter().find_map(|(id, game)| {
            let signature = model::stop_signature(id, game)?;
            let error = game.stop.as_ref()?.error.clone()?;
            (!self.dismissed.contains(&signature)).then(|| {
                let source = Failure::Stop {
                    id: id.clone(),
                    signature,
                };
                (error, Some(id.clone()), source)
            })
        })
    }

    /// The request that would repeat what failed, when it is known.
    pub fn retry_target(&self) -> Option<Call> {
        match self.current_error()?.2 {
            Failure::Action => self.error_call.clone(),
            Failure::Job(_) => {
                let job = self.snap.job.as_ref()?;
                self.calls.get(&job.kind, job.game_id.as_deref()).cloned()
            }
            Failure::Stop { id, .. } => {
                let kind = &self.snap.games.get(&id)?.stop.as_ref()?.kind;
                let kind = if kind.is_empty() { "stop_game" } else { kind };
                Some(Call::game(kind, &id))
            }
        }
    }

    /// Repeats whatever failed. An uninstall is only asked about again.
    pub fn retry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(call) = self.retry_target() else {
            return;
        };
        if call.action == "uninstall"
            && let Some(id) = call.game_id().map(String::from)
        {
            self.dismiss_error(cx);
            self.open(Overlay::Options(id), window, cx);
            self.uninstall_confirm = true;
            self.sheet_scroll.scroll_to_bottom();
            return;
        }
        self.clear_error();
        self.perform(call, window, cx);
    }

    /// Dismisses the error on screen, and only that one.
    pub fn dismiss_error(&mut self, cx: &mut Context<Self>) {
        match self.current_error().map(|e| e.2) {
            Some(Failure::Action) => self.clear_error(),
            Some(Failure::Job(signature) | Failure::Stop { signature, .. }) => {
                self.dismissed.insert(signature);
            }
            None => {}
        }
        cx.notify();
    }

    // ---- snapshots ----

    fn apply(&mut self, next: Snapshot, window: &mut Window, cx: &mut Context<Self>) {
        let first = !self.loaded;
        let prev = std::mem::replace(&mut self.snap, next);
        self.loaded = true;
        if let Some(error) = self.snap.error.clone() {
            self.show_error(error);
        }
        let present = model::failures(&self.snap);
        self.dismissed.retain(|s| present.contains(s));
        if let Some(run) = &mut self.check {
            run.observe(&self.snap);
        }
        if model::bootstrap_succeeded(&prev, &self.snap) {
            self.wizard.prepared = true;
            self.wizard.relocate = false;
        }
        self.relanguage(window, cx);
        if !first {
            for change in model::changes(&prev, &self.snap) {
                self.react(change, window, cx);
            }
        }
        if !self.restore_checked {
            self.restore_checked = true;
            if self.snap.remember_session && !self.snap.connected {
                self.call("restore_session", json!({}), window, cx);
            }
        }
        self.advance(window, cx);
        cx.notify();
    }

    /// Queued work that waits for the engine to be free.
    fn advance(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.login_queued && self.overlay == Some(Overlay::Login) {
            self.request_login(window, cx);
        }
        if !self.sync.busy()
            && let Some(id) = self.start_play.take()
        {
            self.play(&id, window, cx);
        }
        self.advance_pending(window, cx);
        self.advance_check(window, cx);
    }

    fn advance_pending(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pending) = self.pending.clone() else {
            return;
        };
        let login_open = self.overlay == Some(Overlay::Login);
        let covered = self.ask.is_some() || (self.overlay.is_some() && !login_open);
        match model::queued(
            &self.snap,
            &pending.id,
            self.sync.busy(),
            covered,
            login_open,
        ) {
            Queued::Wait => {}
            Queued::Fire => {
                // Taken first: it runs once.
                self.pending = None;
                if pending.plain {
                    self.play_plain(&pending.id, window, cx);
                } else {
                    self.play(&pending.id, window, cx);
                }
            }
            Queued::NeedLogin => {
                if pending.dialog || covered {
                    self.pending = None;
                } else {
                    self.pending = Some(Pending {
                        dialog: true,
                        ..pending
                    });
                    self.login(window, cx);
                }
            }
        }
    }

    fn advance_check(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sync.busy() || self.snap.user_job().is_some() {
            return;
        }
        let Some(run) = &mut self.check else {
            return;
        };
        if let Some(id) = run.next_game() {
            self.game_call("check_updates", &id, window, cx);
        } else if let Some(run) = self.check.take() {
            self.check_done(run, cx);
        }
    }

    /// Only says all is up to date when every check succeeded.
    fn check_done(&mut self, run: CheckRun, cx: &mut Context<Self>) {
        self.check_incomplete = !run.failures.is_empty() || run.unconfirmed;
        if let Some((id, error)) = run.failures.first() {
            // The summary stands for the last check's own banner.
            self.dismissed.extend(
                model::failures(&self.snap)
                    .into_iter()
                    .filter(|s| s.starts_with("check_updates:")),
            );
            self.show_error(error.clone());
            self.error_game = Some(self.title(id));
            self.error_call = Some(Call::game("check_updates", id));
        } else if !run.unconfirmed {
            let available = self.snap.games.values().any(|g| g.update_available());
            let key = if available {
                "updates.updateAvailable"
            } else {
                "activity.allUpToDate"
            };
            self.say(self.lang.t(key), None, cx);
        }
    }

    fn relanguage(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let lang = i18n::detect(
            &self.snap.preferences.language,
            &i18n::environment(),
            self.snap.system_language.as_deref(),
        );
        if lang != self.lang {
            self.lang = lang;
            self.inputs.relabel(lang, window, cx);
        }
    }

    fn title(&self, id: &str) -> String {
        catalog::get(id).map_or_else(|| id.into(), |g| g.title.clone())
    }

    fn react(&mut self, change: Transition, window: &mut Window, cx: &mut Context<Self>) {
        match change {
            Transition::Connected => {
                if self.overlay == Some(Overlay::Login) {
                    self.overlay = self.after_login.take();
                    self.restore_focus(window, cx);
                    self.say(self.lang.t("account.connectedStatus"), None, cx);
                }
            }
            Transition::SessionExpired => {
                self.notify_user("session", self.lang.t("auth.reconnectTitle"), window, cx)
            }
            Transition::UpdateAvailable(id) => {
                let text = self
                    .lang
                    .tf("notify.updateAvailable", &[("game", &self.title(&id))]);
                self.notify_user("update", text, window, cx);
            }
            Transition::GameStarted(_) => {
                if self.snap.preferences.minimize_on_play {
                    self.minimized = true;
                    window.minimize_window();
                }
            }
            Transition::GameClosed(_) => {
                if self.minimized && !self.snap.any_active() {
                    self.minimized = false;
                    window.activate_window();
                }
            }
            Transition::JobDone(_) => self.job_done(window, cx),
        }
    }

    fn job_done(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(job) = self.snap.job.clone() else {
            return;
        };
        if job.error.is_some() {
            return;
        }
        let id = job.game_id.clone().unwrap_or_default();
        let game = self.title(&id);
        let lang = self.lang;
        if job.result_flag("cancelled") {
            // A download the engine set aside for something else is not news.
            if self.cancel_requested.take() == job.game_id {
                self.say(lang.t("updates.result.cancelledResumable"), None, cx);
            }
            return;
        }
        let mut play = None;
        let mut notify = None;
        let text = match job.kind.as_str() {
            "update" if job.repair && job.result_number("repaired_files").unwrap_or(0) == 0 => {
                Some(lang.t("activity.verifiedClean"))
            }
            "update" if job.result_flag("launched") => None,
            "update" if job.repair => {
                let files = job.result_number("repaired_files").unwrap_or(0).to_string();
                Some(lang.tf("activity.repaired", &[("files", &files)]))
            }
            "update" | "apply_update" => {
                let ready = lang.tf("notify.ready", &[("game", &game)]);
                play = Some(id.clone());
                notify = Some(ready.clone());
                Some(ready)
            }
            "prepare" => {
                let text = lang.tf("notify.downloaded", &[("game", &game)]);
                notify = Some(text.clone());
                (!job.automatic).then_some(text)
            }
            "recover_update" => Some(lang.t("updates.result.recovered")),
            "verify" => {
                let matching = job.result_number("matching").unwrap_or(0).to_string();
                let files = job.result_number("files").unwrap_or(0).to_string();
                Some(lang.tf(
                    "updates.verifyResult",
                    &[("matching", &matching), ("files", &files)],
                ))
            }
            "prepare_dependencies" => {
                let runtime = job
                    .result
                    .as_ref()
                    .and_then(|r| r["runtime_version"].as_str())
                    .map(|v| format!(" · WebView2 {v}"))
                    .unwrap_or_default();
                Some(lang.tf("runtime.prepared", &[("runtime", &runtime)]))
            }
            "uninstall" => Some(lang.t("uninstall.result.done")),
            "renew_session" => Some(lang.t("settings.renewed")),
            "bootstrap" => Some(lang.t("install.locationPreparedShort")),
            _ => None,
        };
        if let Some(text) = notify {
            self.notify_user("download", text, window, cx);
        }
        if let Some(text) = text {
            self.say(text, play, cx);
        }
    }

    fn notify_user(&self, tag: &str, body: String, window: &Window, cx: &mut Context<Self>) {
        if !self.snap.preferences.notifications || window.is_window_active() {
            return;
        }
        cx.show_system_notification(SystemNotification {
            tag: format!("ember-{tag}").into(),
            title: "Ember Launcher".into(),
            body: body.into(),
            actions: Vec::new(),
        });
    }

    pub fn say(&mut self, text: String, play: Option<String>, cx: &mut Context<Self>) {
        self.toast = Some(Toast { text, play, age: 0 });
        cx.notify();
    }

    fn tick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(toast) = &mut self.toast {
            toast.age += 1;
            if toast.age > 6 && toast.play.is_none() {
                self.toast = None;
                cx.notify();
            }
        }
        if self.engine_failure.is_some() {
            return;
        }
        self.observe("poll", window, cx);
        self.fetch_news(window, cx);
    }

    // ---- navigation ----

    pub fn go(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        if self.page != page {
            self.category = "all".into();
            self.shown = 4;
            self.scroll.set_offset(point(px(0.), px(0.)));
        }
        // A queued play does not survive walking away from it.
        let target = self.pending.as_ref().map(|p| Page::Game(p.id.clone()));
        if self.overlay == Some(Overlay::Login) || target.is_some_and(|t| t != page) {
            self.pending = None;
        }
        self.start_play = None;
        self.login_queued = false;
        self.page = page;
        self.overlay = None;
        self.wizard.relocate = false;
        self.dropdown = None;
        self.restore_focus(window, cx);
    }

    pub fn open(&mut self, overlay: Overlay, window: &mut Window, cx: &mut Context<Self>) {
        if self.overlay == Some(Overlay::Login) && overlay != Overlay::Login {
            self.pending = None;
            self.login_queued = false;
        }
        self.dropdown = None;
        self.uninstall_confirm = false;
        self.env_editing = false;
        self.sheet_scroll.set_offset(point(px(0.), px(0.)));
        match &overlay {
            Overlay::Palette => {
                self.selected = 0;
                self.inputs.query.update(cx, |q, cx| {
                    q.set_value("", window, cx);
                    q.focus(window, cx);
                });
            }
            Overlay::Options(id) => self.load_options(id, window, cx),
            Overlay::Wizard(id) => self.open_wizard(id, window, cx),
            Overlay::Reader(game, article) => self.open_article(game, *article, window, cx),
            _ => {}
        }
        if overlay != Overlay::Palette {
            self.overlay_focus.focus(window, cx);
        }
        self.overlay = Some(overlay);
        cx.notify();
    }

    pub fn restore_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.overlay.is_some() {
            self.overlay_focus.focus(window, cx);
        } else {
            self.focus.focus(window, cx);
        }
        cx.notify();
    }

    /// Closes the open list and gives the focus back to its button.
    pub fn close_dropdown(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(dropdown) = self.dropdown.take() else {
            return false;
        };
        match dropdown.button {
            Some(button) => button.focus(window, cx),
            None => self.restore_focus(window, cx),
        }
        cx.notify();
        true
    }

    /// Escape: close whatever is on top.
    pub fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // One layer at a time: confirmation, then dropdown, then overlay.
        if self.ask.take().is_none() {
            if self.close_dropdown(window, cx) {
                return;
            }
            if self.overlay == Some(Overlay::Login) {
                self.pending = None;
                self.login_queued = false;
                self.overlay = self.after_login.take();
            } else {
                self.overlay = None;
                self.wizard.relocate = false;
            }
        }
        self.restore_focus(window, cx);
    }

    /// Opens the QR dialog and asks for a code.
    pub fn login(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.overlay != Some(Overlay::Login) {
            self.after_login = self
                .overlay
                .take()
                .filter(|o| matches!(o, Overlay::Wizard(_)));
        }
        self.open(Overlay::Login, window, cx);
        self.clear_error();
        self.request_login(window, cx);
    }

    /// Asks for a code now, or once the engine can take the request. While a
    /// game runs it cannot, and the dialog says why.
    fn request_login(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.login_queued = false;
        if self.snap.any_active() {
            cx.notify();
        } else if self.sync.busy() || self.snap.user_job().is_some() {
            self.login_queued = true;
            cx.notify();
        } else {
            self.call("login", json!({}), window, cx);
        }
    }

    fn queue(&mut self, id: &str, plain: bool, dialog: bool) {
        self.pending = Some(Pending {
            id: id.into(),
            plain,
            dialog,
        });
    }

    /// Play from anywhere: connects, installs, repairs or updates first as needed.
    pub fn play(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if catalog::get(id).is_none_or(|g| !g.installable) {
            return;
        }
        if !self.loaded {
            self.start_play = Some(id.into());
            return;
        }
        self.pending = None;
        self.go(Page::Game(id.into()), window, cx);
        let (button, _) = model::primary(&self.snap, id, true, false);
        match button {
            Primary::Install | Primary::ContinueInstall => {
                self.open(Overlay::Wizard(id.into()), window, cx)
            }
            Primary::ConnectAndPlay => {
                self.queue(id, false, true);
                self.login(window, cx);
            }
            Primary::Recover => self.game_call("recover_update", id, window, cx),
            Primary::Preparing => self.queue(id, false, false),
            Primary::Repair if !self.snap.connected => {
                self.queue(id, false, true);
                self.login(window, cx);
            }
            Primary::Repair | Primary::Play | Primary::UpdateAndPlay => {
                if self.sync.busy() {
                    self.queue(id, false, false);
                } else if let Some(game) = self.snap.games.get(id) {
                    let call = if button == Primary::Repair {
                        Call::game("update", id)
                            .with("launch", false)
                            .with("repair", true)
                    } else {
                        model::play_call(game, id)
                    };
                    self.perform(call, window, cx);
                }
            }
            _ => {}
        }
    }

    /// Starts the installed game, leaving any update for later.
    pub fn play_plain(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.pending = None;
        self.go(Page::Game(id.into()), window, cx);
        let (button, _) = model::primary(&self.snap, id, true, false);
        if button == Primary::Preparing || self.sync.busy() {
            self.queue(id, true, false);
        } else if !self.snap.connected {
            self.queue(id, true, true);
            self.login(window, cx);
        } else {
            self.game_call("launch", id, window, cx);
        }
    }

    /// The typed or chosen prefix implies its standard Smilegate folder.
    pub fn derive_root(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let prefix = self
            .inputs
            .wizard_prefix
            .read(cx)
            .value()
            .trim()
            .to_string();
        let root = if prefix.is_empty() {
            String::new()
        } else {
            format!("{}/drive_c/Smilegate", prefix.trim_end_matches('/'))
        };
        self.inputs
            .wizard_root
            .update(cx, |s, cx| s.set_value(root, window, cx));
    }

    /// Checks every installed game, one job after another.
    pub fn check_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.snap.connected {
            self.login(window, cx);
            return;
        }
        let installed = self
            .snap
            .games
            .iter()
            .filter(|(_, g)| g.game_installed)
            .map(|(id, _)| id.clone());
        self.check = Some(CheckRun::new(installed));
        self.check_incomplete = false;
        self.advance(window, cx);
    }

    /// Opens a game's official terms page.
    pub fn open_terms(&mut self, id: &str, cx: &mut Context<Self>) {
        let url = catalog::get(id).and_then(links::terms_link);
        self.open_link(url, "errors.games.termsUnavailable", cx);
    }

    pub fn open_link(&mut self, url: Option<&str>, missing: &str, cx: &mut Context<Self>) {
        match url {
            Some(url) if links::open_external(url).is_ok() => {}
            Some(_) => self.show_error(model::Msg::new("errors.browser.openFailed")),
            None => self.show_error(model::Msg::new(missing)),
        }
        cx.notify();
    }

    fn external(&mut self, request: Request, window: &mut Window, cx: &mut Context<Self>) {
        self.minimized = false;
        window.activate_window();
        cx.activate(true);
        if let Some(id) = request.play {
            if self.loaded {
                self.play(&id, window, cx);
            } else {
                self.start_play = Some(id);
            }
        }
    }
}
