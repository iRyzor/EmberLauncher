//! The window: sidebar, page, banners, overlays and toast.

mod activity;
mod game;
mod install;
mod login;
mod news;
mod palette;
mod settings;
pub mod widgets;

pub use install::Wizard;
pub use news::NewsStore;

use crate::{
    app::{
        Dismiss, Dropdown, Ember, Failure, LeaveNext, LeavePrevious, OpenPalette, Overlay, Page,
    },
    assets::Source,
    i18n::Lang,
    model::{catalog, offers_plain},
};
use gpui_kit::component::input::{InputState, TextareaState};
use gpui_kit::component::switch::Switch;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::time::Duration;
use widgets::*;

/// A click handler on the app; the click never reaches what is underneath.
pub fn on(
    cx: &mut Context<Ember>,
    handler: impl Fn(&mut Ember, &mut Window, &mut Context<Ember>) + 'static,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    cx.listener(move |this, _, window, cx| {
        cx.stop_propagation();
        handler(this, window, cx);
    })
}

/// Every text input, created once.
pub struct Inputs {
    pub query: Entity<InputState>,
    pub location: Entity<InputState>,
    pub wizard_root: Entity<InputState>,
    pub wizard_prefix: Entity<InputState>,
    pub wizard_runner: Entity<InputState>,
    pub wizard_env: Entity<TextareaState>,
    pub root: Entity<InputState>,
    pub prefix: Entity<InputState>,
    pub runner: Entity<InputState>,
    pub env: Entity<TextareaState>,
    pub option_env: Entity<TextareaState>,
    /// The engine values last copied into the settings fields.
    synced: [Option<String>; 4],
}

impl Inputs {
    pub fn new(lang: Lang, window: &mut Window, cx: &mut Context<Ember>) -> Self {
        let line =
            |window: &mut Window, cx: &mut Context<Ember>| cx.new(|cx| InputState::new(window, cx));
        let area = |window: &mut Window, cx: &mut Context<Ember>| {
            cx.new(|cx| TextareaState::new(window, cx).rows(3))
        };
        let mut inputs = Self {
            query: line(window, cx),
            location: line(window, cx),
            wizard_root: line(window, cx),
            wizard_prefix: line(window, cx),
            wizard_runner: line(window, cx),
            wizard_env: area(window, cx),
            root: line(window, cx),
            prefix: line(window, cx),
            runner: line(window, cx),
            env: area(window, cx),
            option_env: area(window, cx),
            synced: Default::default(),
        };
        inputs.relabel(lang, window, cx);
        inputs
    }

    pub fn relabel(&mut self, lang: Lang, window: &mut Window, cx: &mut Context<Ember>) {
        self.query.update(cx, |s, cx| {
            s.set_placeholder(lang.t("palette.placeholder"), window, cx)
        });
        for area in [&self.wizard_env, &self.env, &self.option_env] {
            area.update(cx, |s, cx| {
                s.set_placeholder("__GLX_VENDOR_LIBRARY_NAME=mesa", window, cx)
            });
        }
    }

    /// Follows the engine's general settings without overwriting edits in progress.
    pub fn sync(&mut self, values: [String; 4], window: &mut Window, cx: &mut Context<Ember>) {
        let [root, runner, env, prefix] = values;
        for (index, value) in [(0, root), (1, runner), (3, prefix)] {
            if self.synced[index].as_deref() != Some(value.as_str()) {
                let input = match index {
                    0 => &self.root,
                    1 => &self.runner,
                    _ => &self.prefix,
                };
                input.update(cx, |s, cx| s.set_value(value.clone(), window, cx));
                self.synced[index] = Some(value);
            }
        }
        if self.synced[2].as_deref() != Some(env.as_str()) {
            self.env
                .update(cx, |s, cx| s.set_value(env.clone(), window, cx));
            self.synced[2] = Some(env);
        }
    }
}

/// A drop-down whose list floats over the page.
pub struct Select {
    pub id: String,
    pub label: String,
    pub choices: Vec<(String, String)>,
    pub selected: String,
    pub width: f32,
}

/// Widest useful game page; beyond it the margins grow.
const GAME_WIDTH: f32 = 2080.;

