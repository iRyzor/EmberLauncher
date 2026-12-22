//! Guided setup: choose a location and runner, connect, then install.

use super::{Select, on, widgets::*};
use crate::{
    app::{Ember, Overlay},
    model::{Call, GameState, Step, catalog, wizard_step},
};
use gpui_kit::component::input::{Input, InputState, Textarea};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

#[derive(Clone, Copy, Default, PartialEq)]
pub enum Mode {
    /// A new library or Wine prefix.
    #[default]
    New,
    /// A new folder inside the current prefix.
    Folder,
    /// An installation that already exists.
    Existing,
}

#[derive(Default)]
pub struct Wizard {
    mode: Mode,
    /// Choosing a location again although one is already set.
    pub relocate: bool,
    /// A location was prepared in this wizard; it is not asked for again.
    pub prepared: bool,
}

impl Ember {
    pub fn open_wizard(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.wizard.mode = Mode::New;
        self.wizard.prepared = false;
        let suggested = self.snap.suggested_prefix.clone().unwrap_or_default();
        let runner = self
            .snap
            .games
            .get(id)
            .map(|g| g.runner.clone())
            .filter(|r| !r.is_empty())
            .unwrap_or_else(|| self.snap.runner.clone());
        let env = self.snap.env.clone();
        set(&self.inputs.location, suggested, window, cx);
        set(&self.inputs.wizard_runner, runner, window, cx);
        set(&self.inputs.wizard_root, String::new(), window, cx);
        set(&self.inputs.wizard_prefix, String::new(), window, cx);
        self.inputs
            .wizard_env
            .update(cx, |s, cx| s.set_value(env, window, cx));
    }

