//! Library grid, game page and the primary button.

use super::{on, widgets::*};
use crate::{
    app::{Ember, Overlay, Page},
    model::{GameState, Job, Primary, catalog, offers_plain, primary},
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

impl Ember {
    /// What a running job is doing, in one line.
    pub fn step_text(&self, job: &Job) -> String {
        let lang = self.lang;
        if job.cancelling {
            return lang.t("updates.cancelling");
        }
        if let Some(detail) = &job.detail {
            return lang.msg(detail);
        }
        let key = match (job.kind.as_str(), job.step.as_str()) {
            ("update", "check") | ("check_updates", _) => "play.stepCheck",
            ("update", "download") | ("prepare", _) => "updates.downloadingVerifying",
            ("update", "apply") | ("apply_update", _) => "play.stepApply",
            ("update", "launch") => "library.starting",
            ("verify", _) => "play.stepVerify",
            ("recover_update", _) => "play.stepRecover",
            ("uninstall", _) => "uninstall.sendingToTrash",
            ("prepare_dependencies", _) => "runtime.checkingDependencies",
            ("bootstrap", _) => "install.preparingInstall",
            ("restore_account", _) => "auth.restoringSession",
            _ => "updates.operationInProgress",
        };
        lang.t(key)
    }

    pub fn cancel_button(&self, job: &Job, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let id = job.game_id.clone()?;
        (job.cancellable() && !job.cancelling).then(|| {
            button(
                "cancel-job",
                "x",
                self.lang.t("common.cancel"),
                Kind::Plain,
                34.,
            )
            .on_click(on(cx, move |this, window, cx| {
                this.game_call("cancel_download", &id, window, cx)
            }))
        })
    }

    /// The one button that moves a game forward. `large` is the game page.
    pub fn primary_button(&mut self, id: &str, large: bool, cx: &mut Context<Self>) -> AnyElement {
        let lang = self.lang;
        let height = if large { 52. } else { 46. };
        if self.pending.as_ref().is_some_and(|p| p.id == id) {
            return button(
                SharedString::from(format!("queued-{id}")),
                "x",
                lang.t("play.queued"),
                Kind::Plain,
                height,
            )
            .on_click(on(cx, |this, _, cx| {
                this.pending = None;
                cx.notify();
            }))
            .into_any_element();
        }
        let (state, enabled) = primary(&self.snap, id, self.loaded, self.sync.busy());
        let (icon, key, kind) = match state {
            Primary::NewsOnly => return div().into_any_element(),
            Primary::Loading => ("refresh-cw", "common.loading", Kind::Plain),
            Primary::Install => ("download", "install.installGame", Kind::Main),
            Primary::ContinueInstall => ("download", "play.continueInstall", Kind::Main),
            Primary::Repair => ("wrench", "play.repair", Kind::Main),
            Primary::ConnectAndPlay => ("scan-line", "play.connectAndPlay", Kind::Main),
            Primary::UpdateAndPlay => ("download", "play.updateAndPlay", Kind::Main),
            Primary::Play if large => ("play", "library.playNow", Kind::Main),
            Primary::Play => ("play", "play.playShort", Kind::Main),
            Primary::Preparing => ("refresh-cw", "common.preparing", Kind::Plain),
            Primary::Starting => ("square", "library.starting", Kind::Plain),
            Primary::CloseGame => ("square", "library.closeGame", Kind::Plain),
            Primary::Closing => ("square", "common.closing", Kind::Plain),
            Primary::Recover => ("refresh-cw", "updates.recoverInstall", Kind::Main),
            Primary::Progress => return self.progress_box(id, large, cx),
        };
        if !enabled {
            return disabled(icon, lang.t(key), kind, height).into_any_element();
        }
        let game = id.to_string();
        button(
            SharedString::from(format!("primary-{id}")),
            icon,
            lang.t(key),
            kind,
            height,
        )
        .on_click(on(cx, move |this, window, cx| {
            if matches!(state, Primary::CloseGame | Primary::Starting) {
                this.game_call("stop_game", &game, window, cx)
            } else {
                this.play(&game, window, cx)
            }
        }))
        .into_any_element()
    }

    fn progress_box(&mut self, id: &str, large: bool, cx: &mut Context<Self>) -> AnyElement {
        let Some(job) = self.snap.job.clone() else {
            return div().into_any_element();
        };
        let fraction = job.download_progress().map(|p| p.fraction());
        let filled = if job.finishing() { 1. } else { 0. };
        let percent = fraction
            .map(|f| format!("{:.0} %", f * 100.))
            .unwrap_or_default();
        let cancel = self.cancel_button(&job, cx);
        let width = if large { 360. } else { 230. };
        div()
            .id(SharedString::from(format!("progress-{id}")))
            .on_click(|_, _, cx| cx.stop_propagation())
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .child(
                div()
                    .h(px(if large { 52. } else { 46. }))
                    .w(px(width))
                    .px(px(16.))
                    .rounded(px(9.))
                    .bg(rgb(0x26282d))
                    .flex()
                    .flex_col()
                    .justify_center()
                    .gap(px(7.))
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .gap(px(8.))
                            .child(strong(self.step_text(&job), 13., TXT).min_w_0().truncate())
                            .child(txt(percent, 13., SUB)),
                    )
                    .child(bar(fraction.unwrap_or(filled), 5.)),
            )
            .children(cancel)
            .into_any_element()
    }

    fn status_line(&self, id: &str, game: Option<&GameState>) -> (&'static str, String) {
        let lang = self.lang;
        let Some(game) = game else {
            let key = if catalog::get(id).is_some_and(|g| g.installable) {
                "common.loading"
            } else {
                "library.installNotSupported"
            };
            return ("circle-alert", lang.t(key));
        };
        let version = game.version.map_or_else(|| "—".into(), |v| v.to_string());
        let published = game
            .updates
            .as_ref()
            .and_then(|u| u.published_version)
            .map(|v| v.to_string());
        if game.stopping() {
            return ("monitor-play", lang.t("library.closingGame"));
        }
        if game.game_running || game.game_starting {
            let text = match game.playtime.session_seconds {
                Some(s) => lang.tf("play.playingFor", &[("time", &lang.duration(s))]),
                None => lang.t("library.gameRunning"),
            };
            return ("monitor-play", text);
        }
        if let Some(job) = self
            .snap
            .job_running()
            .filter(|j| j.game_id.as_deref() == Some(id))
        {
            if job.automatic && job.kind == "prepare" {
                return ("download", lang.t("play.backgroundDownload"));
            }
            if let Some(p) = job.download_progress().filter(|p| p.phase == "download") {
                let line = lang.tf(
                    "play.transfer",
                    &[
                        ("done", &lang.bytes(p.downloaded_bytes)),
                        ("total", &lang.bytes(p.total_bytes)),
                        ("speed", &lang.bytes(p.bytes_per_second)),
                    ],
                );
                return ("download", line);
            }
        }
        if !game.game_installed && !game.recovery_needed && game.repairable() {
            return ("circle-alert", lang.t("play.filesMissing"));
        }
        if !game.game_installed {
            let text = match &game.resumable_download {
                Some(r) => lang.tf(
                    "updates.pendingDownloadVersion",
                    &[("version", &r.published_version.to_string())],
                ),
                None => lang.t("library.installToStart"),
            };
            return ("download", text);
        }
        if game.recovery_needed {
            return ("circle-alert", lang.t("updates.operationNeedsRecovery"));
        }
        if game.update_available() || game.prepared {
            let to = game
                .prepared_summary
                .as_ref()
                .map(|s| s.published_version.to_string())
                .or(published)
                .unwrap_or_else(|| "—".into());
            let mut line = lang.tf("play.versionStep", &[("from", &version), ("to", &to)]);
            if game.prepared {
                line = format!("{line} · {}", lang.t("updates.result.prepared"));
            }
            return ("circle-arrow-up", line);
        }
        let key = if game.updates.is_some() {
            "play.upToDate"
        } else {
            "common.versionValue"
        };
        ("circle-check", lang.tf(key, &[("version", &version)]))
    }

    fn runner_name(&self, game: &GameState) -> String {
        if self.snap.native_game {
            return "Windows".into();
        }
        self.snap
            .runners
            .iter()
            .find(|r| r.path == game.runner)
            .map(|r| r.name.clone())
            .unwrap_or_else(|| {
                game.runner
                    .rsplit('/')
                    .next()
                    .unwrap_or_default()
                    .to_string()
            })
    }

    fn stats(&self, game: &GameState) -> Div {
        let lang = self.lang;
        // Nothing to count until it has been played here.
        let never = game.playtime.total_seconds == 0 && game.playtime.last_played_at.is_none();
        let time = |seconds| {
            if never {
                "—".to_string()
            } else {
                lang.duration(seconds)
            }
        };
        let stat = |icon: &str, label: String, value: String| {
            div()
                .flex_1()
                .min_w_0()
                .px(px(20.))
                .py(px(14.))
                .flex()
                .items_center()
                .gap(px(14.))
                .child(ic(icon, 18., 0x9fb37a))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .child(txt(label, 12., DIM))
                        .child(strong(value, 14., TXT).truncate()),
                )
        };
        panel()
            .flex()
            .child(
                stat(
                    "clock-3",
                    lang.t("play.playtime"),
                    time(game.playtime.total_seconds),
                )
                .border_r_1()
                .border_color(rgb(LINE)),
            )
            .child(
                stat(
                    "gauge",
                    lang.t("play.thisWeek"),
                    time(game.playtime.week_seconds),
                )
                .border_r_1()
                .border_color(rgb(LINE)),
            )
            .child(stat("zap", lang.t("play.runsWith"), self.runner_name(game)))
    }

    pub fn game(
        &mut self,
        id: &str,
        (width, height): (f32, f32),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(info) = catalog::get(id) else {
            return div().into_any_element();
        };
        let lang = self.lang;
        let state = self.snap.games.get(id).cloned();
        let art_width = width - 48.;
        // Leaves room for the statistics and the first news below.
        let hero_height = (art_width * 0.28).min(height - 632.).clamp(352., 560.);
        let title = if hero_height >= 420. { 66. } else { 54. };
        let art = self.art(id, (art_width, hero_height), 0, 15., cx);
        let wordmark = self.wordmark(id, art_width * 0.5, 116.);
        let (line_icon, line) = self.status_line(id, state.as_ref());
        let primary = self.primary_button(id, true, cx);
        let force = state.as_ref().is_some_and(|g| {
            (g.game_running || g.game_starting)
                && !g.stopping()
                && g.stop
                    .as_ref()
                    .and_then(|s| s.result.as_ref())
                    .is_some_and(|r| r.force_required)
        });
        let untested = state
            .as_ref()
            .is_some_and(|g| g.game_installed && g.sdk.as_ref().is_some_and(|s| !s.tested));
        let (options_id, force_id) = (id.to_string(), id.to_string());
        let plain =
            (self.pending.is_none() && offers_plain(&self.snap, id, self.loaded)).then(|| {
                let id = id.to_string();
                link("play-plain", lang.t("play.withoutUpdating"))
                    .on_click(on(cx, move |this, window, cx| {
                        this.play_plain(&id, window, cx)
                    }))
            });
        let hero = div()
            .relative()
            .w_full()
            .h(px(hero_height))
            .flex_none()
            .rounded(px(16.))
            .overflow_hidden()
            .border_1()
            .border_color(rgb(0x353338))
            .child(div().absolute().inset_0().child(art))
            .children(wordmark.map(|w| {
                div()
                    .absolute()
                    .right(px(40.))
                    .top(px(80.))
                    .flex()
                    .justify_end()
                    .text_color(rgba(0xffffff17))
                    .child(w.items_end())
            }))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(16.))
                    .bg(linear_gradient(
                        90.,
                        linear_color_stop(rgba(0x131016f2), 0.05),
                        linear_color_stop(rgba(0x13101600), 0.68),
                    )),
            )
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(16.))
                    .bg(linear_gradient(
                        0.,
                        linear_color_stop(rgba(0x120f16b0), 0.),
                        linear_color_stop(rgba(0x120f1600), 0.5),
                    )),
            )
            .child(
                div()
                    .absolute()
                    .left(px(34.))
                    .right(px(24.))
                    .bottom(px(24.))
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .mb(px(10.))
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(txt(info.publisher.clone(), 13., 0xb9b3be))
                            .when(info.experimental, |s| {
                                s.child(badge(lang.t("experimental.badge")))
                            }),
                    )
                    .children(
                        info.hero
                            .iter()
                            .map(|l| disp(l.clone(), title, FontWeight::EXTRA_BOLD)),
                    )
                    .child(
                        div()
                            .mt(px(20.))
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(10.))
                            .child(primary)
                            .when(force, |s| {
                                s.child(
                                    button(
                                        "force",
                                        "x",
                                        lang.t("library.forceClose"),
                                        Kind::Plain,
                                        52.,
                                    )
                                    .on_click(on(
                                        cx,
                                        move |this, window, cx| {
                                            this.game_call("force_stop_game", &force_id, window, cx)
                                        },
                                    )),
                                )
                            })
                            .when(state.is_some(), |s| {
                                s.child(
                                    press("options", lang.t("play.options"))
                                        .h(px(52.))
                                        .px(px(16.))
                                        .rounded(px(9.))
                                        .bg(rgba(0x2d2931d9))
                                        .hover(|s| s.bg(rgb(0x3b3640)))
                                        .flex()
                                        .items_center()
                                        .gap(px(9.))
                                        .child(ic("sliders-horizontal", 18., 0xe6e1ea))
                                        .child(strong(lang.t("play.options"), 14., 0xe6e1ea))
                                        .on_click(on(cx, move |this, window, cx| {
                                            this.open(
                                                Overlay::Options(options_id.clone()),
                                                window,
                                                cx,
                                            )
                                        })),
                                )
                            }),
                    )
                    .child(
                        div()
                            .mt(px(14.))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(ic(line_icon, 15., LIME))
                            .child(txt(line, 13., 0xcfcad4).min_w_0().truncate())
                            .children(plain),
                    ),
            );
        let stats = state.as_ref().map(|g| self.stats(g));
        let news = self.news_section(id, (width, height), cx);
        page(width)
            .p(px(24.))
            .gap(px(18.))
            .child(hero)
            .when(untested, |s| {
                s.child(
                    panel()
                        .px(px(16.))
                        .py(px(12.))
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .child(ic("circle-alert", 16., AMBER))
                        .child(
                            txt(lang.t("library.sdkUntested"), 13., SUB)
                                .flex_1()
                                .min_w_0(),
                        ),
                )
            })
            .children(stats)
            .child(news)
            .into_any_element()
    }

    fn last_played(&self, game: &GameState) -> Option<String> {
        let lang = self.lang;
        let at = game.playtime.last_played_at?;
        Some(lang.tf(
            "play.lastPlayed",
            &[
                ("date", &lang.date_inline(at)),
                ("total", &lang.duration(game.playtime.total_seconds)),
            ],
        ))
    }

    fn card(&mut self, index: usize, size: (f32, f32), cx: &mut Context<Self>) -> AnyElement {
        let info = &catalog::games()[index];
        let id = info.id.clone();
        let lang = self.lang;
        let art = self.art(&id, size, 0, 15., cx);
        let wordmark = self.wordmark(&id, size.0 - 40., 88.);
        let (note, _) = self.note(&id);
        let played = self.snap.games.get(&id).and_then(|g| self.last_played(g));
        let primary = self.primary_button(&id, false, cx);
        let stacked = size.0 < 470.;
        press(("card", index), info.title.clone())
            .relative()
            .w(px(size.0))
            .h(px(size.1))
            .flex_none()
            .rounded(px(16.))
            .overflow_hidden()
            .border_1()
            .border_color(rgb(0x303138))
            .hover(|s| s.border_color(rgb(0x7f9150)))
            .child(div().absolute().inset_0().child(art))
            .children(wordmark.map(|w| {
                div()
                    .absolute()
                    .top(px(size.1 * 0.18))
                    .w_full()
                    .flex()
                    .justify_center()
                    .text_color(rgba(0xffffff1f))
                    .child(w.items_center())
            }))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(16.))
                    .bg(linear_gradient(
                        0.,
                        linear_color_stop(rgba(0x0f1012f5), 0.16),
                        linear_color_stop(rgba(0x0f101200), 0.66),
                    )),
            )
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .p(px(24.))
                    .flex()
                    .when(stacked, |s| s.flex_col().items_start())
                    .when(!stacked, |s| s.items_end().justify_between())
                    .gap(px(12.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .min_w_0()
                            .when(info.experimental, |s| {
                                s.child(div().flex().child(badge(lang.t("experimental.badge"))))
                            })
                            .child(disp(info.title.clone(), 25., FontWeight::BOLD))
                            .child(txt(note, 13., 0xd2d4da))
                            .children(played.map(|p| txt(p, 13., 0x9b9da6))),
                    )
                    .child(primary),
            )
            .on_click(on(cx, move |this, window, cx| {
                this.go(Page::Game(id.clone()), window, cx)
            }))
            .into_any_element()
    }

    pub fn library(&mut self, width: f32, viewport: f32, cx: &mut Context<Self>) -> AnyElement {
        let count = catalog::games().len();
        let available = width - 72.;
        let columns = (((available + 20.) / 340.) as usize).clamp(1, count.max(1));
        let card_width = ((available - 20. * (columns as f32 - 1.)) / columns as f32).min(820.);
        let height = if count <= columns {
            (viewport - 170.).clamp(420., 760.)
        } else {
            420.
        };
        let cards: Vec<_> = (0..count)
            .map(|i| self.card(i, (card_width, height), cx))
            .collect();
        let used = card_width * columns as f32 + 20. * (columns as f32 - 1.);
        page(used + 72.)
            .p(px(36.))
            .gap(px(26.))
            .child(disp(self.lang.t("nav.library"), 34., FontWeight::BOLD))
            .child(div().flex().flex_wrap().gap(px(20.)).children(cards))
            .into_any_element()
    }
}
