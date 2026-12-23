//! Settings page, per-game options sheet and account sheet.

use super::{Select, on, widgets::*};
use crate::{
    app::{Ember, Overlay},
    links,
    model::{Call, catalog},
    shell::shortcut,
};
use gpui_kit::component::Disableable as _;
use gpui_kit::component::input::{Input, Textarea};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::json;

fn section(title: String, rows: Vec<Div>) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(11.))
        .child(disp(title, 18., FontWeight::SEMIBOLD))
        .child(panel().flex().flex_col().children(rows))
}

fn group(title: String, rows: Vec<AnyElement>) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(9.))
        .child(strong(title, 13., SUB))
        .child(panel().flex().flex_col().children(rows))
}

impl Ember {
    fn preference(
        &mut self,
        name: &str,
        value: serde_json::Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut payload = json!({});
        payload[name] = value;
        self.call("preferences", payload, window, cx);
    }

    /// Runner choices, keeping a custom path that is in use.
    pub fn runner_choices(&self, current: &str) -> Vec<(String, String)> {
        let mut choices: Vec<(String, String)> = self
            .snap
            .runners
            .iter()
            .map(|r| {
                let kind = if r.kind == "proton" { "Proton" } else { "Wine" };
                (r.path.clone(), format!("{kind} · {}", r.name))
            })
            .collect();
        if !current.is_empty() && !choices.iter().any(|(p, _)| p == current) {
            choices.push((current.into(), current.into()));
        }
        choices
    }

    fn preference_switch(
        &self,
        id: &'static str,
        name: &'static str,
        label: String,
        checked: bool,
        cx: &mut Context<Self>,
    ) -> gpui_kit::component::switch::Switch {
        self.switch(
            id,
            label,
            checked,
            move |this, v, window, cx| this.preference(name, v.into(), window, cx),
            cx,
        )
    }

    pub fn remember_switch(&self, cx: &mut Context<Self>) -> gpui_kit::component::switch::Switch {
        self.switch(
            "remember",
            self.lang.t("settings.rememberSession"),
            self.snap.remember_session,
            |this, v, window, cx| {
                this.call(
                    "account_settings",
                    json!({"remember_session": v}),
                    window,
                    cx,
                )
            },
            cx,
        )
    }

    fn general_section(&mut self, cx: &mut Context<Self>) -> Div {
        let lang = self.lang;
        let preferences = self.snap.preferences.clone();
        let language = self.select(
            Select {
                id: "language".into(),
                label: lang.t("settings.language"),
                choices: vec![
                    ("system".into(), lang.t("settings.languageSystem")),
                    ("en".into(), "English".into()),
                    ("es".into(), "Español".into()),
                ],
                selected: preferences.language.clone(),
                width: 190.,
            },
            |this, v, window, cx| this.preference("language", v.into(), window, cx),
            cx,
        );
        let on_start = lang.t("settings.checkOnStart");
        let notifications = lang.t("settings.notifications");
        let minimize = lang.t("settings.minimizeOnPlay");
        section(
            lang.t("settings.general"),
            vec![
                row(
                    lang.t("settings.language"),
                    lang.t("settings.languageDescription"),
                    language,
                    false,
                ),
                row(
                    on_start.clone(),
                    lang.t("settings.checkOnStartHint"),
                    self.preference_switch(
                        "pref-check",
                        "check_on_start",
                        on_start,
                        preferences.check_on_start,
                        cx,
                    ),
                    false,
                ),
                row(
                    notifications.clone(),
                    lang.t("settings.notificationsHint"),
                    self.preference_switch(
                        "pref-notify",
                        "notifications",
                        notifications,
                        preferences.notifications,
                        cx,
                    ),
                    false,
                ),
                row(
                    minimize.clone(),
                    lang.t("settings.minimizeOnPlayHint"),
                    self.preference_switch(
                        "pref-minimize",
                        "minimize_on_play",
                        minimize,
                        preferences.minimize_on_play,
                        cx,
                    ),
                    true,
                ),
            ],
        )
    }

