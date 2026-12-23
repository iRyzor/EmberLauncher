use super::*;
use serde_json::{Value, json};

fn snap(value: Value) -> Snapshot {
    serde_json::from_value(value).unwrap()
}

fn with_game(game: Value, extra: Value) -> Snapshot {
    let mut v = json!({"connected": true, "games": {"a": game}});
    for (k, value) in extra.as_object().unwrap() {
        v[k] = value.clone();
    }
    snap(v)
}

#[test]
fn primary_button_state_table() {
    let ok = json!({"game_installed": true, "version": 3});
    let table: Vec<(Value, Value, Primary, bool)> = vec![
        (ok.clone(), json!({}), Primary::Play, true),
        (json!({}), json!({}), Primary::Install, true),
        (
            json!({"fresh_destination": true}),
            json!({}),
            Primary::ContinueInstall,
            true,
        ),
        (
            json!({"resumable_download": {"published_version": 4}}),
            json!({}),
            Primary::ContinueInstall,
            true,
        ),
        (
            ok.clone(),
            json!({"connected": false}),
            Primary::ConnectAndPlay,
            true,
        ),
        (
            json!({"game_installed": true, "updates": {"update_available": true}}),
            json!({}),
            Primary::UpdateAndPlay,
            true,
        ),
        (
            json!({"game_installed": true, "prepared": true}),
            json!({}),
            Primary::UpdateAndPlay,
            true,
        ),
        (
            json!({"game_installed": true, "recovery_needed": true}),
            json!({}),
            Primary::Recover,
            true,
        ),
        (
            json!({"game_installed": true, "game_starting": true}),
            json!({}),
            Primary::Starting,
            true,
        ),
        (
            json!({"game_installed": true, "game_running": true}),
            json!({}),
            Primary::CloseGame,
            true,
        ),
        (
            json!({"game_installed": true, "game_running": true, "stop": {"running": true}}),
            json!({}),
            Primary::Closing,
            false,
        ),
        (
            ok.clone(),
            json!({"job": {"kind": "update", "game_id": "a", "running": true}}),
            Primary::Progress,
            false,
        ),
        (
            ok.clone(),
            json!({"job": {"kind": "prepare", "game_id": "b", "running": true}}),
            Primary::Preparing,
            false,
        ),
        (
            ok.clone(),
            json!({"job": {"kind": "bootstrap", "running": true}}),
            Primary::Preparing,
            false,
        ),
        (
            ok.clone(),
            json!({"job": {"kind": "verify", "game_id": "b", "running": true}}),
            Primary::Play,
            true,
        ),
        // Automatic jobs give way to the user.
        (
            json!({"game_installed": true, "updates": {"update_available": true}}),
            json!({"job": {"kind": "prepare", "game_id": "a", "running": true, "automatic": true}}),
            Primary::UpdateAndPlay,
            true,
        ),
        (
            ok.clone(),
            json!({"job": {"kind": "check_updates", "game_id": "a", "running": true, "automatic": true}}),
            Primary::Play,
            true,
        ),
    ];
    for (i, (game, extra, expected, enabled)) in table.into_iter().enumerate() {
        let s = with_game(game, extra);
        assert_eq!(
            primary(&s, "a", true, false),
            (expected, enabled),
            "row {i}"
        );
    }
    let s = with_game(ok, json!({}));
    assert_eq!(primary(&s, "a", false, false).0, Primary::Loading);
    assert_eq!(primary(&s, "news", true, false).0, Primary::NewsOnly);
    assert_eq!(primary(&s, "a", true, true), (Primary::Play, false));
}

#[test]
fn play_uses_update_only_when_there_is_something_to_fetch() {
    let game = |v: Value| -> GameState { serde_json::from_value(v).unwrap() };
    assert_eq!(
        play_action(&game(json!({"game_installed": true}))),
        "launch"
    );
    assert_eq!(play_action(&game(json!({}))), "update");
    let update = game(json!({"game_installed": true, "updates": {"update_available": true}}));
    assert_eq!(
        play_call(&update, "a").payload,
        json!({"game_id": "a", "launch": true, "repair": false})
    );
}

#[test]
fn a_stale_snapshot_never_overwrites_a_newer_one() {
    let mut sync = Sync::default();
    let poll = sync.begin_poll().unwrap();
    assert!(sync.begin_poll().is_none(), "one poll at a time");
    assert!(sync.begin_action());
    assert!(!sync.begin_action(), "one action at a time");
    assert!(!sync.end_poll(poll), "poll answered during an action");
    assert!(sync.begin_poll().is_none(), "no poll during an action");
    let mut sync = Sync::default();
    let poll = sync.begin_poll().unwrap();
    sync.begin_action();
    sync.end_action();
    assert!(!sync.end_poll(poll), "poll older than a finished action");
    let poll = sync.begin_poll().unwrap();
    assert!(sync.end_poll(poll));
}

