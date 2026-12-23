//! What is happening now and what happened before.

use super::{on, widgets::*};
use crate::{
    app::Ember,
    model::{Activity, Call, GameState, Job, catalog},
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

impl Ember {
    fn now_card(
        &mut self,
        id: &str,
        title: String,
        detail: String,
        actions: Vec<AnyElement>,
        cx: &mut Context<Self>,
    ) -> Div {
        let art = self.art(id, (56., 56.), 0, 10., cx);
        panel().p(px(18.)).flex().flex_col().gap(px(14.)).child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(16.))
                .child(div().size(px(56.)).flex_none().child(art))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(220.))
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(strong(title, 16., TXT))
                        .child(txt(detail, 13., SUB)),
                )
                .children(actions),
        )
    }

    fn job_card(&mut self, job: &Job, cx: &mut Context<Self>) -> Div {
        let lang = self.lang;
        let id = job.game_id.clone().unwrap_or_default();
        let title = catalog::get(&id).map_or_else(|| "Ember".into(), |g| g.title.clone());
        let mut detail = self.step_text(job);
        if job.automatic {
            detail = format!("{detail} · {}", lang.t("activity.automatic"));
        }
        let actions = self
            .cancel_button(job, cx)
            .into_iter()
            .map(IntoElement::into_any_element)
            .collect();
        let mut card = self
            .now_card(&id, title, detail, actions, cx)
            .border_color(rgb(0x465131));
        if job.finishing() {
            card = card.child(bar(1., 8.));
        }
        if let Some(p) = job.download_progress() {
            let amount = lang.tf(
                "play.amount",
                &[
                    ("done", &lang.bytes(p.downloaded_bytes)),
                    ("total", &lang.bytes(p.total_bytes)),
                ],
            );
            let eta = match p.eta_seconds {
                Some(s) => lang.tf(
                    "updates.minutesRemaining",
                    &[("minutes", &format!("{:.0}", (s / 60.).ceil()))],
                ),
                None => lang.t("updates.progress.calculating"),
            };
            card = card.child(bar(p.fraction(), 8.)).child(
                div()
                    .flex()
                    .justify_between()
                    .gap(px(12.))
                    .child(txt(
                        format!("{:.0} % · {amount}", p.fraction() * 100.),
                        13.,
                        SUB,
                    ))
                    .child(txt(
                        format!("{}/s · {eta}", lang.bytes(p.bytes_per_second)),
                        13.,
                        SUB,
                    )),
            );
            if let Some(path) = &p.path {
                let line = lang.tf(
                    "updates.packageProgress",
                    &[
                        ("index", &p.package_index.unwrap_or(0).to_string()),
                        ("count", &p.package_count.unwrap_or(0).to_string()),
                        ("path", path),
                    ],
                );
                card = card.child(txt(line, 12., DIM).truncate());
            }
        }
        if job.cancellable() {
            card = card.child(txt(lang.t("updates.downloadedFilesKept"), 12., DIM));
        }
        card
    }

    #[allow(clippy::too_many_arguments)]
    fn call_button(
        &self,
        name: &str,
        icon: &str,
        label: String,
        kind: Kind,
        call: Call,
        enabled: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if !enabled {
            return disabled(icon, label, kind, 38.).into_any_element();
        }
        let connected = self.snap.connected;
        let needs_session = matches!(call.action.as_str(), "update" | "prepare");
        button(SharedString::from(name.to_string()), icon, label, kind, 38.)
            .on_click(on(cx, move |this, window, cx| {
                if needs_session && !connected {
                    this.login(window, cx)
                } else {
                    this.perform(call.clone(), window, cx)
                }
            }))
            .into_any_element()
    }

    /// Work waiting on an installed game.
    fn pending_card(&mut self, id: &str, game: &GameState, cx: &mut Context<Self>) -> Option<Div> {
        let lang = self.lang;
        let info = catalog::get(id)?;
        let free = !self.sync.busy() && self.snap.user_job().is_none();
        let active = game.game_running || game.game_starting || game.stopping();
        let title = info.title.clone();
        let download = Call::game("update", id)
            .with("launch", false)
            .with("repair", false);
        let resumed = download.clone().with("repair", game.resumable_repair);
        if game.recovery_needed {
            let button = self.call_button(
                &format!("recover-{id}"),
                "refresh-cw",
                lang.t("updates.recoverInstall"),
                Kind::Main,
                Call::game("recover_update", id),
                free && !active,
                cx,
            );
            let detail = lang.t("updates.recoveryDescription");
            return Some(self.now_card(id, title, detail, vec![button], cx));
        }
        if let Some(summary) = &game.prepared_summary {
            let count = summary.change_count.to_string();
            let published = summary.published_version.to_string();
            let detail = if game.game_installed {
                lang.tf(
                    "updates.versionChange",
                    &[
                        ("installed", &summary.installed_version.to_string()),
                        ("published", &published),
                        ("count", &count),
                    ],
                )
            } else {
                lang.tf(
                    "updates.newInstallSummary",
                    &[("version", &published), ("count", &count)],
                )
            };
            let open = self.changes_open;
            let toggle = button(
                SharedString::from(format!("changes-{id}")),
                "chevron-down",
                lang.t(if open {
                    "activity.hideChanges"
                } else {
                    "activity.showChanges"
                }),
                Kind::Plain,
                38.,
            )
            .on_click(on(cx, |this, _, cx| {
                this.changes_open = !this.changes_open;
                cx.notify();
            }))
            .into_any_element();
            let apply = self.call_button(
                &format!("apply-{id}"),
                "shield-check",
                lang.t(if game.game_installed {
                    "updates.apply"
                } else {
                    "install.installGame"
                }),
                Kind::Main,
                Call::game("apply_update", id),
                free && !active,
                cx,
            );
            let mut card = self.now_card(id, title, detail, vec![toggle, apply], cx);
            if open {
                let rows = summary.changes.iter().take(200).map(|c| {
                    div()
                        .flex()
                        .gap(px(12.))
                        .child(txt(lang.label("updates.action", &c.action), 12., LEAF).w(px(90.)))
                        .child(txt(c.path.clone(), 12., SUB).min_w_0().truncate())
                });
                card = card.child(
                    div()
                        .id(SharedString::from(format!("change-list-{id}")))
                        .max_h(px(200.))
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .children(rows),
                );
            }
            if active {
                card = card.child(txt(lang.t("updates.closeGameToApply"), 12., DIM));
            }
            return Some(card);
        }
        if let Some(resumable) = &game.resumable_download {
            let detail = lang.tf(
                "updates.pendingDownloadVersion",
                &[("version", &resumable.published_version.to_string())],
            );
            let resume = self.call_button(
                &format!("resume-{id}"),
                "download",
                lang.t("updates.resumeDownload"),
                Kind::Main,
                resumed,
                free && !active,
                cx,
            );
            return Some(self.now_card(id, title, detail, vec![resume], cx));
        }
        if game.game_installed && game.update_available() {
            let from = game.version.map_or_else(|| "—".into(), |v| v.to_string());
            let to = game
                .updates
                .as_ref()
                .and_then(|u| u.published_version)
                .map_or_else(|| "—".into(), |v| v.to_string());
            let detail = lang.tf("play.versionStep", &[("from", &from), ("to", &to)]);
            let only = self.call_button(
                &format!("prepare-{id}"),
                "download",
                lang.t("activity.downloadOnly"),
                Kind::Plain,
                Call::game("prepare", id),
                free && !active,
                cx,
            );
            let update = self.call_button(
                &format!("update-{id}"),
                "circle-arrow-up",
                lang.t("activity.update"),
                Kind::Main,
                download,
                free && !active,
                cx,
            );
            return Some(self.now_card(id, title, detail, vec![only, update], cx));
        }
        None
    }

    fn event(&self, event: &Activity, last: bool) -> Div {
        let lang = self.lang;
        let number = |name: &str| {
            event
                .params
                .get(name)
                .map(|v| v.to_string())
                .unwrap_or_default()
        };
        let (icon, text) = match event.kind.as_str() {
            "played" => (
                "monitor-play",
                lang.tf(
                    "activity.played",
                    &[(
                        "time",
                        &lang.duration(
                            event
                                .params
                                .get("seconds")
                                .and_then(|v| v.as_u64())
                                .unwrap_or(0),
                        ),
                    )],
                ),
            ),
            "updated" => (
                "circle-arrow-up",
                lang.tf(
                    "activity.updated",
                    &[("from", &number("from")), ("to", &number("to"))],
                ),
            ),
            "installed" => (
                "download",
                lang.tf("activity.installed", &[("version", &number("version"))]),
            ),
            "verified" => {
                let clean = number("matching") == number("files");
                let text = if clean {
                    lang.t("activity.verifiedClean")
                } else {
                    lang.tf(
                        "updates.verifyResult",
                        &[
                            ("matching", &number("matching")),
                            ("files", &number("files")),
                        ],
                    )
                };
                ("shield-check", text)
            }
            "repaired" => (
                "wrench",
                lang.tf("activity.repaired", &[("files", &number("files"))]),
            ),
            "uninstalled" => ("trash", lang.t("activity.uninstalled")),
            other => ("circle-check", other.to_string()),
        };
        let title =
            catalog::get(&event.game_id).map_or_else(|| event.game_id.clone(), |g| g.title.clone());
        div()
            .px(px(18.))
            .py(px(13.))
            .flex()
            .items_center()
            .gap(px(14.))
            .when(!last, |s| s.border_b_1().border_color(rgb(RULE)))
            .child(
                div()
                    .size(px(34.))
                    .rounded(px(9.))
                    .bg(rgb(OLIVE))
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .child(ic(icon, 16., LEAF)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(strong(title, 14., TXT))
                    .child(txt(text, 13., SUB)),
            )
            .child(txt(lang.date(event.at, true), 12., DIM))
    }

    pub fn activity(&mut self, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let lang = self.lang;
        let mut cards = Vec::new();
        let job = self.snap.job_running().cloned();
        if let Some(job) = &job {
            cards.push(self.job_card(job, cx));
        }
        let games: Vec<(String, GameState)> = self
            .snap
            .games
            .iter()
            // An automatic job gives way, so its game keeps its actions.
            .filter(|(id, _)| self.snap.user_job().and_then(|j| j.game_id.as_ref()) != Some(id))
            .map(|(id, g)| (id.clone(), g.clone()))
            .collect();
        for (id, game) in games {
            cards.extend(self.pending_card(&id, &game, cx));
        }
        if cards.is_empty() {
            let (icon, color, key) = if self.check_incomplete {
                ("circle-alert", AMBER, "activity.checkIncomplete")
            } else {
                ("circle-check", LIME, "activity.allUpToDate")
            };
            cards.push(
                panel()
                    .p(px(20.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(ic(icon, 20., color))
                    .child(strong(lang.t(key), 14., TXT)),
            );
        }
        let events = &self.snap.activity;
        let history = if events.is_empty() {
            panel()
                .p(px(20.))
                .child(txt(lang.t("activity.empty"), 14., SUB))
        } else {
            let count = events.len();
            let mut sorted: Vec<&Activity> = events.iter().collect();
            sorted.sort_by_key(|e| std::cmp::Reverse(e.at));
            panel().flex().flex_col().children(
                sorted
                    .into_iter()
                    .enumerate()
                    .map(|(i, e)| self.event(e, i + 1 == count)),
            )
        };
        let free = self.loaded
            && !self.sync.busy()
            && self.snap.user_job().is_none()
            && self.check.is_none();
        let check = if free {
            button(
                "check",
                "refresh-cw",
                lang.t("library.checkUpdates"),
                Kind::Plain,
                40.,
            )
            .on_click(on(cx, |this, window, cx| this.check_all(window, cx)))
            .into_any_element()
        } else {
            disabled(
                "refresh-cw",
                lang.t("library.checkUpdates"),
                Kind::Plain,
                40.,
            )
            .into_any_element()
        };
        let heading = |text: String| strong(text, 14., SUB);
        page(1640.)
            .p(px(36.))
            .gap(px(26.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .child(disp(lang.t("nav.activity"), 34., FontWeight::BOLD))
                    .child(check),
            )
            .child(columns(
                width,
                26.,
                div().child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(11.))
                        .child(heading(lang.t("activity.now")))
                        .children(cards),
                ),
                div().child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(11.))
                        .child(heading(lang.t("activity.history")))
                        .child(history),
                ),
            ))
            .child(txt(lang.t("updates.description"), 12., DIM))
            .into_any_element()
    }
}