impl Ember {
    pub fn select(
        &self,
        select: Select,
        choose: impl Fn(&mut Ember, String, &mut Window, &mut Context<Ember>) + Clone + 'static,
        cx: &mut Context<Self>,
    ) -> Div {
        const HEIGHT: f32 = 40.;
        let at = self
            .dropdown
            .as_ref()
            .filter(|d| d.id == select.id)
            .map(|d| d.at);
        let now = select
            .choices
            .iter()
            .position(|(v, _)| *v == select.selected);
        let current = now.map_or_else(
            || self.lang.t("common.select"),
            |i| select.choices[i].1.clone(),
        );
        let id = select.id.clone();
        let button = press(
            SharedString::from(select.id.clone()),
            format!("{}: {current}", select.label),
        )
        .aria_expanded(at.is_some())
        .size_full()
        .px(px(13.))
        .rounded(px(9.))
        .bg(rgb(BG))
        .border_1()
        .border_color(rgb(if at.is_some() { 0x7f9150 } else { 0x383b43 }))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .child(txt(current, 13., TXT).min_w_0().truncate())
        .child(ic("chevron-down", 16., SUB))
        .on_click(on(cx, move |this, window, cx| {
            let at = now.unwrap_or(0);
            this.dropdown = Some(Dropdown {
                id: id.clone(),
                at,
                button: window.focused(cx),
            });
            this.dropdown_scroll.scroll_to_item(at);
            this.dropdown_focus.focus(window, cx);
            cx.notify();
        }));
        div()
            .relative()
            .w(px(select.width))
            .h(px(HEIGHT))
            .flex_none()
            .child(button)
            .children(at.map(|at| self.select_list(select, HEIGHT, at, choose, cx)))
    }

