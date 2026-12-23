//! End-to-end tests of update, repair, automation, history and news media. Content is
//! served by a local server and STOVE answers come from the testing client.
use super::*;
use crate::{activity::Activity, Error};
use serde_json::Value;
use std::{collections::HashMap, io::Read, time::Duration};

#[derive(Default)]
struct Served {
    files: HashMap<String, (u16, Vec<u8>)>,
    requests: Vec<String>,
    /// Package responses trickle until this is cleared.
    slow: bool,
}
struct Server {
    served: Arc<Mutex<Served>>,
}
struct Trickle(std::io::Cursor<Vec<u8>>, Arc<Mutex<Served>>, bool);
impl Read for Trickle {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        if self.2 && self.1.lock().unwrap().slow {
            std::thread::sleep(Duration::from_millis(20));
            self.0.read(&mut buffer[..1])
        } else {
            self.0.read(buffer)
        }
    }
}
impl Server {
    fn start() -> Self {
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        *TEST_SERVER.lock().unwrap() =
            Some(format!("http://{}", server.server_addr().to_ip().unwrap()));
        let served = Arc::new(Mutex::new(Served::default()));
        let shared = served.clone();
        std::thread::spawn(move || {
            for request in server.incoming_requests() {
                let shared = shared.clone();
                std::thread::spawn(move || {
                    let path = request.url().to_string();
                    let (status, body) = {
                        let mut s = shared.lock().unwrap();
                        s.requests.push(path.clone());
                        s.files.get(&path).cloned().unwrap_or((404, vec![]))
                    };
                    let length = body.len();
                    let mut headers = vec![];
                    if status == 302 {
                        headers.push(
                            tiny_http::Header::from_bytes("Location", "/followed.png").unwrap(),
                        );
                    }
                    let package = path.ends_with(".gz");
                    let reader = Trickle(std::io::Cursor::new(body), shared.clone(), package);
                    let _ = request.respond(tiny_http::Response::new(
                        tiny_http::StatusCode(status),
                        headers,
                        reader,
                        Some(length),
                        None,
                    ));
                });
            }
        });
        Self { served }
    }
    fn file(&self, path: &str, status: u16, body: Vec<u8>) {
        self.served
            .lock()
            .unwrap()
            .files
            .insert(path.into(), (status, body));
    }
    fn hits(&self, suffix: &str) -> usize {
        let served = self.served.lock().unwrap();
        served
            .requests
            .iter()
            .filter(|p| p.ends_with(suffix))
            .count()
    }
    fn slow(&self, value: bool) {
        self.served.lock().unwrap().slow = value;
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        self.slow(false);
        *TEST_SERVER.lock().unwrap() = None;
    }
}

