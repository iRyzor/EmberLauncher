//! Colours and the prototype's building blocks.

use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

pub const LIME: u32 = 0xdcff80;
pub const INK: u32 = 0x161a10;
pub const BG: u32 = 0x111214;
pub const SIDE: u32 = 0x17181b;
pub const CARD: u32 = 0x1a1b1f;
pub const LINE: u32 = 0x292a2e;
pub const TXT: u32 = 0xedeeef;
pub const SUB: u32 = 0xa3a5ad;
pub const DIM: u32 = 0x7d8089;
pub const OLIVE: u32 = 0x262b22;
pub const LEAF: u32 = 0xc3dd7d;
pub const AMBER: u32 = 0xf0cd7c;
pub const DANGER: u32 = 0xf0958a;
pub const RULE: u32 = 0x26272c;

pub fn ic(name: &str, size: f32, color: u32) -> Icon {
    Icon::default()
        .path(format!("icons/{name}.svg"))
        .with_size(px(size))
        .text_color(rgb(color))
}

pub fn txt(s: impl Into<SharedString>, size: f32, color: u32) -> Div {
    div()
        .text_size(px(size))
        .line_height(px((size * 1.45).round()))
        .text_color(rgb(color))
        .child(s.into())
}

pub fn strong(s: impl Into<SharedString>, size: f32, color: u32) -> Div {
    txt(s, size, color).font_weight(FontWeight::SEMIBOLD)
}

/// Display type.
pub fn disp(s: impl Into<SharedString>, size: f32, weight: FontWeight) -> Div {
    div()
        .font_family("Inter Display")
        .font_weight(weight)
        .text_size(px(size))
        .line_height(px((size * 1.08).round()))
        .child(s.into())
}

fn ring() -> Vec<BoxShadow> {
    vec![BoxShadow {
        color: rgb(LIME).into(),
        offset: point(px(0.), px(0.)),
        blur_radius: px(0.),
        spread_radius: px(2.),
        inset: true,
    }]
}

/// Anything clickable: focusable with Tab, activated with Enter or Space, and labelled.
pub fn press(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label.into())
        .tab_index(0)
        .cursor_pointer()
        .focus_visible(|s| s.shadow(ring()))
}

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Main,
    Plain,
}

pub fn button(
    id: impl Into<ElementId>,
    icon: &str,
    label: impl Into<SharedString>,
    kind: Kind,
    height: f32,
) -> Stateful<Div> {
    let label: SharedString = label.into();
    let (bg, fg, hover) = match kind {
        Kind::Main => (LIME, INK, 0xe8ffad),
        Kind::Plain => (0x26282d, TXT, 0x31333a),
    };
    press(id, label.clone())
        .h(px(height))
        .px(px(height * 0.4))
        .rounded(px(9.))
        .bg(rgb(bg))
        .hover(move |s| s.bg(rgb(hover)))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .gap(px(9.))
        .child(ic(icon, (height * 0.38).max(15.), fg))
        .child(
            div()
                .text_size(px(if height > 46. { 15. } else { 13. }))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(fg))
                .whitespace_nowrap()
                .child(label),
        )
}

/// A button that cannot be used now: dimmed, unfocusable, without a handler.
pub fn disabled(icon: &str, label: impl Into<SharedString>, kind: Kind, height: f32) -> Div {
    let label: SharedString = label.into();
    let (bg, fg) = match kind {
        Kind::Main => (LIME, INK),
        Kind::Plain => (0x26282d, TXT),
    };
    div()
        .h(px(height))
        .px(px(height * 0.4))
        .rounded(px(9.))
        .bg(rgb(bg))
        .opacity(0.45)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .gap(px(9.))
        .child(ic(icon, (height * 0.38).max(15.), fg))
        .child(
            div()
                .text_size(px(if height > 46. { 15. } else { 13. }))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(fg))
                .whitespace_nowrap()
                .child(label),
        )
}

/// Text-only secondary action.
pub fn link(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    let label: SharedString = label.into();
    press(id, label.clone())
        .px(px(8.))
        .py(px(4.))
        .rounded(px(7.))
        .hover(|s| s.bg(rgb(0x232529)))
        .child(txt(label, 13., LEAF).font_weight(FontWeight::MEDIUM))
}

