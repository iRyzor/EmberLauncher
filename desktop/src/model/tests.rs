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
            false,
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
fn queued_play_waits_for_login_and_automatic_check() {
    let mut s = with_game(json!({"game_installed": true}), json!({"connected": false}));
    assert!(!pending_ready(&s));
    s.connected = true;
    assert!(pending_ready(&s));
    s.job = Some(
        serde_json::from_value(
            json!({"kind": "check_updates", "running": true, "automatic": true}),
        )
        .unwrap(),
    );
    assert!(!pending_ready(&s));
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
fn job_errors_have_a_stable_identity_and_a_retry() {
    let job: Job = serde_json::from_value(json!({"kind": "update", "game_id": "a", "launch": true,
        "error": {"key": "errors.stove.termsRequired", "params": {"game_id": "a"}}}))
    .unwrap();
    assert_eq!(
        error_signature(&job).unwrap(),
        "update:a:errors.stove.termsRequired"
    );
    assert_eq!(
        retry_call(&job).payload,
        json!({"game_id": "a", "launch": true, "repair": false})
    );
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