struct World {
    f: Fixture,
    shared: engine::Shared,
    server: Server,
}
impl Drop for World {
    fn drop(&mut self) {
        self.server.slow(false);
        engine::Engine::dispatch(&self.shared, "shutdown", &json!({}));
        // Let any worker finish before the temporary folder goes away.
        for _ in 0..500 {
            if self.shared.lock().unwrap().job["running"] != true {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        *install::TEST_LOCATION.lock().unwrap() = None;
    }
}
fn gzip(data: &[u8]) -> Vec<u8> {
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), Default::default());
    encoder.write_all(data).unwrap();
    encoder.finish().unwrap()
}
fn loader() -> &'static str {
    &czn().install.as_ref().unwrap().loader
}
/// Version 55 is published with one data file.
fn publish(server: &Server, records: Vec<String>, size: u64, packed: Vec<Vec<u8>>) {
    let total = packed.iter().map(Vec::len).sum::<usize>() as u64;
    let id = &czn().stove_id;
    server.file(
        &format!("/game/dpms_{id}/{id}_55.json"),
        200,
        manifest_raw(records, size, total),
    );
    for (chunk, body) in packed.into_iter().enumerate() {
        server.file(&format!("/game/dpms_{id}/v55/{}.gz", chunk + 1), 200, body);
    }
}
fn client() -> auth::Client {
    auth::Client::testing(|_, _, _, _| {
        Ok(json!({"live_version":55,"live_project_url":manifest::default_url(czn(), 55).unwrap()}))
    })
}
/// An installed game at `installed` whose data file is `content`, signed in.
fn world_with(installed: u64, content: &[u8], games: Vec<&'static games::Game>) -> World {
    let f = fixture();
    metadata(&f);
    let upf = f.i.game_dir().join("combinedata_manifest").join(upf_name());
    fs::atomic_json(
        &upf,
        &json!({"game_id":czn().stove_id,"local_version":installed}),
    )
    .unwrap();
    std::fs::write(f.i.game_dir().join(loader()), b"loader").unwrap();
    std::fs::write(f.i.game_dir().join("bin/data.txt"), content).unwrap();
    *install::TEST_LOCATION.lock().unwrap() = Some(f.temp.path().join("private"));
    let server = Server::start();
    let packed = gzip(b"new");
    publish(
        &server,
        vec![record("bin/data.txt", b"new", &packed)],
        3,
        vec![packed],
    );
    let shared = Arc::new(Mutex::new(engine::Engine::with_games(
        Some(f.i.root.clone()),
        f.temp.path().join("helper"),
        games,
    )));
    {
        let mut e = shared.lock().unwrap();
        e.client = Some(client());
        e.test_launch = true;
    }
    connect(&shared);
    World { f, shared, server }
}
fn world(installed: u64, content: &[u8]) -> World {
    world_with(installed, content, vec![czn()])
}
impl World {
    fn call(&self, action: &str, payload: Value) -> Value {
        let state = engine::Engine::dispatch(&self.shared, action, &payload);
        assert!(!state.to_string().contains("PRIVATE"), "{state}");
        state
    }
    /// For actions that answer with their own shape instead of a snapshot.
    fn call_raw(&self, action: &str, payload: Value) -> Value {
        engine::Engine::dispatch(&self.shared, action, &payload)
    }
    fn update(&self, launch: bool, repair: bool) -> Value {
        let state = self.call(
            "update",
            json!({"game_id":gid(),"launch":launch,"repair":repair}),
        );
        assert!(state["error"].is_null(), "{state}");
        wait_job(&self.shared)
    }
    fn data(&self) -> Vec<u8> {
        std::fs::read(self.f.i.game_dir().join("bin/data.txt")).unwrap()
    }
    fn events(&self) -> Vec<(String, Value)> {
        let state = self.call("state", json!({}));
        state["activity"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| (e["kind"].as_str().unwrap().into(), e["params"].clone()))
            .collect()
    }
    fn wait_step(&self, step: &str) {
        for _ in 0..500 {
            if self.shared.lock().unwrap().job["step"] == step {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("step {step} not reached");
    }
    fn wait_package(&self) {
        for _ in 0..500 {
            if self.server.hits(".gz") > 0 {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("package never requested");
    }
}

#[test]
fn update_chains_check_download_apply_and_launch() {
    let w = world(54, b"old");
    let state = w.update(true, false);
    let job = &state["job"];
    assert!(job["error"].is_null(), "{state}");
    assert_eq!(job["kind"], "update");
    assert_eq!(job["step"], "launch");
    assert_eq!(
        (&job["launch"], &job["repair"]),
        (&json!(true), &json!(false))
    );
    assert_eq!(job["automatic"], false);
    assert_eq!(
        job["result"],
        json!({"updated":true,"from":54,"to":55,"repaired_files":0,"launched":true})
    );
    assert_eq!(state["games"][gid()]["version"], 55);
    assert_eq!(state["games"][gid()]["prepared"], false);
    assert_eq!(state["games"][gid()]["updates"]["update_available"], false);
    assert_eq!(w.data(), b"new");
    assert_eq!(w.events(), [("updated".into(), json!({"from":54,"to":55}))]);
}

#[test]
fn update_that_is_already_current_only_launches() {
    let w = world(55, b"bad");
    let state = w.update(true, false);
    assert_eq!(
        state["job"]["result"],
        json!({"updated":false,"from":55,"to":55,"repaired_files":0,"launched":true})
    );
    assert_eq!(w.server.hits(".json"), 0);
    assert_eq!(w.data(), b"bad");
    assert!(w.events().is_empty());
}

#[test]
fn update_reuses_a_prepared_download_and_can_skip_the_launch() {
    let w = world(54, b"old");
    w.call("prepare", ctx());
    assert_eq!(wait_job(&w.shared)["games"][gid()]["prepared"], true);
    let state = w.update(false, false);
    assert_eq!(state["job"]["result"]["updated"], true, "{state}");
    assert_eq!(state["job"]["result"]["launched"], false);
    assert_eq!(state["job"]["step"], "apply");
    assert_eq!(w.server.hits("/1.gz"), 1);
    assert_eq!(state["games"][gid()]["game_starting"], false);
}

#[test]
fn update_installs_a_missing_game() {
    let w = world(54, b"old");
    std::fs::remove_dir_all(w.f.i.game_dir()).unwrap();
    let (a, b) = (gzip(b"loader"), gzip(b"shield"));
    let chunk = |path: &str, data: &[u8], packed: &[u8], n: u32| {
        record(path, data, packed)
            .replacen("|1|gz|", &format!("|{n}|gz|"), 1)
            .replacen("1|", &format!("{n}|"), 1)
    };
    publish(
        &w.server,
        vec![
            "0|D|/bin".into(),
            chunk(loader(), b"loader", &a, 1),
            chunk("bin/ssr-stove-shield.exe", b"shield", &b, 2),
        ],
        12,
        vec![a, b],
    );
    // The engine learns that nothing is installed any more.
    *game(&mut w.shared.lock().unwrap()) = {
        let fresh = engine::Engine::with_games(
            Some(w.f.i.root.clone()),
            w.f.temp.path().join("helper"),
            vec![czn()],
        );
        let mut games = fresh.games;
        games.remove(gid()).unwrap()
    };
    let state = w.update(false, false);
    assert!(state["job"]["error"].is_null(), "{state}");
    assert_eq!(
        state["job"]["result"],
        json!({"updated":true,"from":null,"to":55,"repaired_files":0,"launched":false})
    );
    assert_eq!(state["games"][gid()]["game_installed"], true);
    assert_eq!(w.events(), [("installed".into(), json!({"version":55}))]);
}

#[test]
fn update_can_be_cancelled_while_downloading_but_not_while_applying() {
    let w = world(54, b"old");
    w.server.slow(true);
    w.call("update", json!({"game_id":gid(),"launch":true}));
    w.wait_package();
    w.wait_step("download");
    let state = w.call("cancel_download", ctx());
    assert!(state["error"].is_null(), "{state}");
    w.server.slow(false);
    let state = wait_job(&w.shared);
    assert_eq!(
        state["job"]["result"],
        json!({"updated":false,"from":54,"to":54,"repaired_files":0,"launched":false,"cancelled":true})
    );
    assert!(state["job"]["error"].is_null());
    assert_eq!(w.data(), b"old");
    // The download can be resumed.
    assert_eq!(
        state["games"][gid()]["resumable_download"]["published_version"],
        55
    );
    w.shared.lock().unwrap().job =
        json!({"kind":"update","step":"apply","game_id":gid(),"running":true});
    let state = w.call("cancel_download", ctx());
    assert_eq!(error_key(&state), "errors.updates.noDownloadInProgress");
    w.shared.lock().unwrap().job = Value::Null;
}

#[test]
fn a_failed_launch_keeps_the_applied_update() {
    let w = world(54, b"old");
    w.shared.lock().unwrap().test_launch = false;
    w.shared.lock().unwrap().runner = "sh".into();
    let state = w.update(true, false);
    assert!(state["job"]["error"]["key"].is_string(), "{state}");
    assert_eq!(state["job"]["result"]["updated"], true);
    assert_eq!(state["job"]["result"]["launched"], false);
    assert_eq!(state["games"][gid()]["version"], 55);
    assert_eq!(state["games"][gid()]["game_starting"], false);
    assert_eq!(w.events()[0].0, "updated");
}

#[test]
fn update_refusals() {
    let w = world(54, b"old");
    for payload in [
        json!({"game_id":gid(),"launch":"yes"}),
        json!({"game_id":gid(),"repair":1}),
    ] {
        let state = w.call("update", payload);
        assert_eq!(error_key(&state), "errors.request.invalid");
    }
    game(&mut w.shared.lock().unwrap()).launcher = Some(launch::Launcher::testing());
    let state = w.call("update", ctx());
    assert_eq!(error_key(&state), "errors.processes.closeGameBeforeModify");
    game(&mut w.shared.lock().unwrap()).launcher = None;
    w.shared.lock().unwrap().session = None;
    let state = w.call("update", ctx());
    assert_eq!(error_key(&state), "auth.connectToContinue");
    assert_eq!(state["job"], Value::Null);
    // It counts as a session job: no game can be launched meanwhile.
    connect(&w.shared);
    w.shared.lock().unwrap().job = json!({"kind":"update","game_id":"other","running":true});
    let state = w.call("launch", ctx());
    assert_eq!(error_key(&state), "errors.engine.waitForOperation");
    w.shared.lock().unwrap().job = Value::Null;
}

#[test]
fn repair_restores_only_damaged_files_with_a_backup() {
    let w = world(55, b"bad");
    let state = w.update(false, true);
    assert!(state["job"]["error"].is_null(), "{state}");
    assert_eq!(state["job"]["repair"], true);
    assert_eq!(
        state["job"]["result"],
        json!({"updated":false,"from":55,"to":55,"repaired_files":1,"launched":false})
    );
    assert_eq!(w.data(), b"new");
    assert_eq!(state["games"][gid()]["prepared"], false);
    assert_eq!(w.events(), [("repaired".into(), json!({"files":1}))]);
    let backups = || {
        std::fs::read_dir(w.f.i.game_dir())
            .unwrap()
            .flatten()
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with(".stove-update-history-")
            })
            .count()
    };
    assert_eq!(backups(), 1);
    // A missing file is damage too.
    std::fs::remove_file(w.f.i.game_dir().join("bin/data.txt")).unwrap();
    let state = w.update(false, true);
    assert_eq!(state["job"]["result"]["repaired_files"], 1, "{state}");
    assert_eq!(w.data(), b"new");
    // Nothing damaged: nothing is touched.
    let state = w.update(true, true);
    assert_eq!(state["job"]["result"]["repaired_files"], 0, "{state}");
    assert_eq!(state["job"]["result"]["launched"], true);
    assert_eq!(state["games"][gid()]["prepared"], false);
    assert_eq!(backups(), 2);
}

#[test]
fn preferences_have_defaults_are_validated_and_work_while_busy() {
    let w = world(55, b"new");
    let defaults = json!({"check_on_start":true,"notifications":true,"minimize_on_play":false,"language":"system"});
    assert_eq!(w.call("state", json!({}))["preferences"], defaults);
    w.shared.lock().unwrap().job = json!({"kind":"apply_update","running":true});
    let state = w.call(
        "preferences",
        json!({"language":"es","minimize_on_play":true}),
    );
    assert!(state["error"].is_null(), "{state}");
    assert_eq!(state["preferences"]["language"], "es");
    assert_eq!(state["preferences"]["minimize_on_play"], true);
    for bad in [
        json!({"language":"fr"}),
        json!({"notifications":"no"}),
        json!({"notifications":false,"unknown":true}),
        json!([]),
    ] {
        let state = w.call("preferences", bad);
        assert_eq!(error_key(&state), "errors.request.invalid");
        assert_eq!(state["preferences"]["notifications"], true);
    }
    // Only the download preference may change while busy or playing.
    let state = w.call(
        "settings",
        json!({"game_id":gid(),"overrides":{"auto_update":true}}),
    );
    assert!(state["error"].is_null(), "{state}");
    assert_eq!(state["games"][gid()]["auto_update"], true);
    let state = w.call(
        "settings",
        json!({"game_id":gid(),"overrides":{"auto_update":false,"env":"A=1"}}),
    );
    assert_eq!(error_key(&state), "errors.engine.waitForOperation");
    let state = w.call(
        "settings",
        json!({"game_id":gid(),"overrides":{"auto_update":"yes"}}),
    );
    assert_eq!(error_key(&state), "errors.request.invalid");
    w.shared.lock().unwrap().job = Value::Null;
}

#[test]
fn automation_checks_then_downloads_once_and_never_applies() {
    let w = world(54, b"old");
    // Not while a game runs or a QR code is pending.
    game(&mut w.shared.lock().unwrap()).launcher = Some(launch::Launcher::testing());
    assert_eq!(w.call("poll", json!({}))["job"], Value::Null);
    {
        let mut e = w.shared.lock().unwrap();
        game(&mut e).launcher = None;
        e.image = Some("qr".into());
    }
    assert_eq!(w.call("poll", json!({}))["job"], Value::Null);
    w.shared.lock().unwrap().image = None;
    w.call(
        "settings",
        json!({"game_id":gid(),"overrides":{"auto_update":true}}),
    );
    let state = w.call("poll", json!({}));
    assert_eq!(state["job"]["kind"], "check_updates", "{state}");
    assert_eq!(state["job"]["automatic"], true);
    wait_job(&w.shared);
    let state = w.call("poll", json!({}));
    assert_eq!(state["job"]["kind"], "prepare", "{state}");
    assert_eq!(state["job"]["automatic"], true);
    let state = wait_job(&w.shared);
    assert_eq!(state["games"][gid()]["prepared"], true);
    assert_eq!(state["games"][gid()]["version"], 54);
    assert_eq!(w.data(), b"old");
    let state = w.call("poll", json!({}));
    assert_eq!(state["job"]["kind"], "prepare");
    assert_eq!(state["job"]["running"], false);
}

#[test]
fn automation_respects_the_preference_and_does_not_retry_failures() {
    let w = world(54, b"old");
    w.call("preferences", json!({"check_on_start":false}));
    assert_eq!(w.call("poll", json!({}))["job"], Value::Null);
    drop(w);
    let w = world_with(54, b"old", vec![czn(), synthetic_b()]);
    let second = w.f.i.root.join("Games/SyntheticGame");
    std::fs::create_dir_all(second.join("bin")).unwrap();
    std::fs::create_dir_all(second.join("combinedata_manifest")).unwrap();
    std::fs::write(second.join("bin/loader.exe"), b"x").unwrap();
    fs::atomic_json(
        &second.join("combinedata_manifest/GameManifest_STOVE_SYNTHETIC.upf"),
        &json!({"game_id":"STOVE_SYNTHETIC","local_version":1}),
    )
    .unwrap();
    w.shared.lock().unwrap().games.get_mut(bid()).unwrap().local =
        json!({"distribution_version":1});
    w.shared.lock().unwrap().client = Some(auth::Client::testing(|_, _, _, _| {
        Err(Error::new("errors.stove.network"))
    }));
    let mut checked = vec![];
    for _ in 0..5 {
        let state = w.call("poll", json!({}));
        assert!(state["error"].is_null(), "{state}");
        if state["job"]["running"] == true {
            checked.push(state["job"]["game_id"].as_str().unwrap().to_owned());
            wait_job(&w.shared);
        }
    }
    assert_eq!(checked, [gid(), bid()]);
}

#[cfg(target_os = "linux")]
#[test]
fn play_time_runs_from_the_first_sight_of_the_game_until_it_ends() {
    let w = world(55, b"new");
    let mut tracker = processes::Tracker::new(w.f.i.clone()).unwrap();
    let mut child = std::process::Command::new("sleep")
        .arg("30")
        .spawn()
        .unwrap();
    tracker
        .owned
        .insert(child.id(), processes::identity(child.id()).unwrap());
    tracker.seen = true;
    {
        let mut e = w.shared.lock().unwrap();
        game(&mut e).tracker = Some(tracker);
        game(&mut e).launcher = Some(launch::Launcher::testing());
    }
    let state = w.call("state", json!({}));
    let playtime = &state["games"][gid()]["playtime"];
    assert!(playtime["session_seconds"].is_u64(), "{state}");
    assert!(playtime["last_played_at"].is_u64());
    w.call("stop_game", ctx());
    let state = wait_stop(&w.shared);
    let _ = child.wait();
    assert!(state["games"][gid()]["playtime"]["session_seconds"].is_null());
    assert_eq!(w.events()[0].0, "played");
}

#[test]
fn closing_the_launcher_records_the_running_session() {
    let w = world(55, b"new");
    game(&mut w.shared.lock().unwrap()).playing = Some(std::time::Instant::now());
    w.call("shutdown", json!({}));
    let state = w.call("state", json!({}));
    assert_eq!(state["activity"][0]["kind"], "played");
}

#[test]
fn activity_survives_crashes_and_bad_files() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("activity.json");
    let mut a = Activity::load(path.clone());
    a.checkpoint("g", 59);
    assert!(!path.exists());
    a.checkpoint("g", 60);
    a.checkpoint("g", 119);
    assert_eq!(fs::json(&path).unwrap()["running"]["g"]["seconds"], 60);
    // A crash leaves the running entry; the next start counts it.
    let a = Activity::load(path.clone());
    assert_eq!(a.playtime("g", None)["total_seconds"], 60);
    assert_eq!(a.playtime("g", Some(5))["week_seconds"], 65);
    assert_eq!(a.recent()[0]["kind"], "played");
    let mut a = Activity::load(path.clone());
    for _ in 0..250 {
        a.finish("g", 1);
    }
    let stored = fs::json(&path).unwrap();
    assert_eq!(stored["events"].as_array().unwrap().len(), 200);
    assert_eq!(a.recent().as_array().unwrap().len(), 50);
    assert_eq!(a.playtime("g", None)["total_seconds"], 310);
    // Old sessions count for the total, not for the week.
    let mut old = stored;
    for event in old["events"].as_array_mut().unwrap() {
        event["at"] = json!(1000);
    }
    fs::atomic_json(&path, &old).unwrap();
    let a = Activity::load(path.clone());
    assert_eq!(a.playtime("g", None)["week_seconds"], 0);
    assert_eq!(a.playtime("g", None)["total_seconds"], 310);
    std::fs::write(&path, b"{broken").unwrap();
    let mut a = Activity::load(path);
    assert_eq!(a.playtime("g", None)["total_seconds"], 0);
    a.finish("g", 2);
    // A destination that cannot be written never fails.
    let mut a = Activity::load(temp.path().to_path_buf());
    a.finish("g", 2);
    assert_eq!(a.playtime("g", None)["total_seconds"], 2);
}

#[test]
fn manual_actions_are_recorded() {
    let w = world(54, b"old");
    w.call("prepare", ctx());
    wait_job(&w.shared);
    w.call("apply_update", ctx());
    let state = wait_job(&w.shared);
    assert!(state["job"]["error"].is_null(), "{state}");
    assert_eq!(w.events(), [("updated".into(), json!({"from":54,"to":55}))]);
}

#[test]
fn news_images_are_downloaded_checked_and_cached() {
    let w = world(55, b"new");
    let png = b"\x89PNG\r\n\x1a\nimage".to_vec();
    w.server.file("/good", 200, png.clone());
    w.server.file("/html.png", 200, b"<html>".to_vec());
    let mut large = png.clone();
    large.resize(8 * 1024 * 1024 + 1, 0);
    w.server.file("/large.png", 200, large);
    w.server.file("/redirect.png", 302, vec![]);
    w.server.file("/followed.png", 200, png.clone());
    w.server.file("/static.gif", 200, b"GIF89a...".to_vec());
    let host = "https://d2x8kymwjom7h7.cloudfront.net";
    let urls: Vec<String> = [
        "good",
        "html.png",
        "large.png",
        "redirect.png",
        "missing.png",
    ]
    .iter()
    .map(|p| format!("{host}/{p}"))
    .chain([
        "https://static-pubcomm.onstove.com/static.gif".into(),
        "https://evil.example/x.png".into(),
    ])
    .collect();
    let payload = json!({"game_id":gid(),"urls":urls});
    let mut images = Value::Null;
    for _ in 0..1000 {
        images = engine::Engine::dispatch(&w.shared, "news_images", &payload)["images"].clone();
        if images
            .as_object()
            .unwrap()
            .values()
            .all(|v| v["loading"] == false)
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let of = |i: usize| images[&urls[i]].clone();
    let path = of(0)["path"].as_str().unwrap().to_owned();
    assert!(path.ends_with(&format!("{}.png", fs::sha(urls[0].as_bytes()))));
    assert_eq!(std::fs::read(&path).unwrap(), png);
    assert_eq!(of(1)["error"]["key"], "errors.news.imageInvalid");
    assert_eq!(of(2)["error"]["key"], "errors.news.imageTooLarge");
    assert_eq!(of(3)["error"]["key"], "errors.news.imageFailed");
    assert_eq!(of(4)["error"]["key"], "errors.news.imageFailed");
    assert!(of(5)["path"].as_str().unwrap().ends_with(".gif"));
    assert_eq!(of(6)["error"]["key"], "errors.news.imageNotAllowed");
    assert_eq!(w.server.hits("/followed.png"), 0);
    // A failure is not retried immediately, and a cached image is not downloaded again.
    engine::Engine::dispatch(&w.shared, "news_images", &payload);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(w.server.hits("/missing.png"), 1);
    assert_eq!(w.server.hits("/good"), 1);
    let many = vec![urls[0].clone(); 21];
    let refused = engine::Engine::dispatch(
        &w.shared,
        "news_images",
        &json!({"game_id":gid(),"urls":many}),
    );
    assert_eq!(error_key(&refused), "errors.request.invalid");
}

#[test]
fn news_read_state_starts_with_a_week_old_baseline() {
    let w = world(55, b"new");
    let now_ms = (now() * 1000.0) as u64;
    let feed = || json!({"items":[{"id":1,"published_at":now_ms},{"id":2,"published_at":now_ms - 8 * 86_400_000},{"id":3,"published_at":now_ms - 86_400_000}]});
    let mut first = feed();
    assert_eq!(news_read::annotate(gid(), &mut first), 2);
    assert_eq!(first["items"][1]["read"], true);
    assert_eq!(first["items"][0]["read"], false);
    let ok = w.call_raw("news_read", json!({"game_id":gid(),"ids":[1]}));
    assert_eq!(ok, json!({"ok":true}));
    assert_eq!(news_read::annotate(gid(), &mut feed()), 1);
    // "all" marks the known feed, here the one cached on disk.
    let folder = install::cache().join("news").join(gid());
    let items: Vec<Value> = [1, 2, 3]
        .iter()
        .map(|id| json!({"id":id,"title":"T","summary":"S","category":"updates","published_at":now_ms,"url":format!("{}{id}", czn().news.as_ref().unwrap().page),"image":null}))
        .collect();
    fs::atomic_json(
        &folder.join("feed.json"),
        &json!({"game_id":gid(),"items":items,"fetched_at":10}),
    )
    .unwrap();
    w.call_raw("news_read", json!({"game_id":gid(),"all":true}));
    assert_eq!(news_read::annotate(gid(), &mut feed()), 0);
    for (payload, key) in [
        (
            json!({"game_id":"nope","all":true}),
            "errors.news.notConfigured",
        ),
        (json!({"game_id":gid()}), "errors.request.invalid"),
        (
            json!({"game_id":gid(),"ids":["1"]}),
            "errors.request.invalid",
        ),
    ] {
        assert_eq!(error_key(&w.call_raw("news_read", payload)), key);
    }
    // Stored ids stay bounded.
    for start in [100u64, 300] {
        let ids: Vec<u64> = (start..start + 200).collect();
        w.call_raw("news_read", json!({"game_id":gid(),"ids":ids}));
    }
    let stored = fs::json(&install::data().join("news-read.json")).unwrap();
    assert_eq!(
        stored["games"][gid()]["read"].as_array().unwrap().len(),
        200
    );
}

#[test]
fn open_folder_needs_an_installed_game() {
    let w = world(55, b"new");
    assert!(w.call("open_folder", ctx())["error"].is_null());
    std::fs::remove_file(w.f.i.game_dir().join(loader())).unwrap();
    assert_eq!(
        error_key(&w.call("open_folder", ctx())),
        "errors.install.selectedVerifyFailed"
    );
}

impl World {
    fn poll(&self) -> Value {
        self.call("poll", json!({}))
    }
    fn automatic_updates(&self, enabled: bool) {
        let state = self.call(
            "settings",
            json!({"game_id":gid(),"overrides":{"auto_update":enabled}}),
        );
        assert!(state["error"].is_null(), "{state}");
    }
    /// Publishes the manifest of the installed version 54, which `verify` needs.
    fn publish_installed(&self) {
        let id = &czn().stove_id;
        self.server.file(
            &format!("/game/dpms_{id}/{id}_54.json"),
            200,
            serde_json::to_vec(&json!({"service_code":id,"version_no":54,"files":[],"extract_size":"0","packed_size":"0"})).unwrap(),
        );
    }
    /// Lets the pause after a user's job pass.
    fn rest(&self) {
        self.shared.lock().unwrap().age_user_job(31);
    }
    /// Runs the automatic check and leaves the slow automatic download running.
    fn start_slow_download(&self) {
        self.automatic_updates(true);
        assert_eq!(self.poll()["job"]["kind"], "check_updates");
        wait_job(&self.shared);
        self.server.slow(true);
        assert_eq!(self.poll()["job"]["kind"], "prepare");
        self.wait_package();
    }
    fn staging(&self) -> std::path::PathBuf {
        self.shared.lock().unwrap().staging.clone()
    }
    /// A leftover interrupted download of this game.
    fn leftover(&self, name: &str, version: u64) -> std::path::PathBuf {
        let folder = self.staging().join(format!("update-{name}"));
        std::fs::create_dir_all(&folder).unwrap();
        fs::atomic_json(
            &folder.join("downloading.json"),
            &json!({"root":self.f.i.game_dir(),"published_version":version}),
        )
        .unwrap();
        folder
    }
}

/// A runner that accepts anything, and a prefix that needs no initialisation.
#[cfg(unix)]
fn bootstrap_request(w: &World) -> Value {
    use std::os::unix::fs::PermissionsExt;
    let runner = w.f.temp.path().join("runner");
    std::fs::write(&runner, "#!/bin/sh\nsleep 0.2\nexit 0\n").unwrap();
    std::fs::set_permissions(&runner, std::fs::Permissions::from_mode(0o700)).unwrap();
    let prefix = w.f.temp.path().join("fresh-prefix");
    let webview = prefix.join("drive_c/Program Files/Microsoft/EdgeWebView/Application/1.0.0.0");
    for folder in [&webview, &prefix.join("drive_c/windows")] {
        std::fs::create_dir_all(folder).unwrap();
    }
    for name in ["msedgewebview2.exe", "msedge.dll", "icudtl.dat"] {
        std::fs::write(webview.join(name), b"x").unwrap();
    }
    std::fs::write(prefix.join("system.reg"), b"x").unwrap();
    fs::atomic_json(
        &prefix.join(".ember-prefix.json"),
        &json!({"owner":"ember-launcher","schema":1}),
    )
    .unwrap();
    json!({"prefix":prefix,"runner":runner,"accept_experimental":true})
}

#[cfg(unix)]
#[test]
fn a_finished_bootstrap_keeps_its_job_identity() {
    for blocked in [false, true] {
        let w = world(55, b"new");
        let state = w.call("bootstrap", bootstrap_request(&w));
        assert!(state["error"].is_null(), "{state}");
        if blocked {
            game(&mut w.shared.lock().unwrap()).launcher = Some(launch::Launcher::testing());
        }
        let job = wait_job(&w.shared)["job"].clone();
        assert_eq!(job["kind"], "bootstrap", "{job}");
        assert_eq!(job["game_id"], Value::Null);
        assert_eq!(job["automatic"], false);
        assert_eq!(job["running"], false);
        if blocked {
            assert_eq!(
                job["error"]["key"],
                "errors.install.closeGameBeforeChangeInstall"
            );
        } else {
            assert_eq!(job["result"], json!({"prefix_created":true}), "{job}");
        }
    }
}

#[test]
fn user_actions_take_over_an_automatic_download_which_resumes_later() {
    for action in ["launch", "update", "verify", "check_updates", "logout"] {
        let w = world(54, b"old");
        w.publish_installed();
        w.start_slow_download();
        let state = w.call(action, ctx());
        assert!(state["error"].is_null(), "{action} {state}");
        w.server.slow(false);
        match action {
            "launch" => {
                assert_eq!(state["job"]["result"]["cancelled"], true, "{state}");
                assert_eq!(state["games"][gid()]["launch_phase"], "launch_info_sent");
                // Not while the game runs; once it is closed the download resumes.
                assert_eq!(w.poll()["job"]["running"], false);
                game(&mut w.shared.lock().unwrap()).launcher = None;
            }
            "logout" => {
                assert_eq!(state["connected"], false);
                assert_eq!(w.poll()["job"]["running"], false);
                // Logout dropped the client: tests must never build a real one.
                w.shared.lock().unwrap().client = Some(client());
                connect(&w.shared);
            }
            _ => {
                assert_eq!(state["job"]["kind"], action, "{state}");
                assert_eq!(state["job"]["automatic"], false);
                wait_job(&w.shared);
            }
        }
        if action == "update" {
            // The update already installed it; nothing is left to download.
            w.rest();
            assert_eq!(w.poll()["job"]["kind"], "update");
            continue;
        }
        w.rest();
        let state = w.poll();
        assert_eq!(state["job"]["kind"], "prepare", "{action} {state}");
        assert_eq!(state["job"]["automatic"], true);
        assert_eq!(wait_job(&w.shared)["games"][gid()]["prepared"], true);
    }
}

#[test]
fn invalid_requests_leave_an_automatic_download_alone() {
    let w = world(54, b"old");
    w.start_slow_download();
    for (action, payload, key) in [
        ("apply_update", ctx(), "errors.updates.prepareFilesFirst"),
        ("recover_update", json!({}), "errors.games.unknown"),
        (
            "update",
            json!({"game_id":gid(),"launch":"yes"}),
            "errors.request.invalid",
        ),
        ("uninstall", ctx(), "errors.uninstall.confirmPath"),
        (
            "bootstrap",
            json!({"prefix":"","runner":"","accept_experimental":true}),
            "errors.install.specifyPrefixAndWine",
        ),
        (
            "settings",
            json!({"game_id":gid(),"overrides":{"env":"nonsense"}}),
            "errors.install.invalidEnvVarFormat",
        ),
        (
            "new_installation",
            json!({}),
            "errors.install.specifyFolderAndWine",
        ),
    ] {
        let state = w.call(action, payload);
        assert_eq!(error_key(&state), key, "{action} {state}");
        assert_eq!(state["job"]["running"], true, "{action}");
        assert!(state["job"]["cancelling"].is_null(), "{action}");
    }
    // Nothing that works without the slot cancels it either.
    w.call("preferences", json!({"notifications":false}));
    w.automatic_updates(true);
    let state = w.poll();
    assert!(state["job"]["cancelling"].is_null(), "{state}");
    // The user's own cancellation is final.
    w.call("cancel_download", ctx());
    w.server.slow(false);
    wait_job(&w.shared);
    assert_eq!(w.poll()["job"]["running"], false);
}

#[test]
fn user_actions_wait_for_an_automatic_check() {
    for action in ["launch", "check_updates", "prepare"] {
        let w = world(54, b"old");
        w.shared.lock().unwrap().client = Some(auth::Client::testing(|_, _, _, _| {
            std::thread::sleep(Duration::from_millis(200));
            Ok(
                json!({"live_version":55,"live_project_url":manifest::default_url(czn(), 55).unwrap()}),
            )
        }));
        assert_eq!(w.poll()["job"]["kind"], "check_updates");
        // The launch itself would talk to STOVE; the check's slot is what matters.
        let state = w.call(action, ctx());
        assert!(state["error"].is_null(), "{action} {state}");
        if action == "launch" {
            assert_eq!(state["job"]["kind"], "check_updates");
            assert_eq!(state["job"]["running"], false);
            assert!(state["job"]["result"]["cancelled"].is_null(), "{state}");
        } else {
            assert_eq!(state["job"]["kind"], action);
        }
        wait_job(&w.shared);
    }
}

#[test]
fn automation_leaves_a_users_finished_job_on_screen() {
    let w = world(54, b"old");
    w.publish_installed();
    w.call("verify", ctx());
    assert!(wait_job(&w.shared)["job"]["error"].is_null());
    w.automatic_updates(true);
    assert_eq!(w.poll()["job"]["kind"], "verify");
    w.shared.lock().unwrap().age_user_job(29);
    assert_eq!(w.poll()["job"]["kind"], "verify");
    w.rest();
    assert_eq!(w.poll()["job"]["kind"], "check_updates");
    wait_job(&w.shared);
    drop(w);
    // An error stays however long ago it happened.
    let w = world(54, b"old");
    w.shared.lock().unwrap().job =
        json!({"kind":"verify","running":false,"error":{"key":"x"},"automatic":false});
    w.rest();
    assert_eq!(w.poll()["job"]["kind"], "verify");
    w.call("check_updates", ctx());
    wait_job(&w.shared);
    w.rest();
    assert_eq!(w.poll()["job"]["automatic"], true);
}

#[test]
fn a_current_or_updated_game_forgets_older_interrupted_downloads() {
    // A cancelled repair is resumable as such; a plain update on a current game drops it.
    let w = world(55, b"bad");
    let repair = w.leftover("repair", 55);
    let state = w.call("state", json!({}));
    assert_eq!(state["games"][gid()]["resumable_repair"], true, "{state}");
    let state = w.update(false, false);
    assert!(
        state["games"][gid()]["resumable_download"].is_null(),
        "{state}"
    );
    assert_eq!(state["games"][gid()]["resumable_repair"], false);
    assert!(!repair.exists());
    drop(w);
    for manual in [false, true] {
        let w = world(54, b"old");
        let older = w.leftover("older", 54);
        let newer = w.leftover("newer", 56);
        if manual {
            w.call("prepare", ctx());
            wait_job(&w.shared);
            w.call("apply_update", ctx());
            wait_job(&w.shared);
        } else {
            w.update(false, false);
        }
        assert_eq!(w.data(), b"new");
        assert!(!older.exists() && newer.exists(), "manual {manual}");
        let state = w.call("state", json!({}));
        assert_eq!(state["games"][gid()]["resumable_repair"], false);
    }
}

#[test]
fn automatic_downloads_work_without_the_startup_check_and_follow_changes() {
    let w = world(54, b"old");
    w.call("preferences", json!({"check_on_start":false}));
    assert_eq!(w.poll()["job"], Value::Null);
    let run = || {
        for kind in ["check_updates", "prepare"] {
            let state = w.poll();
            assert_eq!(state["job"]["kind"], kind, "{state}");
            assert_eq!(state["job"]["running"], true, "{state}");
            wait_job(&w.shared);
        }
        assert_eq!(w.poll()["job"]["running"], false);
    };
    let forget = || {
        let mut e = w.shared.lock().unwrap();
        game(&mut e).prepared = None;
        game(&mut e).updates = Value::Null;
    };
    // Enabled during the run.
    w.automatic_updates(true);
    run();
    // Connecting again during the run.
    forget();
    w.call("logout", json!({}));
    w.shared.lock().unwrap().client = Some(auth::Client::testing(|_, url, _, _| {
        Ok(if url.ends_with("signin") {
            json!({"access_token":"PRIVATE_A","refresh_token":"PRIVATE_R","member":{"member_no":"123"}})
        } else {
            json!({"live_version":55,"live_project_url":manifest::default_url(czn(), 55).unwrap()})
        })
    }));
    w.shared.lock().unwrap().remember_session = true;
    remember::save(&auth::Session(
        json!({"refresh_token":"PRIVATE_R","member_no":"123"}),
    ))
    .unwrap();
    w.call("restore_session", json!({"retry":true}));
    assert_eq!(wait_job(&w.shared)["connected"], true);
    w.rest();
    run();
    remember::delete().unwrap();
    // A start with the setting already on, and no startup check.
    drop(w);
    let w = world(54, b"old");
    w.call("preferences", json!({"check_on_start":false}));
    install::save_game_overrides(gid(), &json!({"auto_update":true})).unwrap();
    assert_eq!(w.poll()["job"]["kind"], "check_updates");
}

#[test]
fn the_apply_step_drops_the_download_figures() {
    let w = world(54, b"old");
    let state = w.update(false, false);
    assert_eq!(state["job"]["step"], "apply", "{state}");
    assert!(state["job"].get("progress").is_none(), "{state}");
    assert!(state["job"].get("detail").is_none(), "{state}");
}

#[test]
fn a_large_plan_stays_small_in_snapshots() {
    let w = world(54, b"old");
    let folder = w.f.temp.path().join("large");
    std::fs::create_dir(&folder).unwrap();
    let path = |n: usize| format!("content/{}/{n:05}.bin", "directory".repeat(8));
    let records: Vec<String> = (0..5000)
        .map(|n| record(&path(n), b"new", b"packed").replacen("1|", &format!("{n}|"), 1))
        .collect();
    let raw = manifest_raw(records, 15000, 30000);
    let entries: Vec<Value> = (0..5000)
        .map(|n| json!({"path":path(n),"kind":"F","status":"missing"}))
        .collect();
    fs::atomic(&folder.join("manifest.json"), &raw).unwrap();
    fs::atomic_json(
        &folder.join("prepared.json"),
        &json!({"manifest_sha256":fs::sha(&raw),"published_version":55,"distribution_version":54,"download_bytes":30000,"entries":entries}),
    )
    .unwrap();
    game(&mut w.shared.lock().unwrap()).prepared = Some(folder);
    let state = w.call("state", json!({}));
    let summary = &state["games"][gid()]["prepared_summary"];
    assert_eq!(summary["change_count"], 5000, "{summary}");
    assert_eq!(summary["changes"].as_array().unwrap().len(), 200);
    assert!(state.to_string().len() < 100_000);
}

#[test]
fn repair_restores_a_missing_executable() {
    let w = world(55, b"new");
    let (a, b) = (gzip(b"loader"), gzip(b"new"));
    publish(
        &w.server,
        vec![
            record(loader(), b"loader", &a),
            record("bin/data.txt", b"new", &b)
                .replacen("|1|gz|", "|2|gz|", 1)
                .replacen("1|", "2|", 1),
        ],
        9,
        vec![a, b],
    );
    std::fs::remove_file(w.f.i.game_dir().join(loader())).unwrap();
    let state = w.call("state", json!({}));
    assert_eq!(state["games"][gid()]["game_installed"], false);
    assert_eq!(state["games"][gid()]["repairable"], true);
    let state = w.update(false, true);
    assert!(state["job"]["error"].is_null(), "{state}");
    assert_eq!(state["job"]["result"]["repaired_files"], 1);
    assert_eq!(state["games"][gid()]["game_installed"], true);
    std::fs::remove_dir_all(w.f.i.game_dir()).unwrap();
    let state = w.call("state", json!({}));
    assert_eq!(state["games"][gid()]["repairable"], false);
}

#[test]
fn a_finished_launch_does_not_hide_the_sign_in_code() {
    let w = world(55, b"new");
    let launcher = |phase: &str| {
        let launcher = launch::Launcher::testing();
        *launcher.state.lock().unwrap() = json!({"phase":phase,"detail":{"key":"launch"}});
        game(&mut w.shared.lock().unwrap()).launcher = Some(launcher);
    };
    let set = |phase: &str, image: Option<&str>| {
        let mut e = w.shared.lock().unwrap();
        e.phase = phase.into();
        e.detail = msg(phase);
        e.image = image.map(String::from);
    };
    for over in ["launch_error", "launch_closed"] {
        launcher(over);
        for (phase, image) in [("qr_pending", Some("qr")), ("qr_expired", None)] {
            set(phase, image);
            let state = w.call("state", json!({}));
            assert_eq!(state["phase"], phase, "{over}");
            assert_eq!(state["detail"]["key"], phase);
        }
        set("ready", None);
        assert_eq!(w.call("state", json!({}))["phase"], over);
    }
    launcher("launch_info_sent");
    set("qr_pending", Some("qr"));
    assert_eq!(w.call("state", json!({}))["phase"], "launch_info_sent");
}

#[test]
fn a_failed_update_leaves_launch_usable() {
    let w = world(54, b"old");
    let id = &czn().stove_id;
    w.server.file(
        &format!("/game/dpms_{id}/{id}_55.json"),
        200,
        b"{\"service_code\":\"other\"}".to_vec(),
    );
    let state = w.update(true, false);
    assert_eq!(
        state["job"]["error"]["key"], "errors.manifest.unexpectedIdentity",
        "{state}"
    );
    assert_eq!(state["games"][gid()]["version"], 54);
    assert_eq!(state["games"][gid()]["recovery_needed"], false);
    let state = w.call("launch", ctx());
    assert!(state["error"].is_null(), "{state}");
    assert_eq!(state["games"][gid()]["launch_phase"], "launch_info_sent");
}