pub fn icon_button(
    id: impl Into<ElementId>,
    icon: &str,
    label: impl Into<SharedString>,
    size: f32,
) -> Stateful<Div> {
    press(id, label)
        .size(px(size))
        .rounded(px(9.))
        .hover(|s| s.bg(rgb(0x2a2c32)))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .child(ic(icon, size * 0.45, SUB))
}

pub fn key_cap(s: impl Into<SharedString>) -> Div {
    div()
        .px(px(6.))
        .h(px(20.))
        .rounded(px(5.))
        .bg(rgb(0x26282d))
        .border_1()
        .border_color(rgb(0x34363d))
        .flex()
        .items_center()
        .text_size(px(11.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(SUB))
        .child(s.into())
}

pub fn bar(fraction: f32, height: f32) -> Div {
    div()
        .h(px(height))
        .w_full()
        .rounded_full()
        .bg(rgb(0x33363c))
        .child(
            div()
                .h_full()
                .w(relative(fraction.clamp(0.02, 1.0)))
                .rounded_full()
                .bg(rgb(LIME)),
        )
}

pub fn badge(label: impl Into<SharedString>) -> Div {
    div()
        .px(px(8.))
        .py(px(2.))
        .rounded(px(6.))
        .bg(rgb(0x3d3420))
        .text_size(px(11.))
        .line_height(px(16.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(AMBER))
        .child(label.into())
}

/// Content width from which settings and activity use two columns.
pub const TWO_COLUMNS: f32 = 1360.;

/// A page body that fills the window up to `max`, then stays centred.
pub fn page(max: f32) -> Div {
    div().w_full().max_w(px(max)).mx_auto().flex().flex_col()
}

/// Two groups side by side when there is room, stacked otherwise.
pub fn columns(width: f32, gap: f32, left: Div, right: Div) -> Div {
    let wide = width >= TWO_COLUMNS;
    let column = |d: Div| {
        d.flex()
            .flex_col()
            .gap(px(gap))
            .min_w_0()
            .when(wide, |s| s.flex_1())
    };
    div()
        .flex()
        .when(!wide, |s| s.flex_col())
        .when(wide, |s| s.items_start())
        .gap(px(if wide { 32. } else { gap }))
        .child(column(left))
        .child(column(right))
}

pub fn panel() -> Div {
    div()
        .rounded(px(14.))
        .bg(rgb(CARD))
        .border_1()
        .border_color(rgb(LINE))
}

/// Title and description with a control on the right.
pub fn row(
    title: impl Into<SharedString>,
    detail: impl Into<SharedString>,
    control: impl IntoElement,
    last: bool,
) -> Div {
    let detail: SharedString = detail.into();
    div()
        .px(px(20.))
        .py(px(15.))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(24.))
        .when(!last, |s| s.border_b_1().border_color(rgb(RULE)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(txt(title, 14., TXT).font_weight(FontWeight::MEDIUM))
                .when(!detail.is_empty(), |s| s.child(txt(detail, 13., SUB))),
        )
        .child(control)
}

/// Single-line input chrome.
pub fn field(child: impl IntoElement) -> Div {
    div()
        .min_h(px(40.))
        .px(px(6.))
        .rounded(px(9.))
        .bg(rgb(BG))
        .border_1()
        .border_color(rgb(0x383b43))
        .flex()
        .items_center()
        .text_size(px(13.))
        .child(div().flex_1().min_w_0().child(child))
}

pub fn labelled(label: impl Into<SharedString>, child: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(txt(label, 13., SUB))
        .child(child)
}

/// A bitmap filling its box exactly. Laid out in flow, its own proportions could
/// make it taller than the box, which would then cut off its round corners.
pub fn fill_box(image: std::sync::Arc<RenderImage>, round: impl FnOnce(Img) -> Img) -> Div {
    let image = img(image)
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .object_fit(ObjectFit::Fill);
    div().relative().size_full().child(round(image))
}

/// A square of the game's art, or its gradient when it has none.
pub fn gradient(radius: f32) -> Div {
    div().size_full().rounded(px(radius)).bg(linear_gradient(
        145.,
        linear_color_stop(rgb(0x33405f), 0.),
        linear_color_stop(rgb(0x181b24), 1.),
    ))
}
