//! Application state and everything that talks to the engine.

use crate::{
    assets::Bitmaps,
    engine::{self, Engine, EngineError, Priority},
    i18n::{self, Lang},
    links,
    model::{self, Call, Gate, Primary, Snapshot, Sync, Transition, catalog},
    shell::instance::Request,
    views::{self, Inputs, Wizard},
};
use futures::{StreamExt, channel::mpsc};
use gpui_kit::component::input::InputEvent;
use gpui_kit::*;
use serde_json::json;
use std::{
    collections::{HashSet, VecDeque},
    sync::{Arc, Mutex},
    time::Duration,
};

actions!(ember, [OpenPalette, Dismiss]);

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

pub struct Toast {
    pub text: String,
    /// Offer to play this game; such a toast stays until closed.
    pub play: Option<String>,
    age: u32,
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
    last_call: Option<Call>,
    pub dismissed: HashSet<String>,
    /// A game to play once connected and unobstructed.
    pub pending: Option<String>,
    /// `--play`, waiting for the first snapshot and the session restore.
    start_play: Option<String>,
    restore_checked: bool,
    pub toast: Option<Toast>,
    check_queue: VecDeque<String>,
    checking: bool,
    minimized: bool,
    pub news: views::NewsStore,
    pub bitmaps: Bitmaps,
    pub inputs: Inputs,
    pub wizard: Wizard,
    pub selected: usize,
    pub category: String,
    pub shown: usize,
    pub dropdown: Option<String>,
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
    ]);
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
            last_call: None,
            dismissed: HashSet::new(),
            pending: None,
            start_play: start.play,
            restore_checked: false,
            toast: None,
            check_queue: VecDeque::new(),
            checking: false,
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
        self.error = None;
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
            self.check_queue.clear();
            self.checking = false;
        } else {
            self.error = Some(model::Msg::new(error.key()));
        }
        cx.notify();
    }

    /// Sends a user action; one at a time.
    fn send(&mut self, call: Call, window: &mut Window, cx: &mut Context<Self>) {
        if self.engine_failure.is_some() || !self.sync.begin_action() {
            return;
        }
        self.last_call = Some(call.clone());
        self.error = None;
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
                        let ok = snapshot.error.is_none();
                        this.apply(snapshot, window, cx);
                        if ok {
                            this.acknowledged(&call, cx);
                        }
                    }
                    Ok(Err(_)) => this.fail(EngineError::InvalidResponse, cx),
                    Err(error) => this.fail(error, cx),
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

    /// Repeats whatever failed.
    pub fn retry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let job = self.snap.job.as_ref().filter(|j| j.error.is_some());
        let call = match (&self.error, job) {
            (None, Some(job)) => Some(model::retry_call(job)),
            _ => self.last_call.clone(),
        };
        self.error = None;
        if let Some(call) = call {
            self.perform(call, window, cx);
        }
    }

    pub fn dismiss_error(&mut self, cx: &mut Context<Self>) {
        self.error = None;
        if let Some(signature) = self.snap.job.as_ref().and_then(model::error_signature) {
            self.dismissed.insert(signature);
        }
        for (id, game) in &self.snap.games {
            if let Some(error) = game.stop.as_ref().and_then(|s| s.error.as_ref()) {
                self.dismissed.insert(format!("stop:{id}:{}", error.key));
            }
        }
        cx.notify();
    }

    // ---- snapshots ----

    fn apply(&mut self, next: Snapshot, window: &mut Window, cx: &mut Context<Self>) {
        let first = !self.loaded;
        let prev = std::mem::replace(&mut self.snap, next);
        self.loaded = true;
        if let Some(error) = &self.snap.error {
            self.error = Some(error.clone());
        }
        // A job running again may fail again with the same text.
        if let Some(job) = self.snap.job_running() {
            let prefix = format!(
                "{}:{}:",
                job.kind,
                job.game_id.as_deref().unwrap_or_default()
            );
            self.dismissed.retain(|s| !s.starts_with(&prefix));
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
        let restoring = self
            .snap
            .job_running()
            .is_some_and(|j| j.kind == "restore_account");
        if !self.sync.busy()
            && !restoring
            && let Some(id) = self.start_play.take()
        {
            self.play(&id, window, cx);
        }
        if model::pending_ready(&self.snap) && !self.sync.busy() {
            let held = self.snap.job_running().is_some_and(|j| {
                !j.automatic && matches!(j.kind.as_str(), "restore_account" | "renew_session")
            });
            if let Some(id) = self.pending.clone().filter(|_| !held)
                && model::primary(&self.snap, &id, true, false).0 != Primary::Preparing
            {
                self.pending = None;
                self.play(&id, window, cx);
            }
        }
        if self.checking && !self.sync.busy() && self.snap.job_running().is_none() {
            match self.check_queue.pop_front() {
                Some(id) => self.game_call("check_updates", &id, window, cx),
                None => {
                    self.checking = false;
                    let available = self.snap.games.values().any(|g| g.update_available());
                    let failed = self
                        .snap
                        .job
                        .as_ref()
                        .is_some_and(|j| j.kind == "check_updates" && j.error.is_some());
                    if !failed && self.error.is_none() {
                        let key = if available {
                            "updates.updateAvailable"
                        } else {
                            "activity.allUpToDate"
                        };
                        self.say(self.lang.t(key), None, cx);
                    }
                }
            }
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
            self.say(lang.t("updates.result.cancelledResumable"), None, cx);
            return;
        }
        if job.kind == "bootstrap" {
            self.wizard.relocate = false;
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
            "prepare_dependencies" => Some(lang.tf("runtime.prepared", &[("runtime", "")])),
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
        self.page = page;
        self.overlay = None;
        self.wizard.relocate = false;
        self.dropdown = None;
        self.restore_focus(window, cx);
    }

    pub fn open(&mut self, overlay: Overlay, window: &mut Window, cx: &mut Context<Self>) {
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

    /// Escape: close whatever is on top.
    pub fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // One layer at a time: confirmation, then dropdown, then overlay.
        if self.ask.take().is_none() && self.dropdown.take().is_none() {
            if self.overlay == Some(Overlay::Login) {
                self.pending = None;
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
        self.call("login", json!({}), window, cx);
    }

    /// Play from anywhere: connects, installs or updates first as needed.
    pub fn play(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if catalog::get(id).is_none_or(|g| !g.installable) {
            return;
        }
        if !self.loaded {
            self.start_play = Some(id.into());
            return;
        }
        self.go(Page::Game(id.into()), window, cx);
        let (button, _) = model::primary(&self.snap, id, true, false);
        match button {
            Primary::Install | Primary::ContinueInstall => {
                self.open(Overlay::Wizard(id.into()), window, cx)
            }
            Primary::ConnectAndPlay => {
                self.pending = Some(id.into());
                self.login(window, cx);
            }
            Primary::Recover => self.game_call("recover_update", id, window, cx),
            Primary::Preparing => self.pending = Some(id.into()),
            Primary::Play | Primary::UpdateAndPlay => {
                if !model::pending_ready(&self.snap) || self.sync.busy() {
                    self.pending = Some(id.into());
                } else if let Some(game) = self.snap.games.get(id) {
                    let call = model::play_call(game, id);
                    self.perform(call, window, cx);
                }
            }
            _ => {}
        }
    }

    /// Checks every installed game, one job after another.
    pub fn check_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.snap.connected {
            self.login(window, cx);
            return;
        }
        self.check_queue = self
            .snap
            .games
            .iter()
            .filter(|(_, g)| g.game_installed)
            .map(|(id, _)| id.clone())
            .collect();
        self.checking = !self.check_queue.is_empty();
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
            Some(_) => self.error = Some(model::Msg::new("errors.browser.openFailed")),
            None => self.error = Some(model::Msg::new(missing)),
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