    /// The open list: over everything, under its button or above it when there
    /// is no room below. What is behind gets no clicks or scrolling meanwhile.
    fn select_list(
        &self,
        select: Select,
        height: f32,
        at: usize,
        choose: impl Fn(&mut Ember, String, &mut Window, &mut Context<Ember>) + Clone + 'static,
        cx: &mut Context<Self>,
    ) -> Div {
        let pick =
            move |this: &mut Ember, value: String, window: &mut Window, cx: &mut Context<Ember>| {
                this.close_dropdown(window, cx);
                choose(this, value, window, cx);
            };
        let values: Vec<String> = select.choices.iter().map(|(v, _)| v.clone()).collect();
        let rows: Vec<_> = select
            .choices
            .into_iter()
            .enumerate()
            .map(|(i, (value, label))| {
                let pick = pick.clone();
                let selected = value == select.selected;
                div()
                    .id(("choice", i))
                    .role(Role::ListBoxOption)
                    .aria_label(label.clone())
                    .aria_selected(selected)
                    .cursor_pointer()
                    .px(px(9.))
                    .py(px(7.))
                    .rounded(px(7.))
                    .flex_none()
                    .when(selected, |s| s.bg(rgb(OLIVE)))
                    .when(i == at, |s| {
                        s.bg(rgb(if selected { 0x323a2a } else { 0x232529 }))
                    })
                    .child(txt(label, 13., if selected { LIME } else { TXT }))
                    .on_mouse_move(cx.listener(move |this, _, _, cx| {
                        if let Some(open) = this.dropdown.as_mut().filter(|d| d.at != i) {
                            open.at = i;
                            cx.notify();
                        }
                    }))
                    .on_click(on(cx, move |this, window, cx| {
                        pick(this, value.clone(), window, cx)
                    }))
            })
            .collect();
        let list = div()
            .id("choices")
            .role(Role::ListBox)
            .aria_label(select.label)
            .track_focus(&self.dropdown_focus)
            .key_context("Choices")
            // Tab goes on from the button, not from the list.
            .on_action(cx.listener(|this, _: &LeaveNext, window, cx| {
                this.close_dropdown(window, cx);
                window.focus_next(cx);
            }))
            .on_action(cx.listener(|this, _: &LeavePrevious, window, cx| {
                this.close_dropdown(window, cx);
                window.focus_prev(cx);
            }))
            .occlude()
            .w(px(select.width))
            .max_h(px(220.))
            .overflow_y_scroll()
            .track_scroll(&self.dropdown_scroll)
            .rounded(px(9.))
            .bg(rgb(BG))
            .border_1()
            .border_color(rgb(0x383b43))
            .shadow_lg()
            .p(px(4.))
            .flex()
            .flex_col()
            .children(rows)
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                let last = values.len().saturating_sub(1);
                let to = match event.keystroke.key.as_str() {
                    "down" => (at + 1).min(last),
                    "up" => at.saturating_sub(1),
                    "home" => 0,
                    "end" => last,
                    "enter" | "space" => {
                        cx.stop_propagation();
                        if let Some(value) = values.get(at) {
                            pick(this, value.clone(), window, cx);
                        }
                        return;
                    }
                    _ => return,
                };
                cx.stop_propagation();
                if let Some(open) = &mut this.dropdown {
                    open.at = to;
                }
                this.dropdown_scroll.scroll_to_item(to);
                cx.notify();
            }));
        let behind = div()
            .id("choices-behind")
            .occlude()
            .w(self.viewport.width)
            .h(self.viewport.height)
            .on_any_mouse_down(cx.listener(|this, _, window, cx| {
                // Only this list closes, not the panel it is in.
                window.prevent_default();
                cx.stop_propagation();
                this.close_dropdown(window, cx);
            }));
        let button = Bounds::new(Point::default(), size(px(select.width), px(height)));
        div()
            .absolute()
            .top_0()
            .left_0()
            .child(deferred(anchored().position(Point::default()).child(behind)).with_priority(1))
            .child(
                deferred(
                    anchored()
                        .position_mode(AnchoredPositionMode::Local)
                        .attach(button, Anchor::BottomLeft)
                        .offset(point(px(0.), px(4.)))
                        .snap_to_window_with_margin(px(8.))
                        .child(list),
                )
                .with_priority(2),
            )
    }

    pub fn switch(
        &self,
        id: &'static str,
        label: String,
        checked: bool,
        change: impl Fn(&mut Ember, bool, &mut Window, &mut Context<Ember>) + 'static,
        cx: &mut Context<Self>,
    ) -> Switch {
        Switch::new(id)
            .checked(checked)
            .color(rgb(LIME))
            .accessibility_label(label)
            .tab_index(0)
            .on_click(
                cx.listener(move |this, value: &bool, window, cx| change(this, *value, window, cx)),
            )
    }

    /// Why the engine would refuse a change now: it is busy, or `running` games
    /// are in the way, which `key` explains.
    pub fn refusal(&self, running: bool, key: &str) -> Option<String> {
        if self.sync.busy() || self.snap.user_job().is_some() {
            Some(self.lang.t("errors.engine.waitForOperation"))
        } else {
            running.then(|| self.lang.t(key))
        }
    }

    /// The game's art filling a box of the given size.
    pub fn art(
        &mut self,
        id: &str,
        size: (f32, f32),
        anchor: u8,
        radius: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match catalog::get(id).and_then(|g| g.artwork.clone()) {
            Some(name) => self.bitmap(Source::Art(name), size, anchor, radius, cx),
            None => gradient(radius).into_any_element(),
        }
    }

    pub fn bitmap(
        &mut self,
        source: Source,
        size: (f32, f32),
        anchor: u8,
        radius: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match self
            .bitmaps
            .get(source, size, anchor, cx, |this| &mut this.bitmaps)
        {
            Some(image) => fill_box(image, |i| i.rounded(px(radius))).into_any_element(),
            None => gradient(radius).into_any_element(),
        }
    }

    /// The faded title that stands in for missing key art.
    pub fn wordmark(&self, id: &str, width: f32, size: f32) -> Option<Div> {
        let game = catalog::get(id).filter(|g| g.artwork.is_none())?;
        let longest = game
            .hero
            .iter()
            .map(|w| w.chars().count())
            .max()
            .unwrap_or(1);
        let size = size.min(width / (longest.max(1) as f32 * 0.72));
        Some(
            div().flex().flex_col().children(
                game.hero
                    .iter()
                    .map(|line| disp(line.clone(), size, FontWeight::EXTRA_BOLD)),
            ),
        )
    }

    // ---- sidebar ----

    fn nav(
        &self,
        id: &'static str,
        icon: &str,
        label: String,
        page: Page,
        badge: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let active = self.page == page;
        press(id, label.clone())
            .h(px(40.))
            .flex_none()
            .px(px(12.))
            .rounded(px(9.))
            .flex()
            .items_center()
            .gap(px(12.))
            .when(active, |s| s.bg(rgb(OLIVE)))
            .when(!active, |s| s.hover(|s| s.bg(rgb(0x202125))))
            .child(ic(icon, 18., if active { LIME } else { SUB }))
            .child(strong(label, 14., if active { LIME } else { 0xb9bbc2 }).flex_1())
            .when(badge, |s| {
                s.child(div().size(px(8.)).rounded_full().bg(rgb(LIME)))
            })
            .on_click(on(cx, move |this, window, cx| {
                this.go(page.clone(), window, cx)
            }))
    }

    /// The short state line of a game in the sidebar and library.
    pub fn note(&self, id: &str) -> (String, u32) {
        let lang = self.lang;
        // Without an engine the last known state is not worth repeating.
        if self.engine_failure.is_some() {
            return (String::new(), DIM);
        }
        let Some(game) = self.snap.games.get(id) else {
            let key = if catalog::get(id).is_some_and(|g| g.installable) && !self.loaded {
                "common.loading"
            } else {
                "library.newsOnlyBadge"
            };
            return (lang.t(key), DIM);
        };
        if game.stopping() {
            return (lang.t("library.closingGame"), SUB);
        }
        if game.game_running || game.game_starting {
            return (lang.t("play.playingNow"), LIME);
        }
        if let Some(job) = self
            .snap
            .job_running()
            .filter(|j| j.game_id.as_deref() == Some(id) && j.kind != "check_updates")
        {
            let text = match job.download_progress() {
                Some(p) if p.phase == "download" => lang.tf(
                    "play.downloading",
                    &[("percent", &format!("{:.0}", p.fraction() * 100.))],
                ),
                _ => lang.t("updates.operationInProgress"),
            };
            return (text, LEAF);
        }
        if game.recovery_needed {
            return (lang.t("play.needsRecoveryShort"), AMBER);
        }
        if !game.game_installed && game.repairable() {
            return (lang.t("play.filesMissing"), AMBER);
        }
        if !game.game_installed {
            return (lang.t("library.availableToInstall"), DIM);
        }
        if game.update_available() || game.prepared {
            return (lang.t("play.updateAvailable"), LEAF);
        }
        (lang.t("play.ready"), DIM)
    }

    fn game_nav(&mut self, index: usize, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let game = &catalog::games()[index];
        let active = self.page == Page::Game(game.id.clone());
        let (note, color) = self.note(&game.id);
        let unread = self.unread(&game.id);
        let progress = self
            .snap
            .job_running()
            .filter(|j| self.engine_failure.is_none() && j.game_id.as_deref() == Some(&game.id))
            .and_then(|j| j.download_progress())
            .map(|p| p.fraction());
        let art = self.art(&game.id, (42., 42.), 0, 8., cx);
        let id = game.id.clone();
        press(("game", index), game.title.clone())
            .p(px(8.))
            .flex_none()
            .rounded(px(10.))
            .flex()
            .items_center()
            .gap(px(11.))
            .when(active, |s| s.bg(rgb(OLIVE)))
            .when(!active, |s| s.hover(|s| s.bg(rgb(0x202125))))
            .child(div().size(px(42.)).flex_none().child(art))
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .child(
                        div()
                            .text_size(px(13.))
                            .line_height(px(18.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(if active { LIME } else { TXT }))
                            .child(game.title.clone()),
                    )
                    .when(!note.is_empty(), |s| {
                        s.child(txt(note, 12., color).line_clamp(2))
                    })
                    .children(progress.map(|p| bar(p, 4.).mt(px(5.)))),
            )
            .when(unread > 0, |s| {
                s.child(
                    div()
                        .min_w(px(19.))
                        .h(px(19.))
                        .rounded_full()
                        .bg(rgb(0x31382a))
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .child(strong(unread.to_string(), 11., LEAF)),
                )
            })
            .on_click(on(cx, move |this, window, cx| {
                this.go(Page::Game(id.clone()), window, cx)
            }))
    }

    fn sidebar(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let lang = self.lang;
        let logo = self.bitmap(Source::Logo, (40., 40.), 50, 9., cx);
        let down = self.engine_failure.is_some();
        let pending = !down
            && (self.snap.games.values().any(|g| g.update_available())
                || self
                    .snap
                    .job_running()
                    .is_some_and(|j| j.download_progress().is_some()));
        let connected = self.snap.connected && !down;
        let games: Vec<_> = (0..catalog::games().len())
            .map(|i| self.game_nav(i, cx).into_any_element())
            .collect();
        let restoring = self
            .snap
            .job_running()
            .is_some_and(|j| j.kind == "restore_account");
        let account = if down {
            "—".into()
        } else if restoring {
            lang.t("auth.restoringSession")
        } else if connected {
            lang.t("account.sessionConnected")
        } else {
            lang.t("auth.signIn")
        };
        div()
            .w(px(244.))
            .h_full()
            .flex_none()
            .bg(rgb(SIDE))
            .border_r_1()
            .border_color(rgb(0x242529))
            .px(px(14.))
            .pt(px(22.))
            .pb(px(14.))
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(11.))
                    .px(px(6.))
                    .mb(px(20.))
                    .child(div().size(px(40.)).child(logo))
                    .child(
                        div()
                            .flex()
                            .child(disp("ember", 28., FontWeight::BOLD))
                            .child(disp(".", 28., FontWeight::BOLD).text_color(rgb(LIME))),
                    ),
            )
            .child(
                press("search", lang.t("palette.search"))
                    .h(px(38.))
                    .flex_none()
                    .mb(px(16.))
                    .px(px(12.))
                    .rounded(px(9.))
                    .bg(rgb(BG))
                    .border_1()
                    .border_color(rgb(LINE))
                    .hover(|s| s.border_color(rgb(0x44474f)))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(ic("search", 15., DIM))
                    .child(txt(lang.t("palette.search"), 13., DIM).flex_1())
                    .child(key_cap(if cfg!(target_os = "macos") {
                        "Cmd K"
                    } else {
                        "Ctrl K"
                    }))
                    .on_click(on(cx, |this, window, cx| {
                        this.open(Overlay::Palette, window, cx)
                    })),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(self.nav(
                        "nav-library",
                        "layout-grid",
                        lang.t("nav.library"),
                        Page::Library,
                        false,
                        cx,
                    ))
                    .child(self.nav(
                        "nav-activity",
                        "gauge",
                        lang.t("nav.activity"),
                        Page::Activity,
                        pending,
                        cx,
                    )),
            )
            .child(
                div()
                    .px(px(12.))
                    .mt(px(24.))
                    .mb(px(8.))
                    .child(txt(lang.t("nav.games"), 12., DIM).font_weight(FontWeight::MEDIUM)),
            )
            .child(
                div()
                    .id("sidebar-games")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .children(games),
            )
            .child(self.nav(
                "nav-settings",
                "settings",
                lang.t("nav.settings"),
                Page::Settings,
                false,
                cx,
            ))
            .child(
                press("account", lang.t("account.stoveAccount"))
                    .mt(px(10.))
                    .pt(px(12.))
                    .flex_none()
                    .border_t_1()
                    .border_color(rgb(LINE))
                    .px(px(6.))
                    .flex()
                    .items_center()
                    .gap(px(11.))
                    .child(
                        div()
                            .relative()
                            .size(px(34.))
                            .flex_none()
                            .rounded_full()
                            .bg(rgb(0x2a3122))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(ic("user-round", 17., LIME))
                            .child(
                                div()
                                    .absolute()
                                    .bottom_0()
                                    .right_0()
                                    .size(px(10.))
                                    .rounded_full()
                                    .bg(rgb(if connected { LIME } else { AMBER }))
                                    .border_2()
                                    .border_color(rgb(SIDE)),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .child(strong(lang.t("account.stoveAccount"), 13., TXT))
                            .child(txt(account, 12., DIM)),
                    )
                    .on_click(on(cx, move |this, window, cx| {
                        if this.snap.connected {
                            this.open(Overlay::Account, window, cx)
                        } else if !restoring {
                            this.login(window, cx)
                        }
                    })),
            )
    }

    // ---- banners and toast ----

    fn error_banner(&self, cx: &mut Context<Self>) -> Option<Div> {
        let (error, game, source) = self.current_error()?;
        let lang = self.lang;
        let retry = self.retry_target();
        let plain = self.failed_update(&source);
        let id = error
            .param("game_id")
            .map(String::from)
            .or(game)
            .or_else(|| match &self.page {
                Page::Game(id) => Some(id.clone()),
                _ => None,
            });
        let mut actions = div().flex().flex_wrap().gap(px(8.));
        let key = error.key.as_str();
        if key == "errors.stove.termsRequired" {
            if let Some(id) = id.clone().filter(|id| {
                catalog::get(id)
                    .and_then(crate::links::terms_link)
                    .is_some()
            }) {
                actions = actions.child(
                    button(
                        "terms",
                        "external-link",
                        lang.t("terms.accept"),
                        Kind::Plain,
                        34.,
                    )
                    .on_click(on(cx, move |this, _, cx| this.open_terms(&id, cx))),
                );
            }
            if retry.is_some() {
                actions = actions.child(self.retry_button(lang.t("terms.retry"), cx));
            }
        } else if key.starts_with("errors.session.") || key.starts_with("auth.") {
            if !self.snap.connected {
                actions = actions.child(
                    button(
                        "err-login",
                        "scan-line",
                        lang.t("auth.connectWithQr"),
                        Kind::Plain,
                        34.,
                    )
                    .on_click(on(cx, |this, window, cx| this.login(window, cx))),
                );
            }
        } else if key.starts_with("errors.install.select") && id.is_some() {
            let id = id.clone().unwrap_or_default();
            actions = actions.child(
                button(
                    "err-setup",
                    "folder-open",
                    lang.t("install.installGame"),
                    Kind::Plain,
                    34.,
                )
                .on_click(on(cx, move |this, window, cx| {
                    this.dismiss_error(cx);
                    this.open(Overlay::Wizard(id.clone()), window, cx)
                })),
            );
        } else if key == "errors.runtime.webview2NotDetected" && id.is_some() {
            let id = id.clone().unwrap_or_default();
            actions = actions.child(
                button(
                    "err-deps",
                    "wrench",
                    lang.t("runtime.prepareDependencies"),
                    Kind::Plain,
                    34.,
                )
                .on_click(on(cx, move |this, window, cx| {
                    this.game_call("prepare_dependencies", &id, window, cx)
                })),
            );
        } else if retry.is_some() {
            actions = actions.child(self.retry_button(lang.t("common.retry"), cx));
        }
        if let Some(id) = plain {
            actions = actions.child(
                button(
                    "err-plain",
                    "play",
                    lang.t("play.withoutUpdating"),
                    Kind::Plain,
                    34.,
                )
                .on_click(on(cx, move |this, window, cx| {
                    this.dismiss_error(cx);
                    this.play_plain(&id, window, cx)
                })),
            );
        }
        let text = match &self.error_game {
            Some(game) if source == Failure::Action => lang.tf(
                "updates.checkFailedFor",
                &[("game", game), ("error", &lang.msg(&error))],
            ),
            _ => lang.msg(&error),
        };
        Some(
            div()
                .mx(px(24.))
                .mt(px(16.))
                .p(px(14.))
                .flex_none()
                .rounded(px(12.))
                .bg(rgb(0x2a1d1c))
                .border_1()
                .border_color(rgb(0x6d3a35))
                .flex()
                .items_center()
                .gap(px(12.))
                .child(ic("circle-alert", 18., DANGER))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(txt(text, 14., TXT))
                        .child(actions),
                )
                .child(
                    icon_button("err-close", "x", lang.t("toast.close"), 32.)
                        .on_click(on(cx, |this, _, cx| this.dismiss_error(cx))),
                ),
        )
    }

    /// The game whose update just failed and can still be played as installed.
    fn failed_update(&self, source: &Failure) -> Option<String> {
        let updating = |kind: &str| matches!(kind, "update" | "prepare" | "apply_update");
        let id = match source {
            Failure::Action => self
                .error_call
                .as_ref()
                .filter(|c| updating(&c.action))?
                .game_id()?,
            Failure::Job(_) => self
                .snap
                .job
                .as_ref()
                .filter(|j| updating(&j.kind))?
                .game_id
                .as_deref()?,
            Failure::Stop { .. } => return None,
        };
        offers_plain(&self.snap, id, self.loaded).then(|| id.to_string())
    }

    fn retry_button(&self, label: String, cx: &mut Context<Self>) -> Stateful<Div> {
        button("retry", "refresh-cw", label, Kind::Plain, 34.)
            .on_click(on(cx, |this, window, cx| this.retry(window, cx)))
    }

    fn notice(&self, title: Option<String>, text: String) -> Div {
        div()
            .mx(px(24.))
            .mt(px(16.))
            .p(px(14.))
            .flex_none()
            .rounded(px(12.))
            .bg(rgb(0x28251a))
            .border_1()
            .border_color(rgb(0x5d5130))
            .flex()
            .items_center()
            .gap(px(12.))
            .child(ic("circle-alert", 18., AMBER))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .children(title.map(|t| strong(t, 14., TXT)))
                    .child(txt(text, 13., 0xd2d4da)),
            )
    }

    fn banners(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let lang = self.lang;
        let mut out = Vec::new();
        out.extend(self.error_banner(cx).map(IntoElement::into_any_element));
        if let Some(warning) = &self.snap.account_warning {
            out.push(self.notice(None, lang.msg(warning)).into_any_element());
        }
        if let Some(error) = self
            .snap
            .job
            .as_ref()
            .filter(|j| j.kind == "restore_account" && !j.running)
            .and_then(|j| j.error.as_ref())
        {
            out.push(self.notice(None, lang.msg(error)).into_any_element());
        }
        if self.snap.reauth_required {
            let running = self.snap.any_active();
            let text = lang.t(if running {
                "auth.sessionCloseGameHint"
            } else {
                "auth.sessionNeedsQr"
            });
            let mut notice = self.notice(Some(lang.t("auth.reconnectTitle")), text);
            if !running {
                notice = notice.child(
                    button(
                        "reauth",
                        "scan-line",
                        lang.t("auth.connectWithQr"),
                        Kind::Plain,
                        36.,
                    )
                    .on_click(on(cx, |this, window, cx| this.login(window, cx))),
                );
            }
            out.push(notice.into_any_element());
        }
        out
    }

    fn toast_view(&mut self, cx: &mut Context<Self>) -> Option<Div> {
        let toast = self.toast.as_ref().filter(|_| self.overlay.is_none())?;
        let (text, play) = (toast.text.clone(), toast.play.clone());
        let lang = self.lang;
        Some(
            div()
                .absolute()
                .bottom(px(24.))
                .right(px(24.))
                .max_w(px(560.))
                .pl(px(18.))
                .pr(px(10.))
                .py(px(10.))
                .rounded(px(12.))
                .bg(rgb(0x28321e))
                .border_1()
                .border_color(rgb(0x526f32))
                .shadow_lg()
                .flex()
                .items_center()
                .gap(px(12.))
                .child(ic("circle-check", 18., LIME))
                .child(strong(text, 14., 0xe3f0d0).min_w_0())
                .children(play.map(|id| {
                    button(
                        "toast-play",
                        "play",
                        lang.t("play.playShort"),
                        Kind::Main,
                        36.,
                    )
                    .on_click(on(cx, move |this, window, cx| {
                        this.toast = None;
                        this.play(&id, window, cx);
                    }))
                }))
                .child(
                    icon_button("toast-close", "x", lang.t("toast.close"), 32.).on_click(on(
                        cx,
                        |this, _, cx| {
                            this.toast = None;
                            cx.notify();
                        },
                    )),
                ),
        )
    }

    // ---- overlays ----

    pub fn shade(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        div()
            .id("shade")
            .absolute()
            .inset_0()
            .bg(rgba(0x07090db8))
            .occlude()
            .on_click(on(cx, |this, window, cx| this.dismiss(window, cx)))
    }

    /// A panel sliding in from the right.
    pub fn sheet(&self, width: f32, body: impl IntoElement, cx: &mut Context<Self>) -> AnyElement {
        // What fails while the sheet is up is explained inside it.
        let error = self
            .error_banner(cx)
            .map(|banner| banner.mt_0().mb(px(16.)));
        self.shade(cx)
            .child(
                div()
                    .id("sheet")
                    .occlude()
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .w(px(width))
                    .max_w_full()
                    .bg(rgb(0x18191d))
                    .border_l_1()
                    .border_color(rgb(0x303138))
                    .shadow_lg()
                    .child({
                        use gpui_kit::base::FocusTrapElement as _;
                        div()
                            .id("sheet-body")
                            .size_full()
                            .flex()
                            .flex_col()
                            .track_focus(&self.overlay_focus)
                            .child(div().flex_1().min_h_0().child(body))
                            .children(error)
                            .focus_trap(ElementId::Name("sheet".into()), &self.overlay_focus)
                    })
                    .with_animation(
                        "sheet-in",
                        Animation::new(Duration::from_millis(220)).with_easing(ease_out_quint()),
                        |e, d| e.right(px(-60. * (1. - d))).opacity(d),
                    ),
            )
            .into_any_element()
    }

    pub fn sheet_head(&self, title: String, cx: &mut Context<Self>) -> Div {
        div()
            .h(px(64.))
            .px(px(24.))
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .border_b_1()
            .border_color(rgb(LINE))
            .child(disp(title, 18., FontWeight::BOLD))
            .child(self.close_button(36., cx))
    }

    pub fn close_button(&self, size: f32, cx: &mut Context<Self>) -> Stateful<Div> {
        icon_button("close", "x", self.lang.t("common.close"), size)
            .on_click(on(cx, |this, window, cx| this.dismiss(window, cx)))
    }

    /// A centred dialog over the shade, keeping Tab inside.
    pub fn dialog(
        &self,
        id: &'static str,
        width: f32,
        content: Div,
        focus: &FocusHandle,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        use gpui_kit::base::FocusTrapElement as _;
        let inner = content
            .w(px(width))
            .max_w_full()
            .p(px(34.))
            .rounded(px(18.))
            .bg(rgb(0x1b1d22))
            .border_1()
            .border_color(rgb(0x3c414a))
            .shadow_lg()
            .relative()
            .id(id)
            .occlude()
            .on_click(|_, _, cx| cx.stop_propagation())
            .max_h_full()
            .overflow_y_scroll()
            .track_focus(focus);
        self.shade(cx)
            .flex()
            .items_center()
            .justify_center()
            .p(px(24.))
            .child(inner.focus_trap(ElementId::Name(id.into()), focus))
    }

    fn overlay_view(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        Some(match self.overlay.clone()? {
            Overlay::Palette => self.palette(cx),
            Overlay::Options(id) => self.options(&id, cx),
            Overlay::Reader(game, article) => self.reader(&game, article, window, cx),
            Overlay::Login => self.login_view(cx),
            Overlay::Account => self.account_view(cx),
            Overlay::Wizard(id) => self.wizard_view(&id, cx),
        })
    }

    fn engine_down(&self, cx: &mut Context<Self>) -> Div {
        let lang = self.lang;
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(14.))
            .p(px(36.))
            .child(ic("circle-alert", 40., DANGER))
            .child(disp(lang.t("engine.stoppedTitle"), 25., FontWeight::BOLD))
            .child(txt(lang.t("engine.stoppedBody"), 14., SUB))
            .child(
                button(
                    "restart",
                    "refresh-cw",
                    lang.t("engine.restart"),
                    Kind::Main,
                    44.,
                )
                .on_click(on(cx, |this, window, cx| this.start_engine(window, cx))),
            )
    }
}

