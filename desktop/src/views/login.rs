//! QR sign-in and the experimental game confirmation.

use super::{on, widgets::*};
use crate::app::Ember;
use crate::model::catalog;
use base64::Engine as _;
use gpui_kit::component::Disableable as _;
use gpui_kit::*;
use std::sync::Arc;

/// The engine's PNG, given as base64 or as a data URL.
fn decode_qr(image: &str) -> Option<Arc<Image>> {
    let data = image.rsplit_once("base64,").map_or(image, |(_, d)| d);
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data.trim())
        .ok()?;
    Some(Arc::new(Image::from_bytes(ImageFormat::Png, bytes)))
}

impl Ember {
    fn qr_image(&mut self) -> Option<Arc<Image>> {
        let source = self.snap.image.as_ref()?;
        if self.qr.as_ref().is_none_or(|(s, _)| s != source) {
            self.qr = decode_qr(source).map(|i| (source.clone(), i));
        }
        self.qr.as_ref().map(|(_, i)| i.clone())
    }

    pub fn login_view(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let lang = self.lang;
        let expired = self.snap.phase == "qr_expired";
        let image = self.qr_image().filter(|_| !expired);
        let failure = self.error.as_ref().map(|e| lang.msg(e));
        // Signing in would end the session a running game is using.
        let playing = self.snap.any_active();
        let (status, color) = if playing {
            (lang.t("errors.session.closeGameBeforeSwitch"), AMBER)
        } else if self.login_queued {
            (lang.t("errors.engine.waitForOperation"), SUB)
        } else if expired {
            (lang.t("auth.qr.expiredTitle"), AMBER)
        } else if let Some(failure) = &failure {
            (failure.clone(), DANGER)
        } else if image.is_some() {
            (lang.t("auth.qr.waitingConfirmation"), LEAF)
        } else {
            (lang.t("auth.qr.generating"), SUB)
        };
        let renew = expired || failure.is_some();
        let image = image.filter(|_| !playing && !self.login_queued);
        let step = |n: &'static str, text: String| {
            div()
                .flex()
                .items_center()
                .gap(px(13.))
                .child(
                    div()
                        .size(px(28.))
                        .flex_none()
                        .rounded_full()
                        .bg(rgb(0x2b3423))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(strong(n, 13., LIME)),
                )
                .child(txt(text, 14., 0xd2d4da).flex_1().min_w_0())
        };
        let frame = div()
            .size(px(210.))
            .flex_none()
            .rounded(px(14.))
            .flex()
            .items_center()
            .justify_center();
        let code = match image {
            Some(image) => frame.bg(rgb(0xf4f5f1)).child(img(image).size(px(186.))),
            None => frame.bg(rgb(0x26282d)).child(ic(
                if renew { "refresh-cw" } else { "scan-line" },
                48.,
                SUB,
            )),
        };
        let refusal = self.refusal(playing, "errors.session.closeGameBeforeSwitch");
        let remember = self.remember_switch(cx).disabled(refusal.is_some());
        let content = div()
            .flex()
            .gap(px(34.))
            .items_center()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(12.))
                    .w(px(210.))
                    .flex_none()
                    .child(code)
                    .child(txt(status, 12., color).text_center())
                    .child({
                        let label = lang.t("auth.qr.generateAnother");
                        let kind = if renew { Kind::Main } else { Kind::Plain };
                        if playing {
                            disabled("refresh-cw", label, kind, 36.).into_any_element()
                        } else {
                            button("new-code", "refresh-cw", label, kind, 36.)
                                .on_click(on(cx, |this, window, cx| this.login(window, cx)))
                                .into_any_element()
                        }
                    }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(13.))
                    .child(disp(lang.t("auth.qr.title"), 25., FontWeight::BOLD).mb(px(6.)))
                    .child(step("1", lang.t("auth.qr.stepOpen")))
                    .child(step("2", lang.t("auth.qr.stepScan")))
                    .child(step("3", lang.t("auth.qr.stepConfirm")))
                    .child(
                        div()
                            .mt(px(8.))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(ic("shield-check", 15., 0x9fb37a))
                            .child(txt(lang.t("auth.qr.privacy"), 13., SUB).flex_1()),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(remember)
                            .child(txt(lang.t("settings.rememberSession"), 13., SUB).flex_1()),
                    ),
            )
            .child(
                self.close_button(34., cx)
                    .absolute()
                    .top(px(12.))
                    .right(px(12.)),
            );
        let focus = self.overlay_focus.clone();
        self.dialog("login", 680., content, &focus, cx)
            .into_any_element()
    }

    pub fn experimental_view(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let lang = self.lang;
        let game = self
            .ask
            .as_ref()
            .and_then(|c| c.game_id())
            .and_then(catalog::get);
        let title = game.map(|g| g.title.clone()).unwrap_or_default();
        let anticheat = game.and_then(|g| g.anticheat.clone()).unwrap_or_default();
        let content = div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .child(ic("circle-alert", 28., AMBER))
                    .child(
                        disp(
                            lang.tf("experimental.title", &[("game", &title)]),
                            22.,
                            FontWeight::BOLD,
                        )
                        .flex_1()
                        .min_w_0(),
                    ),
            )
            .child(txt(
                lang.tf(
                    "experimental.body",
                    &[("game", &title), ("anticheat", &anticheat)],
                ),
                14.,
                0xd2d4da,
            ))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_end()
                    .gap(px(10.))
                    .child(
                        button("ask-cancel", "x", lang.t("common.cancel"), Kind::Plain, 40.)
                            .on_click(on(cx, |this, window, cx| this.dismiss(window, cx))),
                    )
                    .child(
                        button(
                            "ask-confirm",
                            "circle-check",
                            lang.t("experimental.confirm"),
                            Kind::Main,
                            40.,
                        )
                        .on_click(on(cx, |this, window, cx| {
                            this.confirm_experimental(window, cx)
                        })),
                    ),
            );
        let focus = self.ask_focus.clone();
        self.dialog("experimental", 520., content, &focus, cx)
            .into_any_element()
    }
}
