//! Ember Launcher desktop app.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod assets;
mod engine;
mod i18n;
mod links;
mod model;
mod shell;
mod views;

use app::{Ember, EngineSlot};
use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::*;
use shell::instance::{self, Instance, Request};
use std::sync::atomic::Ordering;

/// `--play <game id>`; anything else is ignored.
fn request_from(args: impl Iterator<Item = String>) -> Request {
    let mut args = args.skip_while(|a| a != "--play").skip(1);
    args.next()
        .and_then(|id| instance::parse_line(&format!("play {id}")))
        .unwrap_or_default()
}

fn main() {
    let request = request_from(std::env::args().skip(1));
    let (guard, requests) = match instance::acquire(&request) {
        Ok(Instance::Forwarded) => return,
        Ok(Instance::Primary(guard, requests)) => (Some(guard), Some(requests)),
        // Without a lock the app still works, just not as a single instance.
        Err(error) => {
            eprintln!("single instance unavailable: {error}");
            (None, None)
        }
    };
    let slot = EngineSlot::default();
    let engine = slot.clone();
    let closing = guard.as_ref().map(|g| g.closing.clone());
    application()
        .with_assets(assets::Assets)
        .with_quit_mode(QuitMode::Explicit)
        .run(move |cx| {
            gpui_kit::init(cx);
            Theme::change(ThemeMode::Dark, None, cx);
            let theme = Theme::global_mut(cx);
            theme.primary = rgb(views::widgets::LIME).into();
            theme.primary_foreground = rgb(views::widgets::INK).into();
            theme.table_head_foreground = rgb(views::widgets::TXT).into();
            assets::load_fonts(cx);
            app::bind_keys(cx);
            cx.set_app_identity("io.ember.stove.launcher", "Ember Launcher");
            let slot = engine.clone();
            cx.on_window_closed(move |cx, _| {
                if !cx.windows().is_empty() {
                    return;
                }
                if let Some(closing) = &closing {
                    closing.store(true, Ordering::SeqCst);
                }
                // The window is already gone; the engine may take a while.
                let engine = slot.lock().unwrap().take();
                let done = cx.background_executor().spawn(async move { drop(engine) });
                cx.spawn(async move |cx| {
                    done.await;
                    cx.update(|cx| cx.quit());
                })
                .detach();
            })
            .detach();
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::centered(None, size(px(1280.), px(820.)), cx)),
                window_min_size: Some(size(px(1000.), px(680.))),
                titlebar: Some(TitlebarOptions {
                    title: Some("Ember Launcher".into()),
                    ..Default::default()
                }),
                app_id: Some("io.ember.stove.launcher".into()),
                ..Default::default()
            };
            let slot = engine.clone();
            gpui_kit::open_window(options, cx, move |window, cx| {
                cx.new(|cx| Ember::new(slot, request, requests, window, cx))
            })
            .detach_and_log_err(cx);
        });
    let engine = slot.lock().unwrap().take();
    drop(engine);
    drop(guard);
}

#[cfg(test)]
mod tests {
    use super::request_from;

    #[test]
    fn play_argument_names_a_catalog_game() {
        let parse = |a: &[&str]| request_from(a.iter().map(|s| s.to_string())).play;
        assert_eq!(
            parse(&["--play", "epic-seven"]).as_deref(),
            Some("epic-seven")
        );
        assert_eq!(parse(&["--play", "nope"]), None);
        assert_eq!(parse(&["--play"]), None);
        assert_eq!(parse(&[]), None);
    }
}
