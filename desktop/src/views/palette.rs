//! Ctrl+K: every destination and action by name.

use super::{on, widgets::*};
use crate::{
    app::{Ember, Overlay, Page},
    model::{Primary, catalog, offers_plain, primary},
};
use gpui_kit::component::input::{Input, MoveDown, MoveUp};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::time::Duration;

#[derive(Clone)]
enum Command {
    Play(String),
    PlayPlain(String),
    Options(String),
    Read(String, u64),
    Check,
    Go(Page),
    Account,
}

impl Ember {
    fn commands(&self, cx: &App) -> Vec<(&'static str, String, String, Command)> {
        let lang = self.lang;
        let action = lang.t("palette.action");
        let mut list = Vec::new();
        for game in catalog::games() {
            if !self.snap.games.contains_key(&game.id) {
                continue;
            }
            let (icon, key) = match primary(&self.snap, &game.id, true, false).0 {
                Primary::Install | Primary::ContinueInstall => ("download", "palette.install"),
                Primary::UpdateAndPlay => ("download", "palette.update"),
                Primary::Repair => ("wrench", "palette.repair"),
                _ => ("play", "palette.play"),
            };
            list.push((
                icon,
                lang.tf(key, &[("game", &game.title)]),
                action.clone(),
                Command::Play(game.id.clone()),
            ));
            if offers_plain(&self.snap, &game.id, true) {
                list.push((
                    "play",
                    lang.tf("palette.playWithoutUpdating", &[("game", &game.title)]),
                    action.clone(),
                    Command::PlayPlain(game.id.clone()),
                ));
            }
        }
        for game in catalog::games() {
            if self.snap.games.contains_key(&game.id) {
                list.push((
                    "sliders-horizontal",
                    lang.tf("palette.options", &[("game", &game.title)]),
                    lang.t("palette.game"),
                    Command::Options(game.id.clone()),
                ));
            }
        }
        list.push((
            "refresh-cw",
            lang.t("library.checkUpdates"),
            action,
            Command::Check,
        ));
        let go = lang.t("palette.goTo");
        for (icon, key, page) in [
            ("gauge", "nav.activity", Page::Activity),
            ("settings", "nav.settings", Page::Settings),
            ("layout-grid", "nav.library", Page::Library),
        ] {
            list.push((icon, lang.t(key), go.clone(), Command::Go(page)));
        }
        list.push((
            "user-round",
            lang.t("account.stoveAccount"),
            go.clone(),
            Command::Account,
        ));
        for game in catalog::games() {
            list.push((
                "newspaper",
                game.title.clone(),
                go.clone(),
                Command::Go(Page::Game(game.id.clone())),
            ));
            for item in self.items(&game.id) {
                list.push((
                    "newspaper",
                    item.title.clone(),
                    lang.t("palette.news"),
                    Command::Read(game.id.clone(), item.id),
                ));
            }
        }
        let query = self.inputs.query.read(cx).value().to_lowercase();
        list.retain(|x| {
            let text = x.1.to_lowercase();
            query.split_whitespace().all(|w| text.contains(w))
        });
        list.truncate(7);
        list
    }

    fn run_command(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        self.overlay = None;
        match command {
            Command::Play(id) => self.play(&id, window, cx),
            Command::PlayPlain(id) => self.play_plain(&id, window, cx),
            Command::Options(id) => {
                self.go(Page::Game(id.clone()), window, cx);
                self.open(Overlay::Options(id), window, cx);
            }
            Command::Read(game, id) => {
                self.go(Page::Game(game.clone()), window, cx);
                self.open(Overlay::Reader(game, id), window, cx);
            }
            Command::Check => {
                self.go(Page::Activity, window, cx);
                self.check_all(window, cx);
            }
            Command::Go(page) => self.go(page, window, cx),
            Command::Account => {
                if self.snap.connected {
                    self.restore_focus(window, cx);
                    self.open(Overlay::Account, window, cx);
                } else {
                    self.login(window, cx);
                }
            }
        }
    }

    pub fn accept_command(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.overlay != Some(Overlay::Palette) {
            return;
        }
        if let Some(command) = self.commands(cx).get(self.selected).map(|c| c.3.clone()) {
            self.run_command(command, window, cx);
        }
    }

    fn move_selection(&mut self, step: isize, cx: &mut Context<Self>) {
        let count = self.commands(cx).len() as isize;
        if count > 0 {
            self.selected = (self.selected as isize + step).rem_euclid(count) as usize;
        }
        cx.stop_propagation();
        cx.notify();
    }

    pub fn palette(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let lang = self.lang;
        let list = self.commands(cx);
        let empty = list.is_empty();
        let rows: Vec<_> = list
            .into_iter()
            .enumerate()
            .map(|(i, (icon, title, kind, command))| {
                let selected = i == self.selected;
                press(("command", i), title.clone())
                    .h(px(44.))
                    .px(px(12.))
                    .rounded(px(9.))
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(13.))
                    .when(selected, |s| s.bg(rgb(0x2b3124)))
                    .when(!selected, |s| s.hover(|s| s.bg(rgb(0x232529))))
                    .child(ic(icon, 16., if selected { LIME } else { SUB }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(14.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(title),
                    )
                    .child(txt(kind, 12., DIM))
                    .when(selected, |s| s.child(ic("corner-down-left", 14., LEAF)))
                    .on_click(on(cx, move |this, window, cx| {
                        this.run_command(command.clone(), window, cx)
                    }))
            })
            .collect();
        let panel = div()
            .id("palette")
            .key_context("Palette")
            .capture_action(cx.listener(|this, _: &MoveDown, _, cx| this.move_selection(1, cx)))
            .capture_action(cx.listener(|this, _: &MoveUp, _, cx| this.move_selection(-1, cx)))
            .occlude()
            .on_click(|_, _, cx| cx.stop_propagation())
            .w(px(620.))
            .rounded(px(16.))
            .bg(rgb(0x1b1d21))
            .border_1()
            .border_color(rgb(0x3a3d45))
            .shadow_lg()
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(58.))
                    .px(px(18.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .border_b_1()
                    .border_color(rgb(LINE))
                    .child(ic("search", 18., SUB))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(16.))
                            .child(Input::new(&self.inputs.query).appearance(false)),
                    )
                    .child(key_cap("Esc")),
            )
            .child(
                div()
                    .p(px(8.))
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .when(empty, |s| {
                        s.child(
                            div()
                                .p(px(20.))
                                .child(txt(lang.t("palette.empty"), 14., SUB)),
                        )
                    })
                    .children(rows),
            )
            .with_animation(
                "palette-in",
                Animation::new(Duration::from_millis(160)).with_easing(ease_out_quint()),
                |e, d| e.opacity(d).mt(px(-10. * (1. - d))),
            );
        self.shade(cx)
            .child(
                div()
                    .absolute()
                    .top(px(120.))
                    .w_full()
                    .flex()
                    .justify_center()
                    .child(panel),
            )
            .into_any_element()
    }
}