    fn disconnect_refusal(&self) -> Option<String> {
        self.refusal(
            self.snap.any_active(),
            "errors.session.closeGameBeforeDisconnect",
        )
    }

    fn account_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let lang = self.lang;
        if self.snap.connected {
            let label = lang.t("settings.disconnect");
            if self.disconnect_refusal().is_some() {
                return disabled("log-out", label, Kind::Plain, 38.).into_any_element();
            }
            button("disconnect", "log-out", label, Kind::Plain, 38.)
                .on_click(on(cx, |this, window, cx| {
                    this.call("logout", json!({}), window, cx)
                }))
                .into_any_element()
        } else {
            button(
                "connect",
                "scan-line",
                lang.t("auth.signInWithQr"),
                Kind::Plain,
                38.,
            )
            .on_click(on(cx, |this, window, cx| this.login(window, cx)))
            .into_any_element()
        }
    }

    fn account_rows(&mut self, cx: &mut Context<Self>) -> Vec<Div> {
        let lang = self.lang;
        let connected = self.snap.connected;
        let remember = self.snap.remember_session;
        let session = self.refusal(
            self.snap.any_active(),
            "errors.session.closeGameBeforeSwitch",
        );
        let explained = |detail: String, reason: &Option<String>| match reason {
            Some(reason) => format!("{detail} {reason}").trim().to_string(),
            None => detail,
        };
        let mut rows = vec![row(
            lang.t("settings.rememberSession"),
            explained(
                if remember {
                    format!(
                        "{} {}",
                        lang.t("settings.vaultTokenNotice"),
                        lang.t("settings.rememberHint")
                    )
                } else {
                    lang.t("settings.memoryOnlyNotice")
                },
                &session,
            ),
            self.remember_switch(cx).disabled(session.is_some()),
            false,
        )];
        if connected {
            let busy = self.refusal(false, "");
            let label = lang.t("settings.renewSession");
            let renew = if busy.is_some() {
                disabled("refresh-cw", label, Kind::Plain, 38.).into_any_element()
            } else {
                button("renew", "refresh-cw", label, Kind::Plain, 38.)
                    .on_click(on(cx, |this, window, cx| {
                        this.call("renew_session", json!({}), window, cx)
                    }))
                    .into_any_element()
            };
            rows.push(row(
                lang.t("settings.sessionRenewalTitle"),
                explained(lang.t("settings.renewDescription"), &busy),
                renew,
                false,
            ));
        }
        if remember && !connected {
            let label = lang.t("common.retry");
            let restore = if session.is_some() {
                disabled("refresh-cw", label, Kind::Plain, 38.).into_any_element()
            } else {
                button("restore", "refresh-cw", label, Kind::Plain, 38.)
                    .on_click(on(cx, |this, window, cx| {
                        this.call("restore_session", json!({"retry": true}), window, cx)
                    }))
                    .into_any_element()
            };
            rows.push(row(
                lang.t("settings.restoreSavedSession"),
                session.clone().unwrap_or_default(),
                restore,
                false,
            ));
        }
        let state = lang.t(if connected {
            "settings.sessionConnected"
        } else {
            "settings.accountNotConnected"
        });
        let refused = connected.then(|| self.disconnect_refusal()).flatten();
        rows.push(row(
            lang.t("account.stoveAccount"),
            explained(state, &refused),
            self.account_button(cx),
            true,
        ));
        rows
    }

    /// Saves the general folder, runner and environment.
    fn save_defaults(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.snap.games.keys().next().cloned() else {
            return;
        };
        let value = |i: &Entity<gpui_kit::component::input::InputState>, cx: &App| {
            i.read(cx).value().trim().to_string()
        };
        let mut root = value(&self.inputs.root, cx);
        let prefix = value(&self.inputs.prefix, cx);
        // A changed prefix implies its standard Smilegate folder.
        if !prefix.is_empty()
            && Some(prefix.as_str()) != self.snap.runtime_prefix.as_deref()
            && root == self.snap.root
        {
            root = format!("{}/drive_c/Smilegate", prefix.trim_end_matches('/'));
        }
        let mut call = Call::game("settings", &id)
            .with("root", root)
            .with("runner", value(&self.inputs.runner, cx));
        if !self.snap.native_game {
            call = call.with("env", self.inputs.env.read(cx).value().to_string());
        }
        self.perform(call, window, cx);
    }

    fn runtime_section(&mut self, cx: &mut Context<Self>) -> Div {
        let lang = self.lang;
        let native = self.snap.native_game;
        let current = self.inputs.runner.read(cx).value().to_string();
        let mut body = panel().p(px(20.)).flex().flex_col().gap(px(16.));
        if !native {
            let select = self.select(
                Select {
                    id: "default-runner".into(),
                    label: lang.t("settings.wineVersion"),
                    choices: self.runner_choices(&current),
                    selected: current,
                    width: 280.,
                },
                |this, v, window, cx| {
                    this.inputs
                        .runner
                        .update(cx, |s, cx| s.set_value(v, window, cx))
                },
                cx,
            );
            body = body
                .child(labelled(lang.t("settings.wineVersion"), select))
                .child(labelled(
                    lang.t("settings.wineExecutable"),
                    field(Input::new(&self.inputs.runner).appearance(false)),
                ))
                .child(labelled(
                    lang.t("settings.winePrefix"),
                    field(Input::new(&self.inputs.prefix).appearance(false)),
                ));
        }
        body = body.child(labelled(
            lang.t("settings.smilegateFolder"),
            field(Input::new(&self.inputs.root).appearance(false)),
        ));
        if !native {
            body = body
                .child(labelled(
                    lang.t("settings.envVariables"),
                    Textarea::new(&self.inputs.env),
                ))
                .child(txt(
                    format!(
                        "{} {}",
                        lang.t("settings.envOnePerLine"),
                        lang.t("settings.envAppliesToAll")
                    ),
                    12.,
                    DIM,
                ));
        }
        let refusal = self.refusal(
            self.snap.any_active(),
            "errors.settings.closeGameBeforePaths",
        );
        let save = if refusal.is_some() {
            disabled("circle-check", lang.t("settings.save"), Kind::Main, 40.).into_any_element()
        } else {
            button(
                "save-defaults",
                "circle-check",
                lang.t("settings.save"),
                Kind::Main,
                40.,
            )
            .on_click(on(cx, |this, window, cx| this.save_defaults(window, cx)))
            .into_any_element()
        };
        body = body.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .child(
                    txt(
                        refusal.unwrap_or_else(|| lang.t("errors.settings.closeGameBeforePaths")),
                        12.,
                        DIM,
                    )
                    .flex_1(),
                )
                .child(save),
        );
        div()
            .flex()
            .flex_col()
            .gap(px(11.))
            .child(disp(
                lang.t(if native {
                    "settings.gameLocation"
                } else {
                    "settings.wineSection"
                }),
                18.,
                FontWeight::SEMIBOLD,
            ))
            .child(body)
    }

    fn installations_section(&mut self, cx: &mut Context<Self>) -> Div {
        let lang = self.lang;
        let games: Vec<(String, Option<String>, bool)> = self
            .snap
            .games
            .iter()
            .map(|(id, g)| (id.clone(), g.game_directory.clone(), g.game_installed))
            .collect();
        let count = games.len();
        let refusal = self.refusal(
            self.snap.any_active(),
            "errors.install.closeGameBeforeChangeInstall",
        );
        let rows = games
            .into_iter()
            .enumerate()
            .map(|(i, (id, directory, installed))| {
                let title = catalog::get(&id).map_or_else(|| id.clone(), |g| g.title.clone());
                let mut detail = directory
                    .filter(|_| installed)
                    .unwrap_or_else(|| lang.t("settings.gameNotInstalled"));
                let label = lang.t(if installed {
                    "install.installElsewhere"
                } else {
                    "install.installGame"
                });
                let control = match &refusal {
                    Some(reason) => {
                        detail = format!("{detail} · {reason}");
                        disabled("folder-open", label, Kind::Plain, 36.).into_any_element()
                    }
                    None => button(
                        SharedString::from(format!("setup-{id}")),
                        "folder-open",
                        label,
                        Kind::Plain,
                        36.,
                    )
                    .on_click(on(cx, move |this, window, cx| {
                        this.wizard.relocate = true;
                        this.open(Overlay::Wizard(id.clone()), window, cx)
                    }))
                    .into_any_element(),
                };
                row(title, detail, control, i + 1 == count)
            })
            .collect();
        section(lang.t("settings.gameInstallation"), rows)
    }

    pub fn settings(&mut self, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let lang = self.lang;
        let general = self.general_section(cx);
        let account_rows = self.account_rows(cx);
        let installations = self.installations_section(cx);
        let runtime = self.runtime_section(cx);
        let about = panel()
            .p(px(20.))
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(strong(
                format!("Ember Launcher {} · Beta", env!("CARGO_PKG_VERSION")),
                14.,
                TXT,
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(txt(lang.t("about.developedBy"), 13., SUB))
                    .child(
                        press("creator", lang.t("about.githubProfileLabel"))
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .px(px(4.))
                            .rounded(px(6.))
                            .child(txt("Ryzor", 13., LEAF))
                            .child(ic("external-link", 12., LEAF))
                            .on_click(on(cx, |this, _, cx| {
                                this.open_link(
                                    Some(links::CREATOR),
                                    "errors.browser.openFailed",
                                    cx,
                                )
                            })),
                    ),
            )
            .child(txt(lang.t("about.standaloneDisclaimer"), 13., DIM));
        let account = section(lang.t("settings.account"), account_rows);
        let wide = width >= TWO_COLUMNS;
        page(if wide { 1640. } else { 972. })
            .p(px(36.))
            .gap(px(24.))
            .child(disp(lang.t("nav.settings"), 34., FontWeight::BOLD))
            .child(columns(
                width,
                24.,
                div().child(general).child(account),
                div().child(installations).child(runtime),
            ))
            .child(about)
            .into_any_element()
    }

    // ---- account sheet ----

    pub fn account_view(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let rows = self.account_rows(cx);
        let body = div()
            .size_full()
            .flex()
            .flex_col()
            .child(self.sheet_head(self.lang.t("account.stoveAccount"), cx))
            .child(
                div()
                    .id("account-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(px(24.))
                    .child(panel().flex().flex_col().children(rows)),
            );
        self.sheet(480., body, cx)
    }

    // ---- options sheet ----

    pub fn load_options(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let env = self
            .snap
            .games
            .get(id)
            .and_then(|g| g.env_override.clone())
            .unwrap_or_else(|| self.snap.env.clone());
        self.inputs
            .option_env
            .update(cx, |s, cx| s.set_value(env, window, cx));
    }

    #[allow(clippy::too_many_arguments)]
    fn action_row(
        &self,
        name: &'static str,
        icon: &str,
        title: String,
        detail: String,
        danger: bool,
        last: bool,
        enabled: bool,
        run: impl Fn(&mut Ember, &mut Window, &mut Context<Ember>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let color = if danger { DANGER } else { 0x9fb37a };
        let content = div()
            .px(px(16.))
            .py(px(12.))
            .flex()
            .items_center()
            .gap(px(14.))
            .child(ic(icon, 17., color))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        txt(title.clone(), 14., if danger { DANGER } else { TXT })
                            .font_weight(FontWeight::MEDIUM),
                    )
                    .child(txt(detail, 12., DIM)),
            );
        let line = div().when(!last, |s| s.border_b_1().border_color(rgb(RULE)));
        if !enabled {
            return line.opacity(0.45).child(content).into_any_element();
        }
        line.child(
            press(name, title)
                .rounded(px(11.))
                .hover(|s| s.bg(rgb(0x202226)))
                .child(content)
                .on_click(on(cx, run)),
        )
        .into_any_element()
    }

    fn overrides(
        &mut self,
        id: &str,
        overrides: serde_json::Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let call = Call::game("settings", id).with("overrides", overrides);
        self.perform(call, window, cx);
    }

    pub fn options(&mut self, id: &str, cx: &mut Context<Self>) -> AnyElement {
        let lang = self.lang;
        let Some(game) = self.snap.games.get(id).cloned() else {
            return self.sheet(480., div(), cx);
        };
        let title = catalog::get(id).map_or_else(|| id.into(), |g| g.title.clone());
        let free = !self.sync.busy() && self.snap.user_job().is_none();
        let active = game.game_running || game.game_starting || game.stopping();
        let locked = self.refusal(active, "errors.settings.closeGameBeforePaths");
        let installed = game.game_installed;
        let mut groups = Vec::new();

        if !self.snap.native_game {
            let current = game.runner_override.clone().unwrap_or_default();
            let mut choices = vec![(String::new(), lang.t("options.useDefault"))];
            choices.extend(self.runner_choices(&current));
            let general = self
                .snap
                .runners
                .iter()
                .find(|r| r.path == self.snap.runner)
                .map_or_else(|| self.snap.runner.clone(), |r| r.name.clone());
            let game_id = id.to_string();
            let select = match &locked {
                Some(_) => {
                    let current = choices
                        .iter()
                        .find(|(v, _)| *v == current)
                        .map_or_else(String::new, |(_, l)| l.clone());
                    field(txt(current, 13., TXT).px(px(7.)).truncate())
                        .w(px(190.))
                        .flex_none()
                        .opacity(0.45)
                }
                None => self.select(
                    Select {
                        id: "game-runner".into(),
                        label: lang.t("options.runner"),
                        choices,
                        selected: current,
                        width: 190.,
                    },
                    move |this, v, window, cx| {
                        let runner = if v.is_empty() {
                            serde_json::Value::Null
                        } else {
                            v.into()
                        };
                        this.overrides(&game_id, json!({"runner": runner}), window, cx)
                    },
                    cx,
                ),
            };
            let own_env = game.env_override.is_some();
            let label = lang.t("options.edit");
            let edit = if locked.is_some() {
                disabled("terminal", label, Kind::Plain, 36.).into_any_element()
            } else {
                button("env-edit", "terminal", label, Kind::Plain, 36.)
                    .on_click(on(cx, |this, _, cx| {
                        this.env_editing = !this.env_editing;
                        cx.notify();
                    }))
                    .into_any_element()
            };
            let mut rows = vec![
                row(
                    lang.t("options.runner"),
                    locked.clone().unwrap_or_else(|| {
                        lang.tf("options.defaultRunnerIs", &[("runner", &general)])
                    }),
                    select,
                    false,
                )
                .into_any_element(),
                row(
                    lang.t("settings.envVariables"),
                    locked.clone().unwrap_or_else(|| {
                        lang.t(if own_env {
                            "options.ownEnv"
                        } else {
                            "options.noOwnEnv"
                        })
                    }),
                    edit,
                    true,
                )
                .into_any_element(),
            ];
            if self.env_editing && locked.is_none() {
                let (save, reset) = (id.to_string(), id.to_string());
                rows.push(
                    div()
                        .px(px(16.))
                        .pb(px(14.))
                        .flex()
                        .flex_col()
                        .gap(px(10.))
                        .child(Textarea::new(&self.inputs.option_env))
                        .child(txt(lang.t("settings.envOnePerLine"), 12., DIM))
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap(px(8.))
                                .child(
                                    button(
                                        "env-save",
                                        "circle-check",
                                        lang.t("settings.save"),
                                        Kind::Main,
                                        34.,
                                    )
                                    .on_click(on(
                                        cx,
                                        move |this, window, cx| {
                                            let env =
                                                this.inputs.option_env.read(cx).value().to_string();
                                            this.env_editing = false;
                                            this.overrides(&save, json!({"env": env}), window, cx)
                                        },
                                    )),
                                )
                                .child(
                                    button(
                                        "env-default",
                                        "refresh-cw",
                                        lang.t("settings.useDefaultEnv"),
                                        Kind::Plain,
                                        34.,
                                    )
                                    .on_click(on(
                                        cx,
                                        move |this, window, cx| {
                                            this.env_editing = false;
                                            this.overrides(&reset, json!({"env": null}), window, cx)
                                        },
                                    )),
                                ),
                        )
                        .into_any_element(),
                );
            }
            groups.push(group(lang.t("options.howItRuns"), rows));
        }

        let auto_label = lang.t("options.autoUpdate");
        let auto_id = id.to_string();
        let auto = self.switch(
            "auto-update",
            auto_label.clone(),
            game.auto_update,
            move |this, v, window, cx| {
                this.overrides(&auto_id, json!({"auto_update": v}), window, cx)
            },
            cx,
        );
        groups.push(group(
            lang.t("activity.updates"),
            vec![row(auto_label, lang.t("options.autoUpdateHint"), auto, true).into_any_element()],
        ));

        let ready = free && !active && installed;
        let repairable = free && !active && game.repairable();
        let in_use = self.refusal(active, "errors.processes.closeGameBeforeModify");
        let shared_prefix = self.refusal(
            self.snap.any_active(),
            "errors.processes.closeGameBeforeModify",
        );
        let relocation = self.refusal(
            self.snap.any_active(),
            "errors.install.closeGameBeforeChangeInstall",
        );
        let hint =
            |refusal: &Option<String>, key: &str| refusal.clone().unwrap_or_else(|| lang.t(key));
        let ids = || id.to_string();
        let (verify, repair, deps, folder, location) = (ids(), ids(), ids(), ids(), ids());
        let mut rows = vec![
            self.action_row(
                "verify",
                "shield-check",
                lang.t("options.verify"),
                hint(&in_use, "options.verifyHint"),
                false,
                false,
                ready,
                move |this, window, cx| {
                    this.overlay = None;
                    this.restore_focus(window, cx);
                    this.game_call("verify", &verify, window, cx)
                },
                cx,
            ),
            self.action_row(
                "repair",
                "wrench",
                lang.t("options.repair"),
                hint(&in_use, "options.repairHint"),
                false,
                false,
                repairable,
                move |this, window, cx| {
                    if !this.snap.connected {
                        this.login(window, cx);
                        return;
                    }
                    let call = Call::game("update", &repair)
                        .with("launch", false)
                        .with("repair", true);
                    this.overlay = None;
                    this.restore_focus(window, cx);
                    this.perform(call, window, cx)
                },
                cx,
            ),
            self.action_row(
                "dependencies",
                "settings",
                lang.t("runtime.prepareDependencies"),
                hint(&shared_prefix, "settings.webview2Description"),
                false,
                false,
                shared_prefix.is_none() && self.snap.runtime_prefix.is_some(),
                move |this, window, cx| {
                    this.overlay = None;
                    this.restore_focus(window, cx);
                    this.game_call("prepare_dependencies", &deps, window, cx)
                },
                cx,
            ),
            self.action_row(
                "open-folder",
                "folder-open",
                lang.t("options.openFolder"),
                lang.t("options.openFolderHint"),
                false,
                false,
                installed,
                move |this, window, cx| this.game_call("open_folder", &folder, window, cx),
                cx,
            ),
        ];
        if shortcut::supported() {
            let game_id = id.to_string();
            rows.push(self.action_row(
                "shortcut",
                "monitor-play",
                lang.t("options.shortcut"),
                lang.t("options.shortcutHint"),
                false,
                false,
                true,
                move |this, _, cx| {
                    this.overlay = None;
                    this.create_shortcut(&game_id, cx);
                },
                cx,
            ));
        }
        rows.push(self.action_row(
            "relocate",
            "download",
            lang.t("install.installElsewhere"),
            relocation.clone().unwrap_or_else(|| {
                game.game_directory
                    .clone()
                    .unwrap_or_else(|| lang.t("settings.gameNotInstalled"))
            }),
            false,
            true,
            relocation.is_none(),
            move |this, window, cx| {
                this.wizard.relocate = true;
                this.open(Overlay::Wizard(location.clone()), window, cx)
            },
            cx,
        ));
        groups.push(group(lang.t("options.maintenance"), rows));

        if installed {
            groups.push(self.uninstall_group(id, &game, free && !active, in_use, cx));
        }

        let body = div()
            .size_full()
            .flex()
            .flex_col()
            .child(self.sheet_head(title, cx))
            .child(
                div()
                    .id("options-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.sheet_scroll)
                    .p(px(24.))
                    .flex()
                    .flex_col()
                    .gap(px(22.))
                    .children(groups),
            );
        self.sheet(480., body, cx)
    }

    /// Writes the shortcut off the UI thread: it may wait for another program.
    fn create_shortcut(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(game) = catalog::get(id) else {
            return;
        };
        let done = cx
            .background_executor()
            .spawn(async move { shortcut::create(game) });
        cx.spawn(async move |this, cx| {
            let result = done.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(()) => this.say(this.lang.t("options.shortcutDone"), None, cx),
                Err(_) => {
                    this.show_error(crate::model::Msg::new("errors.shortcut.failed"));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Uninstalling needs no session, no pending update and the path confirmed.
    fn uninstall_group(
        &mut self,
        id: &str,
        game: &crate::model::GameState,
        free: bool,
        in_use: Option<String>,
        cx: &mut Context<Self>,
    ) -> Div {
        let lang = self.lang;
        let pending = game.prepared || game.recovery_needed;
        let path = game.game_directory.clone().unwrap_or_default();
        let enabled = free && !self.snap.connected && !pending && !path.is_empty();
        let mut rows = vec![self.action_row(
            "uninstall",
            "trash",
            lang.t("settings.uninstallGame"),
            in_use.unwrap_or_else(|| lang.t("uninstall.description")),
            true,
            true,
            enabled,
            |this, _, cx| {
                this.uninstall_confirm = true;
                // The confirmation is added below the fold.
                this.sheet_scroll.scroll_to_bottom();
                cx.notify();
            },
            cx,
        )];
        let explain = |text: String| {
            div()
                .px(px(16.))
                .pb(px(14.))
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(txt(text, 13., SUB))
        };
        if self.snap.connected {
            rows.push(
                explain(lang.t("errors.uninstall.closeGameAndDisconnect"))
                    .child(div().flex().child(self.account_button(cx)))
                    .into_any_element(),
            );
        } else if pending {
            rows.push(explain(lang.t("errors.uninstall.finishPendingUpdate")).into_any_element());
        } else if self.uninstall_confirm && enabled {
            let (game_id, confirmed) = (id.to_string(), path.clone());
            rows.push(
                explain(lang.t("uninstall.confirmQuestion"))
                    .child(txt(path, 12., TXT))
                    .child(txt(lang.t("uninstall.keepsLibrary"), 12., DIM))
                    .child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .child(
                                button(
                                    "uninstall-cancel",
                                    "x",
                                    lang.t("common.cancel"),
                                    Kind::Plain,
                                    34.,
                                )
                                .on_click(on(cx, |this, _, cx| {
                                    this.uninstall_confirm = false;
                                    cx.notify();
                                })),
                            )
                            .child(
                                button(
                                    "uninstall-confirm",
                                    "trash",
                                    lang.t("uninstall.confirm"),
                                    Kind::Plain,
                                    34.,
                                )
                                .bg(rgb(0x5a2a26))
                                .on_click(on(
                                    cx,
                                    move |this, window, cx| {
                                        this.uninstall_confirm = false;
                                        let call = Call::game("uninstall", &game_id)
                                            .with("path", confirmed.clone())
                                            .with("confirmed", true);
                                        this.perform(call, window, cx)
                                    },
                                )),
                            ),
                    )
                    .into_any_element(),
            );
        }
        group(lang.t("options.remove"), rows)
    }
}