impl Render for Ember {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.loaded {
            let values = [
                self.snap.root.clone(),
                self.snap.runner.clone(),
                self.snap.env.clone(),
                self.snap.runtime_prefix.clone().unwrap_or_default(),
            ];
            self.inputs.sync(values, window, cx);
        }
        let viewport = window.viewport_size();
        self.viewport = viewport;
        // A list that lost the focus, to a dialog for instance, is over.
        if !self.dropdown_focus.is_focused(window) {
            self.dropdown = None;
        }
        let (width, height) = (f32::from(viewport.width) - 244., f32::from(viewport.height));
        if !matches!(self.overlay, Some(Overlay::Reader(..))) {
            self.close_article();
        }
        self.bitmaps.sweep(window, cx);
        let down = self.engine_failure.is_some();
        let body = if down {
            self.engine_down(cx).into_any_element()
        } else {
            match self.page.clone() {
                Page::Library => self.library(width, height, cx),
                Page::Game(id) => self.game(&id, (width.min(GAME_WIDTH), height), cx),
                Page::Activity => self.activity(width, cx),
                Page::Settings => self.settings(width, cx),
            }
        };
        let banners = if down { Vec::new() } else { self.banners(cx) };
        let overlay = if down {
            None
        } else {
            self.overlay_view(window, cx)
        };
        let ask = self.ask.is_some().then(|| self.experimental_view(cx));
        let toast = self.toast_view(cx);
        let sidebar = self.sidebar(cx);
        div()
            .id("root")
            .key_context("Ember")
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .flex()
            .bg(rgb(BG))
            .text_color(rgb(TXT))
            .font_family("Inter")
            .on_action(cx.listener(|this, _: &OpenPalette, window, cx| {
                if this.engine_failure.is_none() && this.ask.is_none() {
                    this.open(Overlay::Palette, window, cx)
                }
            }))
            .on_action(cx.listener(|this, _: &Dismiss, window, cx| this.dismiss(window, cx)))
            .child(sidebar)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .children(banners)
                    .child(
                        div()
                            .id("page")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .child(body),
                    ),
            )
            .children(overlay)
            .children(ask)
            .children(toast)
    }
}