#[test]
fn queued_play_waits_for_the_session_and_never_fires_under_an_overlay() {
    let mut s = with_game(json!({"game_installed": true}), json!({"connected": false}));
    let at = |s: &Snapshot, covered, login| queued(s, "a", false, covered, login);
    assert_eq!(queued(&s, "a", true, false, false), Queued::Wait);
    assert_eq!(at(&s, false, true), Queued::Wait);
    // Nothing is going to connect it: ask.
    assert_eq!(at(&s, false, false), Queued::NeedLogin);
    s.job = serde_json::from_value(json!({"kind": "restore_account", "running": true})).unwrap();
    assert_eq!(at(&s, false, false), Queued::Wait);
    // A failed restore needs the user.
    s.job = serde_json::from_value(json!({"kind": "restore_account", "running": false,
        "error": {"key": "errors.session.savedInvalid"}}))
    .unwrap();
    assert_eq!(at(&s, false, false), Queued::NeedLogin);
    s.connected = true;
    assert_eq!(at(&s, true, false), Queued::Wait);
    assert_eq!(at(&s, false, false), Queued::Fire);
    s.job = serde_json::from_value(json!({"kind": "prepare", "game_id": "b", "running": true}))
        .unwrap();
    assert_eq!(at(&s, false, false), Queued::Wait);
    // The engine gives way for an automatic job.
    s.job = serde_json::from_value(
        json!({"kind": "check_updates", "game_id": "a", "running": true, "automatic": true}),
    )
    .unwrap();
    assert_eq!(at(&s, false, false), Queued::Fire);
}

#[test]
fn a_missing_executable_offers_repair() {
    let button = |game: Value| primary(&with_game(game, json!({})), "a", true, false).0;
    let broken = json!({"version": 3, "game_directory": "/g"});
    assert_eq!(button(broken), Primary::Repair);
    assert_eq!(button(json!({"repairable": true})), Primary::Repair);
    assert_eq!(
        button(json!({"version": 3, "game_directory": "/g", "repairable": false})),
        Primary::Install
    );
    assert_eq!(
        button(json!({"version": 3, "game_directory": "/g", "fresh_destination": true})),
        Primary::ContinueInstall
    );
}

#[test]
fn playing_without_updating_is_offered_only_when_play_would_update() {
    let update = json!({"game_installed": true, "updates": {"update_available": true}});
    let offers =
        |game: &Value, extra: Value| offers_plain(&with_game(game.clone(), extra), "a", true);
    assert!(offers(&update, json!({})));
    assert!(offers(&update, json!({"connected": false})));
    assert!(offers(
        &json!({"game_installed": true, "prepared": true}),
        json!({})
    ));
    assert!(!offers(&json!({"game_installed": true}), json!({})));
    assert!(!offers(
        &update,
        json!({"job": {"kind": "update", "game_id": "a", "running": true}})
    ));
    assert!(offers(
        &update,
        json!({"job": {"kind": "prepare", "game_id": "a", "running": true,
        "automatic": true}})
    ));
}

#[test]
fn a_dismissed_failure_is_forgotten_once_it_is_gone() {
    let failed = with_game(
        json!({"stop": {"kind": "stop_game", "running": false, "error": "errors.x"}}),
        json!({"job": {"kind": "verify", "game_id": "a", "error": "errors.y"}}),
    );
    let mut dismissed = failures(&failed);
    assert_eq!(dismissed.len(), 2);
    let retrying = with_game(
        json!({"stop": {"kind": "stop_game", "running": true}}),
        json!({"job": {"kind": "verify", "game_id": "a", "running": true}}),
    );
    let present = failures(&retrying);
    dismissed.retain(|s| present.contains(s));
    assert!(dismissed.is_empty());
}

#[test]
fn a_retry_repeats_the_original_payload() {
    let mut calls = Calls::default();
    let bootstrap = Call::game("bootstrap", "a")
        .with("prefix", "/p")
        .with("runner", "/w");
    calls.record(&bootstrap);
    assert_eq!(calls.get("bootstrap", None), Some(&bootstrap));
    let repair = Call::game("update", "a").with("repair", true);
    calls.record(&repair);
    assert_eq!(calls.get("update", Some("a")), Some(&repair));
    assert_eq!(calls.get("update", Some("b")), None);
    assert_eq!(calls.get("verify", Some("a")), None);
}