    /// The system folder picker; the path can always be typed instead.
    fn browse(
        &mut self,
        target: Entity<InputState>,
        smilegate: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(self.lang.t("install.chooseFolder").into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = chosen.await;
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok(Ok(Some(paths))) => {
                    if let Some(path) = paths.first().and_then(|p| p.to_str()) {
                        set(&target, path.into(), window, cx);
                        if smilegate {
                            this.derive_root(window, cx);
                        }
                    }
                }
                Ok(Ok(None)) => {}
                _ => {
                    this.show_error(crate::model::Msg::new("errors.folderPicker.failed"));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn path_field(
        &self,
        name: &'static str,
        label: String,
        input: &Entity<InputState>,
        smilegate: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let target = input.clone();
        labelled(
            label,
            div()
                .flex()
                .gap(px(8.))
                .child(
                    field(Input::new(input).appearance(false))
                        .flex_1()
                        .min_w_0(),
                )
                .child(
                    button(
                        name,
                        "folder-open",
                        self.lang.t("install.browse"),
                        Kind::Plain,
                        40.,
                    )
                    .on_click(on(cx, move |this, window, cx| {
                        this.browse(target.clone(), smilegate, window, cx)
                    })),
                ),
        )
    }

    fn submit_location(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let value = |i: &Entity<InputState>, cx: &App| i.read(cx).value().trim().to_string();
        let mut runner = value(&self.inputs.wizard_runner, cx);
        if self.snap.native_game {
            runner = self.snap.runner.clone();
        }
        let call = match self.wizard.mode {
            Mode::New => Call::game("bootstrap", id)
                .with("prefix", value(&self.inputs.location, cx))
                .with("runner", runner),
            Mode::Folder => Call::game("new_installation", id)
                .with("root", value(&self.inputs.wizard_root, cx))
                .with("runner", runner),
            Mode::Existing => {
                let mut call = Call::game("settings", id)
                    .with("root", value(&self.inputs.wizard_root, cx))
                    .with("runner", runner);
                if !self.snap.native_game {
                    call = call.with("env", self.inputs.wizard_env.read(cx).value().to_string());
                }
                call
            }
        };
        self.perform(call, window, cx);
    }

    fn location_step(&mut self, id: &str, cx: &mut Context<Self>) -> Div {
        let lang = self.lang;
        let native = self.snap.native_game;
        let has_prefix = self.snap.runtime_prefix.is_some();
        let mut modes = vec![(
            Mode::New,
            lang.t(if native {
                "install.modeNewLibrary"
            } else {
                "install.modeNewPrefix"
            }),
        )];
        // On Windows a new folder needs no existing prefix.
        if native || has_prefix {
            modes.push((Mode::Folder, lang.t("install.installInNewFolder")));
        }
        modes.push((Mode::Existing, lang.t("install.alreadyInstalled")));
        let choices =
            div()
                .flex()
                .flex_wrap()
                .gap(px(8.))
                .children(modes.into_iter().enumerate().map(|(i, (mode, label))| {
                    let selected = self.wizard.mode == mode;
                    press(("mode", i), label.clone())
                        .role(Role::RadioButton)
                        .px(px(12.))
                        .py(px(8.))
                        .rounded(px(9.))
                        .border_1()
                        .border_color(rgb(if selected { 0x7f9150 } else { 0x383b43 }))
                        .when(selected, |s| s.bg(rgb(OLIVE)))
                        .child(txt(label, 13., if selected { LIME } else { TXT }))
                        .on_click(on(cx, move |this, _, cx| {
                            this.wizard.mode = mode;
                            cx.notify();
                        }))
                }));
        let mut body = div().flex().flex_col().gap(px(14.)).child(choices);
        let mode = self.wizard.mode;
        body = body.child(txt(
            lang.t(match (mode, native) {
                (Mode::New, true) => "settings.nativeNewFolderDescription",
                (Mode::New, false) => "settings.wineRequiredBootstrap",
                (Mode::Folder, _) => "settings.newInstallationDescription",
                (Mode::Existing, true) => "settings.selectLibraryFolder",
                (Mode::Existing, false) => "settings.selectPrefixFolder",
            }),
            13.,
            SUB,
        ));
        body = match mode {
            Mode::New => body.child(self.path_field(
                "browse-location",
                lang.t("install.newFolder"),
                &self.inputs.location.clone(),
                false,
                cx,
            )),
            Mode::Folder => body.child(self.path_field(
                "browse-folder",
                lang.t("install.newSmilegateFolder"),
                &self.inputs.wizard_root.clone(),
                false,
                cx,
            )),
            Mode::Existing => {
                if !native {
                    body = body.child(self.path_field(
                        "browse-prefix",
                        lang.t("settings.winePrefix"),
                        &self.inputs.wizard_prefix.clone(),
                        true,
                        cx,
                    ));
                }
                body.child(self.path_field(
                    "browse-root",
                    lang.t("settings.smilegateFolder"),
                    &self.inputs.wizard_root.clone(),
                    false,
                    cx,
                ))
            }
        };
        if !native {
            let current = self.inputs.wizard_runner.read(cx).value().to_string();
            let select = self.select(
                Select {
                    id: "wizard-runner".into(),
                    label: lang.t("settings.wineVersion"),
                    choices: self.runner_choices(&current),
                    selected: current,
                    width: 240.,
                },
                |this, v, window, cx| set(&this.inputs.wizard_runner, v, window, cx),
                cx,
            );
            body = body.child(labelled(
                lang.t("settings.wineVersion"),
                div().flex().items_start().gap(px(8.)).child(select).child(
                    field(Input::new(&self.inputs.wizard_runner).appearance(false))
                        .flex_1()
                        .min_w_0(),
                ),
            ));
            if mode == Mode::Existing {
                body = body.child(labelled(
                    lang.t("settings.envVariables"),
                    Textarea::new(&self.inputs.wizard_env),
                ));
            }
        }
        let path = match mode {
            Mode::New => &self.inputs.location,
            _ => &self.inputs.wizard_root,
        };
        let refusal = self.refusal(
            self.snap.any_active(),
            "errors.install.closeGameBeforeChangeInstall",
        );
        let ready = !path.read(cx).value().trim().is_empty() && refusal.is_none();
        let label = lang.t(match mode {
            Mode::New => "install.prepareInstall",
            Mode::Folder => "install.selectNewDestination",
            Mode::Existing => "install.useInstallation",
        });
        let id = id.to_string();
        body.children(refusal.map(|r| txt(r, 12., DIM)))
            .child(div().flex().justify_end().child(if ready {
                button("wizard-next", "arrow-right", label, Kind::Main, 40.)
                    .on_click(on(cx, move |this, window, cx| {
                        this.submit_location(&id, window, cx)
                    }))
                    .into_any_element()
            } else {
                disabled("arrow-right", label, Kind::Main, 40.).into_any_element()
            }))
    }

    pub fn wizard_view(&mut self, id: &str, cx: &mut Context<Self>) -> AnyElement {
        let lang = self.lang;
        let info = catalog::get(id);
        let title = info.map(|g| g.title.clone()).unwrap_or_default();
        let game = self.snap.games.get(id).cloned().unwrap_or_default();
        let job = self.snap.job_running().cloned();
        let preparing = job.as_ref().filter(|j| j.kind == "bootstrap");
        let installing = job
            .as_ref()
            .filter(|j| j.game_id.as_deref() == Some(id) && !j.automatic);
        let step = wizard_step(
            &game,
            self.snap.connected,
            preparing.is_some(),
            self.wizard.relocate,
            self.wizard.prepared,
        );
        let steps = [
            (Step::Location, "install.prepareLocation"),
            (Step::Connect, "auth.connectAccount"),
            (Step::Install, "install.downloadAndPlay"),
        ];
        let header = div()
            .flex()
            .flex_wrap()
            .gap(px(18.))
            .children(steps.iter().enumerate().map(|(i, (s, key))| {
                let current = *s == step;
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .size(px(26.))
                            .rounded_full()
                            .bg(rgb(if current { LIME } else { 0x2b3423 }))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(strong(
                                (i + 1).to_string(),
                                12.,
                                if current { INK } else { LIME },
                            )),
                    )
                    .child(txt(lang.t(key), 13., if current { TXT } else { DIM }))
            }));
        let mut content = div()
            .flex()
            .flex_col()
            .gap(px(18.))
            .child(disp(
                lang.tf("install.title", &[("game", &title)]),
                25.,
                FontWeight::BOLD,
            ))
            .child(header);
        if let Some(job) = preparing {
            content = content
                .child(txt(self.step_text(job), 14., SUB))
                .child(bar(job.progress.as_ref().map_or(0.3, |p| p.fraction()), 6.));
        } else {
            if let Some(error) = self.error.clone() {
                content = content.child(txt(lang.msg(&error), 13., DANGER));
            } else if let Some(error) = self
                .snap
                .job
                .as_ref()
                .filter(|j| {
                    !j.running && (j.kind == "bootstrap" || j.game_id.as_deref() == Some(id))
                })
                .and_then(|j| j.error.clone())
            {
                content = content.child(txt(lang.msg(&error), 13., DANGER));
                if error.key == "errors.stove.termsRequired" {
                    let game_id = id.to_string();
                    content = content.child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(8.))
                            .child(
                                button(
                                    "wizard-terms",
                                    "external-link",
                                    lang.t("terms.accept"),
                                    Kind::Plain,
                                    34.,
                                )
                                .on_click(on(cx, move |this, _, cx| this.open_terms(&game_id, cx))),
                            )
                            .child(
                                button(
                                    "wizard-retry",
                                    "refresh-cw",
                                    lang.t("terms.retry"),
                                    Kind::Plain,
                                    34.,
                                )
                                .on_click(on(cx, |this, window, cx| this.retry(window, cx))),
                            ),
                    );
                }
            }
            content = content.child(match step {
                Step::Location => self.location_step(id, cx),
                Step::Connect => div()
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .child(txt(lang.t("install.locationPrepared"), 14., SUB))
                    .child(
                        div().flex().justify_end().child(
                            button(
                                "wizard-connect",
                                "scan-line",
                                lang.t("auth.connectWithQr"),
                                Kind::Main,
                                40.,
                            )
                            .on_click(on(cx, |this, window, cx| this.login(window, cx))),
                        ),
                    ),
                Step::Install => self.install_step(id, &game, installing.is_some(), cx),
                Step::Done => {
                    let game_id = id.to_string();
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(14.))
                        .child(txt(lang.tf("notify.ready", &[("game", &title)]), 14., SUB))
                        .child(
                            div().flex().justify_end().child(
                                button(
                                    "wizard-play",
                                    "play",
                                    lang.t("library.playNow"),
                                    Kind::Main,
                                    40.,
                                )
                                .on_click(on(cx, move |this, window, cx| {
                                    this.play(&game_id, window, cx)
                                })),
                            ),
                        )
                }
            });
        }
        let content = content.child(
            self.close_button(34., cx)
                .absolute()
                .top(px(12.))
                .right(px(12.)),
        );
        let focus = self.overlay_focus.clone();
        self.dialog("wizard", 680., content, &focus, cx)
            .into_any_element()
    }

    fn install_step(
        &mut self,
        id: &str,
        game: &GameState,
        installing: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let lang = self.lang;
        let mut body = div().flex().flex_col().gap(px(14.));
        if let Some(directory) = &game.game_directory {
            body = body.child(txt(directory.clone(), 13., SUB));
        }
        if installing {
            let progress = self.primary_button(id, true, cx);
            return body.child(progress);
        }
        let free = self.refusal(false, "").is_none();
        let refused = self.refusal(
            self.snap.any_active(),
            "errors.processes.closeGameBeforeModify",
        );
        let repair = game.resumable_repair;
        let (install, deps) = (id.to_string(), id.to_string());
        body.child(
            div()
                .flex()
                .flex_wrap()
                .justify_end()
                .items_center()
                .gap(px(10.))
                .children(refused.clone().map(|r| txt(r, 12., DIM)))
                .child(
                    link("wizard-change", lang.t("install.changeLocation")).on_click(on(
                        cx,
                        |this, _, cx| {
                            this.wizard.relocate = true;
                            this.wizard.prepared = false;
                            cx.notify();
                        },
                    )),
                )
                .when(self.snap.runtime_prefix.is_some(), |s| {
                    let label = lang.t("runtime.prepareDependencies");
                    s.child(if refused.is_none() {
                        button("wizard-deps", "wrench", label, Kind::Plain, 40.)
                            .on_click(on(cx, move |this, window, cx| {
                                this.game_call("prepare_dependencies", &deps, window, cx)
                            }))
                            .into_any_element()
                    } else {
                        disabled("wrench", label, Kind::Plain, 40.).into_any_element()
                    })
                })
                .child(if free {
                    button(
                        "wizard-install",
                        "download",
                        lang.t("install.installGame"),
                        Kind::Main,
                        40.,
                    )
                    .on_click(on(cx, move |this, window, cx| {
                        let call = Call::game("update", &install)
                            .with("launch", false)
                            .with("repair", repair);
                        this.overlay = Some(Overlay::Wizard(install.clone()));
                        this.perform(call, window, cx)
                    }))
                    .into_any_element()
                } else {
                    disabled("download", lang.t("install.installGame"), Kind::Main, 40.)
                        .into_any_element()
                }),
        )
    }
}

fn set(input: &Entity<InputState>, value: String, window: &mut Window, cx: &mut Context<Ember>) {
    input.update(cx, |s, cx| s.set_value(value, window, cx));
}