#[test]
fn a_check_run_keeps_every_failure() {
    let done = |id: &str, error: Value| {
        snap(json!({"job": {"kind": "check_updates", "game_id": id, "error": error}}))
    };
    let mut run = CheckRun::new(["a".to_string(), "b".into(), "c".into()]);
    assert_eq!(run.next_game().as_deref(), Some("a"));
    run.observe(&done("a", json!("errors.stove.network")));
    assert_eq!(run.next_game().as_deref(), Some("b"));
    run.rejected(Msg::new("errors.engine.waitForOperation"));
    assert_eq!(run.next_game().as_deref(), Some("c"));
    run.observe(&done("c", Value::Null));
    assert_eq!(run.next_game(), None);
    assert!(!run.unconfirmed);
    assert_eq!(run.failures.len(), 2);
    assert_eq!(run.failures[0].0, "a");
    // A result never seen is not a success.
    let mut run = CheckRun::new(["a".to_string()]);
    run.next_game();
    assert_eq!(run.next_game(), None);
    assert!(run.unconfirmed);
}

#[test]
fn the_wizard_advances_after_preparing_the_location() {
    let running = snap(json!({"job": {"kind": "bootstrap", "running": true}}));
    let finished = snap(json!({"job": {"kind": "bootstrap", "running": false,
        "result": {"prefix_created": true}}}));
    assert!(bootstrap_succeeded(&running, &finished));
    let failed = snap(json!({"job": {"kind": "bootstrap", "error": "errors.x"}}));
    assert!(!bootstrap_succeeded(&running, &failed));
    assert!(!bootstrap_succeeded(&finished, &finished));
    assert!(changes(&running, &finished).contains(&Transition::JobDone("bootstrap".into())));
    let game = GameState::default();
    assert_eq!(wizard_step(&game, true, true, true, false), Step::Location);
    assert_eq!(
        wizard_step(&game, true, false, false, false),
        Step::Location
    );
    // Never the location again, even before the engine reports the destination.
    assert_eq!(wizard_step(&game, true, false, false, true), Step::Install);
    assert_eq!(wizard_step(&game, false, false, false, true), Step::Connect);
}

#[test]
fn experimental_games_are_confirmed_once() {
    let mut gate = Gate::default();
    let call = Call::game("launch", "x");
    let held = gate.pass(call.clone(), true).unwrap_err();
    assert_eq!(gate.accept(held).payload["accept_experimental"], true);
    assert_eq!(
        gate.pass(call.clone(), true).unwrap().payload["accept_experimental"],
        true
    );
    assert_eq!(gate.pass(call.clone(), false), Ok(call));
    assert!(gate.pass(Call::game("verify", "y"), true).is_ok());
    assert!(gate.pass(Call::game("update", "y"), true).is_err());
    assert!(gate.pass(Call::game("bootstrap", "y"), true).is_err());
}

#[test]
fn changes_report_transitions_only() {
    let a = with_game(
        json!({"game_installed": true, "updates": {"update_available": false}}),
        json!({"connected": false, "job": {"kind": "prepare", "game_id": "a", "running": true}}),
    );
    let b = with_game(
        json!({"game_installed": true, "game_running": true, "updates": {"update_available": true}}),
        json!({"reauth_required": true, "job": {"kind": "prepare", "game_id": "a", "running": false}}),
    );
    assert_eq!(
        changes(&a, &b),
        vec![
            Transition::Connected,
            Transition::SessionExpired,
            Transition::UpdateAvailable("a".into()),
            Transition::GameStarted("a".into()),
            Transition::JobDone("prepare".into()),
        ]
    );
    assert!(changes(&b, &b).is_empty());
}

#[test]
fn job_errors_have_a_stable_identity() {
    let job: Job = serde_json::from_value(json!({"kind": "update", "game_id": "a",
        "error": {"key": "errors.stove.termsRequired", "params": {"game_id": "a"}}}))
    .unwrap();
    assert_eq!(
        error_signature(&job).unwrap(),
        "update:a:errors.stove.termsRequired"
    );
}

#[test]
fn transfer_figures_end_with_the_download() {
    let job = |step: &str| -> Job {
        serde_json::from_value(json!({"kind": "update", "step": step, "progress": {}})).unwrap()
    };
    assert!(job("download").download_progress().is_some());
    assert!(job("apply").download_progress().is_none());
    assert!(job("apply").finishing());
}

#[test]
fn snapshot_tolerates_nulls_and_bare_keys() {
    let s = snap(json!({"job": {"kind": "bootstrap", "running": true,
        "detail": "runtime.installingWebview2"}, "games": {"a": {"version": null,
        "sdk": null, "playtime": null}}, "preferences": null}));
    assert_eq!(
        s.job.unwrap().detail.unwrap().key,
        "runtime.installingWebview2"
    );
    assert!(s.preferences.check_on_start);
}

#[test]
fn catalog_has_the_fields_the_views_use() {
    let games = catalog::games();
    assert!(games.len() >= 2);
    assert!(
        games
            .iter()
            .all(|g| !g.title.is_empty() && !g.hero.is_empty())
    );
    assert!(
        games
            .iter()
            .any(|g| g.experimental && g.anticheat.is_some())
    );
}
