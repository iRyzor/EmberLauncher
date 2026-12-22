use super::*;
mod flows;
use md5::{Digest, Md5};
use serde_json::json;
use std::{
    io::Write,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Mutex,
    },
};
fn czn() -> &'static games::Game {
    games::primary()
}
fn gid() -> &'static str {
    czn().id.as_str()
}
fn ctx() -> serde_json::Value {
    json!({"game_id":gid()})
}
fn game(e: &mut engine::Engine) -> &mut engine::GameState {
    e.games.get_mut(gid()).unwrap()
}
fn cdn() -> &'static str {
    &czn().install.as_ref().unwrap().cdn
}
fn upf_name() -> String {
    format!("GameManifest_{}.upf", czn().stove_id)
}
fn record(path: &str, data: &[u8], packed: &[u8]) -> String {
    format!(
        "1|F|/{path}|55|1|gz|{}|{}|{:x}|{:x}|a|",
        data.len(),
        packed.len(),
        Md5::digest(data),
        Md5::digest(packed)
    )
}
fn manifest_raw(records: Vec<String>, size: u64, packed: u64) -> Vec<u8> {
    serde_json::to_vec(&json!({"service_code":czn().stove_id,"version_no":55,"files":records,"extract_size":size.to_string(),"packed_size":packed.to_string(),"startpos":0})).unwrap()
}
struct Fixture {
    temp: tempfile::TempDir,
    i: install::Installation,
    work: PathBuf,
    raw: Vec<u8>,
    receipt: serde_json::Value,
}
fn fixture() -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let prefix = temp.path().join("prefix");
    std::fs::create_dir_all(
        prefix
            .join("drive_c/Smilegate/Games")
            .join(&czn().install.as_ref().unwrap().folder)
            .join("bin"),
    )
    .unwrap();
    std::fs::write(prefix.join("system.reg"), b"test").unwrap();
    let i = install::Installation::discover(&prefix.join("drive_c/Smilegate")).unwrap();
    let work = temp.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let raw = manifest_raw(vec![record("bin/data.txt", b"new", b"packed")], 3, 6);
    let mut receipt = manifest::plan(czn(), &i.game_dir(), &raw, 55).unwrap();
    fs::atomic(&work.join("payload"), b"new").unwrap();
    receipt["distribution_version"] = json!(54);
    receipt["published_version"] = json!(55);
    receipt["staged"] = json!([{"path":"bin/data.txt","staged_file":"payload"}]);
    receipt["installation_root"] = json!(i.game_dir());
    receipt["fresh_install"] = json!(false);
    fs::atomic(&work.join("manifest.json"), &raw).unwrap();
    fs::atomic_json(&work.join("prepared.json"), &receipt).unwrap();
    Fixture {
        temp,
        i,
        work,
        raw,
        receipt,
    }
}
fn metadata(f: &Fixture) {
    let folder = f.i.game_dir().join("combinedata_manifest");
    std::fs::create_dir(&folder).unwrap();
    let connection = rusqlite::Connection::open(folder.join("cacheii.db")).unwrap();
    connection.execute_batch("CREATE TABLE installed_info(file_name TEXT,file_size BIGINT,file_hash VARCHAR(32)); INSERT INTO installed_info VALUES('old',3,'OLD')").unwrap();
    fs::atomic_json(
        &folder.join(upf_name()),
        &json!({"game_id":czn().stove_id,"local_version":54,"unknown_public_field":"preserve"}),
    )
    .unwrap();
}
#[test]
fn manifest_records_and_plan() {
    let f = fixture();
    let plan = manifest::plan(czn(), &f.i.game_dir(), &f.raw, 55).unwrap();
    assert_eq!(plan["entries"][0]["status"], "missing");
    assert_eq!(plan["download_bytes"], 6);
    std::fs::write(f.i.game_dir().join("bin/data.txt"), b"new").unwrap();
    assert_eq!(
        manifest::plan(czn(), &f.i.game_dir(), &f.raw, 55).unwrap()["entries"][0]["status"],
        "matching"
    );
    std::fs::write(f.i.game_dir().join("bin/data.txt"), b"bad").unwrap();
    assert_eq!(
        manifest::plan(czn(), &f.i.game_dir(), &f.raw, 55).unwrap()["entries"][0]["status"],
        "modified"
    );
}
#[test]
fn manifest_rejects_unsafe_paths() {
    for path in [
        "../outside",
        "/absolute",
        "bin//file",
        "bin/CON.txt",
        "bin/a.",
        "bin/a /child",
        "bin/a:b",
        "bin/a\\b",
        "combinedata_manifest/x",
        "bin/.stove-update/x",
        "bin/a\0b",
    ] {
        let raw = manifest_raw(vec![record(path, b"new", b"packed")], 3, 6);
        assert!(manifest::parse(czn(), &raw, 55).is_err(), "{path}");
    }
}
#[test]
fn manifest_rejects_identity_sizes_and_duplicates() {
    let f = fixture();
    for (key, value) in [
        ("version_no", json!(true)),
        ("version_no", json!(56)),
        ("service_code", json!("OTHER")),
        ("extract_size", json!(4)),
        ("packed_size", json!(true)),
    ] {
        let mut v: serde_json::Value = serde_json::from_slice(&f.raw).unwrap();
        v[key] = value;
        assert!(manifest::parse(czn(), &serde_json::to_vec(&v).unwrap(), 55).is_err());
    }
    let raw = manifest_raw(
        vec![
            record("bin/a", b"new", b"packed"),
            record("bin/a", b"new", b"packed"),
        ],
        6,
        12,
    );
    assert!(manifest::parse(czn(), &raw, 55).is_err());
}
#[test]
fn manifest_url_only_exact_https_cdn() {
    let id = &czn().stove_id;
    let path = format!("/game/dpms_{id}/{id}_55.json");
    assert_eq!(
        manifest::url(czn(), &format!("http://{}{}?x=1", cdn(), path), 55).unwrap(),
        format!("https://{}{}?x=1", cdn(), path)
    );
    for url in [
        format!("https://evil.invalid{path}"),
        format!("https://{}:444{path}", cdn()),
        format!("https://u@{}{path}", cdn()),
        format!("https://{}{path}#x", cdn()),
    ] {
        assert!(manifest::url(czn(), &url, 55).is_err());
    }
}
#[test]
fn package_coordinates_and_version_summary() {
    assert!(download::package_url(czn(), &json!({"build":true,"chunk":1,"startpos":0})).is_err());
    assert!(
        download::package_url(czn(), &json!({"build":55,"chunk":2,"startpos":56}))
            .unwrap()
            .ends_with("v56/55_2.gz")
    );
    let v = updates::published(
        czn(),
        &json!({"live_version":55,"live_project_url":manifest::default_url(czn(), 55).unwrap()}),
        55,
    )
    .unwrap();
    assert_eq!(v["update_available"], false);
    assert_eq!(v["remote_older"], false);
}
#[test]
fn transaction_apply_and_archive_retains_backup() {
    let f = fixture();
    std::fs::write(f.i.game_dir().join("bin/data.txt"), b"old").unwrap();
    let mut tx = transaction::Transaction::new(czn(), &f.i.game_dir(), &f.work).unwrap();
    tx.apply(&f.raw, 55, &f.receipt, None, |_| Ok(())).unwrap();
    let archive = tx.finalize().unwrap();
    assert_eq!(
        std::fs::read(f.i.game_dir().join("bin/data.txt")).unwrap(),
        b"new"
    );
    assert_eq!(std::fs::read(archive.join("0")).unwrap(), b"old");
    assert!(!updates::recovery(Some(&f.i)));
}
#[test]
fn transaction_error_rolls_back_original() {
    let f = fixture();
    std::fs::write(f.i.game_dir().join("bin/data.txt"), b"old").unwrap();
    let mut tx = transaction::Transaction::new(czn(), &f.i.game_dir(), &f.work).unwrap();
    assert!(tx
        .apply(&f.raw, 55, &f.receipt, None, |_| Err(Error::new(
            "synthetic failure"
        )))
        .is_err());
    assert_eq!(
        std::fs::read(f.i.game_dir().join("bin/data.txt")).unwrap(),
        b"old"
    );
    assert_eq!(tx.load().unwrap()["phase"], "rolled_back");
}
#[test]
fn interrupted_transaction_can_recover() {
    let f = fixture();
    std::fs::write(f.i.game_dir().join("bin/data.txt"), b"old").unwrap();
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut tx = transaction::Transaction::new(czn(), &f.i.game_dir(), &f.work).unwrap();
        tx.apply(&f.raw, 55, &f.receipt, None, |_| {
            panic!("synthetic interruption")
        })
        .unwrap();
    }));
    assert!(outcome.is_err());
    assert_eq!(
        std::fs::read(f.i.game_dir().join("bin/data.txt")).unwrap(),
        b"new"
    );
    let mut tx = transaction::Transaction::new(czn(), &f.i.game_dir(), &f.work).unwrap();
    tx.rollback().unwrap();
    tx.finalize().unwrap();
    assert_eq!(
        std::fs::read(f.i.game_dir().join("bin/data.txt")).unwrap(),
        b"old"
    );
}
#[test]
fn corrupt_backup_blocks_recovery_before_any_write() {
    let f = fixture();
    std::fs::write(f.i.game_dir().join("bin/data.txt"), b"old").unwrap();
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut tx = transaction::Transaction::new(czn(), &f.i.game_dir(), &f.work).unwrap();
        let _ = tx.apply(&f.raw, 55, &f.receipt, None, |_| panic!("interrupted"));
    }));
    std::fs::write(
        f.i.game_dir().join(".stove-update-transaction/0"),
        b"corrupt",
    )
    .unwrap();
    let mut tx = transaction::Transaction::new(czn(), &f.i.game_dir(), &f.work).unwrap();
    assert!(tx.rollback().is_err());
    assert_eq!(
        std::fs::read(f.i.game_dir().join("bin/data.txt")).unwrap(),
        b"new"
    );
}
#[test]
fn staged_corruption_rejected_before_journal() {
    let f = fixture();
    std::fs::write(f.work.join("payload"), b"bad").unwrap();
    let mut tx = transaction::Transaction::new(czn(), &f.i.game_dir(), &f.work).unwrap();
    assert!(tx.apply(&f.raw, 55, &f.receipt, None, |_| Ok(())).is_err());
    assert!(!updates::recovery(Some(&f.i)));
}
#[test]
fn manifest_tamper_rejected() {
    let f = fixture();
    std::fs::write(f.work.join("manifest.json"), b"{}").unwrap();
    assert!(updates::summary(czn(), &f.work).is_err());
}
#[test]
fn metadata_commit_preserves_public_fields_and_schema() {
    let f = fixture();
    metadata(&f);
    let mut tx = transaction::Transaction::new(czn(), &f.i.game_dir(), &f.work).unwrap();
    tx.apply(&f.raw, 55, &f.receipt, Some(&f.i), |_| Ok(()))
        .unwrap();
    tx.finalize().unwrap();
    let state = updates::installed(f.i.game, Some(&f.i)).unwrap();
    assert_eq!(state["distribution_version"], 55);
    assert_eq!(state["tracked_files"], 1);
    assert_eq!(state["tracked_bytes"], 3);
    let value = fs::json(
        &f.i.game_dir()
            .join(format!("combinedata_manifest/{}", upf_name())),
    )
    .unwrap();
    assert_eq!(value["unknown_public_field"], "preserve");
}
#[test]
fn metadata_failure_rolls_back_database_and_version() {
    let f = fixture();
    metadata(&f);
    std::fs::write(f.i.game_dir().join("bin/data.txt"), b"old").unwrap();
    let mut tx = transaction::Transaction::new(czn(), &f.i.game_dir(), &f.work).unwrap();
    assert!(tx
        .apply(&f.raw, 55, &f.receipt, Some(&f.i), |item| {
            if item["kind"] == "metadata" {
                Err(Error::new("interrupted"))
            } else {
                Ok(())
            }
        })
        .is_err());
    assert_eq!(
        updates::installed(f.i.game, Some(&f.i)).unwrap()["distribution_version"],
        54
    );
    assert_eq!(
        std::fs::read(f.i.game_dir().join("bin/data.txt")).unwrap(),
        b"old"
    );
}
#[test]
fn fresh_destination_and_publication_never_replace() {
    let f = fixture();
    assert!(install::Installation::fresh(&f.i.root).is_err());
    let a = f.temp.path().join("new");
    let b = f.temp.path().join("existing");
    std::fs::create_dir(&a).unwrap();
    std::fs::create_dir(&b).unwrap();
    std::fs::write(b.join("keep"), b"original").unwrap();
    assert!(fs::publish(&a, &b).is_err());
    assert_eq!(std::fs::read(b.join("keep")).unwrap(), b"original");
}
#[test]
fn fresh_install_off_tree_complete_metadata() {
    let f = fixture();
    std::fs::remove_dir_all(f.i.game_dir()).unwrap();
    let install = czn().install.as_ref().unwrap();
    let records = vec![
        "0|D|/bin".to_string(),
        record(&install.sdk, b"synthetic-sdk", b"packed"),
        record(&install.loader, b"loader", b"packed").replacen("1|", "2|", 1),
        record("bin/ssr-stove-shield.exe", b"shield", b"packed").replacen("1|", "3|", 1),
    ];
    let raw = manifest_raw(records, 25, 18);
    let empty = tempfile::tempdir().unwrap();
    let mut receipt = manifest::plan(czn(), empty.path(), &raw, 55).unwrap();
    receipt["distribution_version"] = json!(0);
    receipt["published_version"] = json!(55);
    receipt["installation_root"] = json!(f.i.game_dir());
    receipt["staged"] = json!([{ "path":install.sdk,"staged_file":"sdk"},{"path":install.loader,"staged_file":"loader"},{"path":"bin/ssr-stove-shield.exe","staged_file":"shield"}]);
    for (p, data) in [
        ("sdk", b"synthetic-sdk".as_slice()),
        ("loader", b"loader"),
        ("shield", b"shield"),
    ] {
        fs::atomic(&f.work.join(p), data).unwrap();
    }
    let result = transaction::fresh(&f.i, &f.work, &raw, 55, &receipt).unwrap();
    assert_eq!(result["verified_files"], 3);
    assert_eq!(
        updates::installed(f.i.game, Some(&f.i)).unwrap()["distribution_version"],
        55
    );
    assert!(f.i.executable().is_ok());
    assert!(transaction::fresh(&f.i, &f.work, &raw, 55, &receipt).is_err());
}
#[test]
fn prefix_lock_prevents_second_writer() {
    let f = fixture();
    let dir = fs::directory(&f.i.game_dir(), false).unwrap();
    let lock = fs::Lock::at(&dir, "test.lock").unwrap();
    assert!(fs::Lock::at(&dir, "test.lock").is_err());
    drop(lock);
    assert!(fs::Lock::at(&dir, "test.lock").is_ok());
}
#[cfg(unix)]
#[test]
fn links_and_parent_traversal_never_touch_outside() {
    use std::os::unix::fs::symlink;
    let f = fixture();
    let outside = f.temp.path().join("outside");
    std::fs::create_dir(&outside).unwrap();
    std::fs::write(outside.join("data.txt"), b"keep").unwrap();
    std::fs::remove_dir(f.i.game_dir().join("bin")).unwrap();
    symlink(&outside, f.i.game_dir().join("bin")).unwrap();
    assert!(fs::directory(&f.i.game_dir().join("bin"), false).is_err());
    let plan = manifest::plan(czn(), &f.i.game_dir(), &f.raw, 55).unwrap();
    assert_eq!(plan["blocked"], true);
    let mut tx = transaction::Transaction::new(czn(), &f.i.game_dir(), &f.work).unwrap();
    assert!(tx.apply(&f.raw, 55, &f.receipt, None, |_| Ok(())).is_err());
    assert_eq!(std::fs::read(outside.join("data.txt")).unwrap(), b"keep");
    let root = fs::directory(f.temp.path(), false).unwrap();
    assert!(fs::open(&root, "../outside", false, false).is_err());
}
#[test]
fn gzip_cached_stage_validates_compressed_and_expanded() {
    let f = fixture();
    let content = b"verified content";
    let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    enc.write_all(content).unwrap();
    let packed = enc.finish().unwrap();
    let raw = manifest_raw(
        vec![record("file", content, &packed)],
        content.len() as u64,
        packed.len() as u64,
    );
    let item = manifest::parse(czn(), &raw, 55).unwrap().remove(0);
    let folder = f.temp.path().join("package");
    fs::directory(&folder, true).unwrap();
    fs::atomic(&folder.join("download.gz"), &packed).unwrap();
    let flag = AtomicBool::new(false);
    let output = download::stage(czn(), &item, &folder, &flag, |_, _| {}).unwrap();
    assert_eq!(std::fs::read(output).unwrap(), content);
    std::fs::write(folder.join("verified.bin"), b"corrupt").unwrap();
    let mut item = item;
    item["md5"] = json!("a".repeat(32));
    assert!(download::stage(czn(), &item, &folder, &flag, |_, _| {}).is_err());
    assert!(!folder.join("verified.bin").exists());
    assert!(!folder.join("expanded.tmp").exists());
}
#[test]
fn cancelled_stage_never_modifies_game() {
    let f = fixture();
    let item = manifest::parse(czn(), &f.raw, 55).unwrap().remove(0);
    let flag = AtomicBool::new(true);
    assert!(
        download::stage(
            czn(),
            &item,
            &f.temp.path().join("package"),
            &flag,
            |_, _| {}
        )
        .unwrap_err()
        .cancelled
    );
    assert!(!f.i.game_dir().join("bin/data.txt").exists());
}
#[test]
fn runtime_files_require_complete_versioned_tree() {
    let f = fixture();
    let folder =
        f.i.prefix
            .join("drive_c/Program Files (x86)/Microsoft/EdgeWebView/Application/155.0.4283.45");
    std::fs::create_dir_all(&folder).unwrap();
    for p in ["msedgewebview2.exe", "msedge.dll", "icudtl.dat"] {
        std::fs::write(folder.join(p), b"runtime").unwrap();
    }
    assert!(runtime::files_in(&[folder.parent().unwrap().to_path_buf()]));
    std::fs::remove_file(folder.join("msedge.dll")).unwrap();
    assert!(!runtime::files_in(&[folder
        .parent()
        .unwrap()
        .to_path_buf()]));
}
#[test]
fn authentication_rotation_retries_once_and_retains_identity() {
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let client = auth::Client::testing(move |_, url, _, payload| {
        assert!(url.ends_with("refresh"));
        assert_eq!(payload["refresh_token"], "old-refresh");
        count.fetch_add(1, Ordering::Relaxed);
        Ok(json!({"access_token":"new-access","refresh_token":"new-refresh"}))
    });
    let mut session = Some(auth::Session(
        json!({"access_token":"old-access","refresh_token":"old-refresh","member_no":"123"}),
    ));
    let result = client
        .authenticated(&mut session, |_, s| {
            if s.token() == "old-access" {
                Err(Error {
                    http: Some(401),
                    ..Error::new("HTTP")
                })
            } else {
                Ok(json!({"ok":true}))
            }
        })
        .unwrap();
    assert_eq!(result["ok"], true);
    assert_eq!(calls.load(Ordering::Relaxed), 1);
    assert_eq!(session.as_ref().unwrap().member(), "123");
}
#[test]
fn terms_errors_from_game_requests_name_the_game() {
    let terms = || auth::stove_error(&json!({"error":"code","code":406400}));
    let session = auth::Session(json!({"access_token":"a","refresh_token":"r","member_no":"123"}));
    let game = games::get("chaos-zero-nightmare").unwrap();
    let client = auth::Client::testing(move |_, _, _, _| Err(terms()));
    // The generic mapping stays game-agnostic.
    assert!(terms().params.is_empty());
    for error in [
        client.game(&session, game).unwrap_err(),
        client.published(&session, game, 1).unwrap_err(),
    ] {
        assert_eq!(error.key, "errors.stove.termsRequired");
        assert_eq!(error.params["game_id"], "chaos-zero-nightmare");
    }
    // Other errors are left alone.
    let other = auth::Client::testing(|_, _, _, _| Err(Error::new("errors.stove.network")));
    assert!(other.game(&session, game).unwrap_err().params.is_empty());
    assert!(other
        .published(&session, game, 1)
        .unwrap_err()
        .params
        .is_empty());
}
#[test]
fn authentication_http_policy_and_identity_change() {
    let client = auth::Client::testing(|_, _, _, _| {
        Ok(json!({"access_token":"new","refresh_token":"refresh","member":{"member_no":"456"}}))
    });
    let mut session = Some(auth::Session(
        json!({"access_token":"old","refresh_token":"refresh","member_no":"123"}),
    ));
    let error = client
        .authenticated(&mut session, |_, _| {
            Err(Error {
                http: Some(401),
                ..Error::new("HTTP")
            })
        })
        .unwrap_err();
    assert!(error.expired);
    assert_eq!(session.as_ref().unwrap().member(), "123");
}
#[test]
fn qr_begin_poll_exchange_preserves_native_headers() {
    let routes = Arc::new(Mutex::new(Vec::new()));
    let captured = routes.clone();
    let mut client = auth::Client::testing(move |_, url, headers, payload| {
        captured.lock().unwrap().push(url.to_owned());
        if url.ends_with("/qr") {
            assert_eq!(payload["login_type"], "QR_LOGIN_LAUNCHER");
            Ok(
                json!({"session":"test-qr","image":"iVBORw0KGgo=","expires_in":(now()*1000.0+60000.0) as u64}),
            )
        } else if url.contains("qr/status") {
            Ok(json!({"session":"test-qr","status":"success"}))
        } else {
            assert_eq!(headers["User-Agent"], "STOVEAPIClient/3.0");
            assert_eq!(headers["Caller-Detail"], "a".repeat(40));
            assert_eq!(
                headers["X-Utc-Offset"],
                payload["gds_info"]["utc_offset"]
                    .as_i64()
                    .unwrap()
                    .to_string()
            );
            assert_eq!(payload["provider_data"]["qr_login_session"], "test-qr");
            Ok(
                json!({"access_token":"synthetic-token","refresh_token":"synthetic-refresh","member":{"member_no":"123"}}),
            )
        }
    });
    assert!(!client.begin().unwrap().is_empty());
    let (status, session) = client.poll().unwrap();
    assert_eq!(status, 2);
    assert_eq!(session.unwrap().member(), "123");
    assert!(client.poll().is_err());
}
#[test]
fn rpc_snapshot_never_exposes_session_or_challenge() {
    let f = fixture();
    *install::TEST_LOCATION.lock().unwrap() = Some(f.temp.path().join("private"));
    let shared = Arc::new(Mutex::new(engine::Engine::new(
        Some(f.i.root.clone()),
        f.temp.path().join("pipe-bridge.exe"),
    )));
    shared.lock().unwrap().session = Some(auth::Session(
        json!({"access_token":"PRIVATE_ACCESS","refresh_token":"PRIVATE_REFRESH","member_no":"PRIVATE_MEMBER"}),
    ));
    let state = engine::Engine::dispatch(&shared, "state", &json!({}));
    let raw = state.to_string();
    for secret in ["PRIVATE_ACCESS", "PRIVATE_REFRESH", "PRIVATE_MEMBER"] {
        assert!(!raw.contains(secret));
    }
    assert_eq!(state["connected"], true);
    let shutdown = engine::Engine::dispatch(&shared, "shutdown", &json!({}));
    assert_eq!(shutdown["closed"], true);
    assert!(shared.lock().unwrap().session.is_none());
    *install::TEST_LOCATION.lock().unwrap() = None;
}
#[test]
fn rpc_unknown_action_and_no_session_have_no_effect() {
    let f = fixture();
    *install::TEST_LOCATION.lock().unwrap() = Some(f.temp.path().join("private"));
    let shared = Arc::new(Mutex::new(engine::Engine::new(
        Some(f.i.root.clone()),
        f.temp.path().join("pipe-bridge.exe"),
    )));
    let state = engine::Engine::dispatch(&shared, "unknown", &json!({}));
    assert_eq!(state["error"]["key"], "errors.engine.operationUnavailable");
    assert_eq!(
        engine::Engine::dispatch(&shared, "launch", &ctx())["connected"],
        false
    );
    assert!(!f.i.game_dir().join("bin/data.txt").exists());
    *install::TEST_LOCATION.lock().unwrap() = None;
}
#[test]
fn uninstall_confirmation_rejected_before_trash() {
    let f = fixture();
    assert!(engine::uninstall(&f.i, "wrong path").is_err());
    assert!(f.i.game_dir().exists());
}
#[test]
fn native_http_never_sends_tokens_to_unapproved_destinations() {
    let value = json!({"method":"POST","url":"https://evil.invalid/qr","headers":{"Authorization":"PRIVATE_TOKEN"},"payload":{}});
    let error = auth::checked(0, &value).unwrap_err();
    assert!(!error.to_string().contains("PRIVATE_TOKEN"));
}
#[cfg(target_os = "linux")]
#[test]
fn pidfd_close_only_signals_owned_process() {
    use std::process::{Command, Stdio};
    let mut owned = Command::new("sleep")
        .arg("30")
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let mut other = Command::new("sleep")
        .arg("30")
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let pid = owned.id();
    let start = processes::identity(pid).unwrap();
    processes::signal(pid, start + 1, false).unwrap();
    assert!(owned.try_wait().unwrap().is_none());
    processes::signal(pid, start, false).unwrap();
    assert!(!owned.wait().unwrap().success());
    assert!(other.try_wait().unwrap().is_none());
    let _ = other.kill();
    let _ = other.wait();
}

fn wait_job(shared: &engine::Shared) -> serde_json::Value {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let state = engine::Engine::dispatch(shared, "state", &json!({}));
        if state["job"]["running"] != true {
            return state;
        }
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}
fn wait_stop(shared: &engine::Shared) -> serde_json::Value {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let state = engine::Engine::dispatch(shared, "state", &json!({}));
        if state["games"][gid()]["stop"]["running"] != true {
            return state;
        }
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}
#[test]
fn rpc_background_version_rotation_and_privacy() {
    let f = fixture();
    *install::TEST_LOCATION.lock().unwrap() = Some(f.temp.path().join("private"));
    let shared = Arc::new(Mutex::new(engine::Engine::new(
        Some(f.i.root.clone()),
        f.temp.path().join("helper"),
    )));
    let count = Arc::new(AtomicUsize::new(0));
    let seen = count.clone();
    let client = auth::Client::testing(move |_, url, headers, _| {
        if url.ends_with("refresh") {
            return Ok(
                json!({"access_token":"PRIVATE_NEW","refresh_token":"PRIVATE_REFRESH","member":{"member_no":"123"}}),
            );
        }
        assert_eq!(headers["ticket"].as_str().unwrap().len(), 64);
        if seen.fetch_add(1, Ordering::Relaxed) == 0 {
            return Err(Error {
                http: Some(401),
                ..Error::new("HTTP")
            });
        }
        assert_eq!(headers["Authorization"], "bearer PRIVATE_NEW");
        Ok(json!({"live_version":55,"live_project_url":manifest::default_url(czn(), 55).unwrap()}))
    });
    {
        let mut e = shared.lock().unwrap();
        e.client = Some(client);
        e.session = Some(auth::Session(
            json!({"access_token":"PRIVATE_OLD","refresh_token":"PRIVATE_OLD_REFRESH","member_no":"123"}),
        ));
    }
    assert!(engine::Engine::dispatch(&shared, "check_updates", &ctx())["error"].is_null());
    let state = wait_job(&shared);
    assert_eq!(state["job"]["result"]["published_version"], 55);
    assert_eq!(count.load(Ordering::Relaxed), 2);
    assert!(!state.to_string().contains("PRIVATE"));
    assert_eq!(
        shared.lock().unwrap().session.as_ref().unwrap().token(),
        "PRIVATE_NEW"
    );
    *install::TEST_LOCATION.lock().unwrap() = None;
}
#[test]
fn rpc_expired_refresh_preserves_open_game_control() {
    let f = fixture();
    *install::TEST_LOCATION.lock().unwrap() = Some(f.temp.path().join("private"));
    let shared = Arc::new(Mutex::new(engine::Engine::new(
        Some(f.i.root.clone()),
        f.temp.path().join("helper"),
    )));
    {
        let mut e = shared.lock().unwrap();
        e.client = Some(auth::Client::testing(|_, _, _, _| {
            Err(Error {
                http: Some(403),
                ..Error::new("HTTP")
            })
        }));
        e.session = Some(auth::Session(
            json!({"access_token":"test","refresh_token":"test"}),
        ));
        game(&mut e).launcher = Some(launch::Launcher::testing());
    }
    engine::Engine::dispatch(&shared, "renew_session", &json!({}));
    let state = wait_job(&shared);
    assert_eq!(state["reauth_required"], true);
    assert_eq!(state["connected"], false);
    assert!(game(&mut shared.lock().unwrap()).launcher.is_some());
    *install::TEST_LOCATION.lock().unwrap() = None;
}
#[test]
fn rpc_apply_update_background_commits_and_clears_prepared() {
    let f = fixture();
    metadata(&f);
    *install::TEST_LOCATION.lock().unwrap() = Some(f.temp.path().join("private"));
    let shared = Arc::new(Mutex::new(engine::Engine::new(
        Some(f.i.root.clone()),
        f.temp.path().join("helper"),
    )));
    game(&mut shared.lock().unwrap()).prepared = Some(f.work.clone());
    engine::Engine::dispatch(&shared, "apply_update", &ctx());
    let state = wait_job(&shared);
    assert!(state["job"]["error"].is_null());
    assert_eq!(state["games"][gid()]["version"], 55);
    assert_eq!(state["games"][gid()]["prepared"], false);
    assert_eq!(state["job"]["result"]["applied"], true);
    *install::TEST_LOCATION.lock().unwrap() = None;
}
#[cfg(target_os = "linux")]
#[test]
fn rpc_stop_retains_button_and_only_closes_owned_child() {
    let f = fixture();
    *install::TEST_LOCATION.lock().unwrap() = Some(f.temp.path().join("private"));
    let shared = Arc::new(Mutex::new(engine::Engine::new(
        Some(f.i.root.clone()),
        f.temp.path().join("helper"),
    )));
    let mut tracker = processes::Tracker::new(f.i.clone()).unwrap();
    let mut child = std::process::Command::new("sleep")
        .arg("30")
        .spawn()
        .unwrap();
    let mut other = std::process::Command::new("sleep")
        .arg("30")
        .spawn()
        .unwrap();
    tracker
        .owned
        .insert(child.id(), processes::identity(child.id()).unwrap());
    tracker.seen = true;
    {
        let mut e = shared.lock().unwrap();
        game(&mut e).tracker = Some(tracker);
        game(&mut e).launcher = Some(launch::Launcher::testing());
    }
    let started = engine::Engine::dispatch(&shared, "stop_game", &ctx());
    assert_eq!(started["games"][gid()]["game_running"], true);
    let state = wait_stop(&shared);
    assert_eq!(state["games"][gid()]["stop"]["result"]["closed"], true);
    assert_eq!(state["games"][gid()]["game_running"], false);
    assert!(!child.wait().unwrap().success());
    assert!(other.try_wait().unwrap().is_none());
    let _ = other.kill();
    let _ = other.wait();
    *install::TEST_LOCATION.lock().unwrap() = None;
}

#[test]
fn regional_headers_are_real_context_and_not_country_from_language() {
    let mut client = auth::Client::testing(|_, _, headers, payload| {
        assert_eq!(headers["Accept-Language"], "es-ES");
        assert_eq!(headers["X-Lang"], "es");
        assert_eq!(headers["X-Nation"], "CA");
        assert_eq!(payload["gds_info"]["nation"], "CA");
        assert_eq!(headers["X-Timezone"], payload["gds_info"]["timezone"]);
        assert_eq!(
            headers["X-Utc-Offset"],
            payload["gds_info"]["utc_offset"]
                .as_i64()
                .unwrap()
                .to_string()
        );
        Ok(json!({"ok":true}))
    });
    client.region = region::Region {
        country: "CA".into(),
        language: "es-ES".into(),
    };
    client
        .request(
            "POST",
            "https://s-api.onstove.com/sign/v2.1/pc/signin",
            json!({"gds_info":client.region.gds().unwrap()}),
            true,
            serde_json::Value::Null,
        )
        .unwrap();
    client.region.country.clear();
    assert!(client.region.gds().is_err());
    assert_eq!(region::language("es_DO.UTF-8"), "es-DO");
    assert_eq!(region::language("en-US\r\nAuthorization: bad"), "en");
}

#[test]
fn remembered_restore_uses_rt_and_rejects_identity_change_without_retry() {
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let client = auth::Client::testing(move |_, url, _, payload| {
        assert!(url.ends_with("/sign/v2.1/pc/signin"));
        assert_eq!(payload["provider_cd"], "RT");
        assert_eq!(payload["provider_data"]["refresh_token"], "saved-refresh");
        assert!(payload["provider_data"].get("qr_login_session").is_none());
        count.fetch_add(1, Ordering::Relaxed);
        Ok(json!({"access_token":"new","refresh_token":"rotated","member":{"member_no":"456"}}))
    });
    let old = auth::Session(json!({"refresh_token":"saved-refresh","member_no":"123"}));
    assert!(client.restore(&old).err().unwrap().expired);
    assert_eq!(calls.load(Ordering::Relaxed), 1);
}

#[test]
fn rpc_remember_restore_rotation_logout_and_configuration_privacy() {
    let f = fixture();
    *install::TEST_LOCATION.lock().unwrap() = Some(f.temp.path().join("private"));
    remember::delete().unwrap();
    let make = || {
        Arc::new(Mutex::new(engine::Engine::new(
            Some(f.i.root.clone()),
            f.temp.path().join("helper"),
        )))
    };
    let shared = make();
    assert_eq!(
        engine::Engine::dispatch(&shared, "state", &json!({}))["remember_session"],
        false
    );
    {
        let mut e = shared.lock().unwrap();
        e.session = Some(auth::Session(
            json!({"access_token":"PRIVATE_ACCESS","refresh_token":"PRIVATE_REFRESH","member_no":"123"}),
        ));
    }
    let enabled = engine::Engine::dispatch(
        &shared,
        "account_settings",
        &json!({"remember_session":true}),
    );
    assert_eq!(enabled["remember_session"], true);
    assert!(enabled["error"].is_null());
    install::save_settings(&f.i, "wine").unwrap();
    assert_eq!(install::settings()["remember_session"], true);
    assert!(!install::settings().to_string().contains("PRIVATE"));
    shared.lock().unwrap().close();
    let reopened = make();
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    reopened.lock().unwrap().client = Some(auth::Client::testing(move |_, _, _, payload| {
        assert_eq!(payload["provider_cd"], "RT");
        assert_eq!(payload["provider_data"]["refresh_token"], "PRIVATE_REFRESH");
        count.fetch_add(1, Ordering::Relaxed);
        Ok(
            json!({"access_token":"PRIVATE_ROTATED_ACCESS","refresh_token":"PRIVATE_ROTATED_REFRESH","member":{"member_no":"123"}}),
        )
    }));
    engine::Engine::dispatch(&reopened, "restore_session", &json!({}));
    let state = wait_job(&reopened);
    assert_eq!(state["connected"], true);
    assert!(!state.to_string().contains("PRIVATE"));
    assert_eq!(
        remember::load().unwrap().unwrap().0["refresh_token"],
        "PRIVATE_ROTATED_REFRESH"
    );
    for _ in 0..5 {
        engine::Engine::dispatch(&reopened, "restore_session", &json!({}));
    }
    assert_eq!(calls.load(Ordering::Relaxed), 1);
    let state = engine::Engine::dispatch(&reopened, "logout", &json!({}));
    assert_eq!(state["connected"], false);
    assert_eq!(state["remember_session"], false);
    assert!(remember::load().unwrap().is_none());
    *install::TEST_LOCATION.lock().unwrap() = None;
}

#[test]
fn vault_failure_keeps_current_session_and_never_saves_plaintext() {
    let f = fixture();
    *install::TEST_LOCATION.lock().unwrap() = Some(f.temp.path().join("private"));
    let shared = Arc::new(Mutex::new(engine::Engine::new(
        Some(f.i.root.clone()),
        f.temp.path().join("helper"),
    )));
    shared.lock().unwrap().session = Some(auth::Session(
        json!({"access_token":"PRIVATE_ACCESS","refresh_token":"PRIVATE_REFRESH","member_no":"123"}),
    ));
    remember::TEST_FAIL.store(true, Ordering::Relaxed);
    let state = engine::Engine::dispatch(
        &shared,
        "account_settings",
        &json!({"remember_session":true}),
    );
    remember::TEST_FAIL.store(false, Ordering::Relaxed);
    assert_eq!(state["connected"], true);
    assert_eq!(state["remember_session"], false);
    assert_eq!(
        state["account_warning"]["key"],
        "warnings.session.vaultSaveFailed"
    );
    assert!(!install::settings().to_string().contains("PRIVATE"));
    remember::delete().unwrap();
    *install::TEST_LOCATION.lock().unwrap() = None;
}

#[test]
fn restore_network_failure_is_not_retried_by_polling_or_interpreted_as_expiration() {
    let f = fixture();
    *install::TEST_LOCATION.lock().unwrap() = Some(f.temp.path().join("private"));
    remember::save(&auth::Session(
        json!({"refresh_token":"PRIVATE_REFRESH","member_no":"123"}),
    ))
    .unwrap();
    fs::atomic_json(
        &install::config().join("settings.json"),
        &json!({"remember_session":true}),
    )
    .unwrap();
    let shared = Arc::new(Mutex::new(engine::Engine::new(
        Some(f.i.root.clone()),
        f.temp.path().join("helper"),
    )));
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    shared.lock().unwrap().client = Some(auth::Client::testing(move |_, _, _, _| {
        count.fetch_add(1, Ordering::Relaxed);
        Err(Error::new("network"))
    }));
    engine::Engine::dispatch(&shared, "restore_session", &json!({}));
    let state = wait_job(&shared);
    assert_eq!(state["remember_session"], true);
    assert_eq!(state["reauth_required"], false);
    for _ in 0..5 {
        engine::Engine::dispatch(&shared, "poll", &json!({}));
        engine::Engine::dispatch(&shared, "restore_session", &json!({}));
    }
    assert_eq!(calls.load(Ordering::Relaxed), 1);
    assert!(remember::load().unwrap().is_some());
    remember::delete().unwrap();
    *install::TEST_LOCATION.lock().unwrap() = None;
}

#[test]
fn closing_during_restore_retains_rotated_refresh_without_retaining_access() {
    let f = fixture();
    *install::TEST_LOCATION.lock().unwrap() = Some(f.temp.path().join("private"));
    remember::save(&auth::Session(
        json!({"refresh_token":"PRIVATE_OLD","member_no":"123"}),
    ))
    .unwrap();
    fs::atomic_json(
        &install::config().join("settings.json"),
        &json!({"remember_session":true}),
    )
    .unwrap();
    let shared = Arc::new(Mutex::new(engine::Engine::new(
        Some(f.i.root.clone()),
        f.temp.path().join("helper"),
    )));
    let barrier = Arc::new(std::sync::Barrier::new(2));
    let gate = barrier.clone();
    shared.lock().unwrap().client = Some(auth::Client::testing(move |_, _, _, _| {
        gate.wait();
        Ok(
            json!({"access_token":"PRIVATE_NEW_ACCESS","refresh_token":"PRIVATE_NEW_REFRESH","member":{"member_no":"123"}}),
        )
    }));
    engine::Engine::dispatch(&shared, "restore_session", &json!({}));
    shared.lock().unwrap().close();
    barrier.wait();
    wait_job(&shared);
    assert!(shared.lock().unwrap().session.is_none());
    assert_eq!(
        remember::load().unwrap().unwrap().0["refresh_token"],
        "PRIVATE_NEW_REFRESH"
    );
    remember::delete().unwrap();
    *install::TEST_LOCATION.lock().unwrap() = None;
}

#[test]
fn country_is_automatic_and_never_inferred_from_utc_offset_or_language_alone() {
    assert_eq!(
        region::country(Some("America/Santo_Domingo"), "en-US"),
        "DO"
    );
    assert_eq!(region::country(Some("America/Toronto"), "es-ES"), "CA");
    assert_eq!(region::country(Some("Europe/Madrid"), "en-US"), "ES");
    assert_eq!(region::country(Some("Etc/UTC"), "es_MX.UTF-8"), "MX");
    assert_eq!(region::country(None, "zh-Hant-TW"), "TW");
    assert_eq!(region::country(Some("Etc/UTC"), "en_us.UTF-8"), "US");
    assert_eq!(region::country(Some("Etc/GMT+4"), "en"), "");
    assert_eq!(region::country(None, "C.UTF-8"), "");
}

#[test]
fn extra_environment_parses_and_rejects_prefix_override() {
    let vars =
        crate::install::parse_env("# note\n\n__GLX_VENDOR_LIBRARY_NAME=mesa\nDXVK_HUD = fps\n")
            .unwrap();
    assert_eq!(
        vars,
        vec![
            ("__GLX_VENDOR_LIBRARY_NAME".to_string(), "mesa".to_string()),
            ("DXVK_HUD".to_string(), "fps".to_string())
        ]
    );
    assert!(crate::install::parse_env("NOEQUALS").is_err());
    assert!(crate::install::parse_env("1BAD=x").is_err());
    assert!(crate::install::parse_env("WINEPREFIX=/tmp/x").is_err());
}
mod stove_codes {
    use crate::auth::stove_error;
    use serde_json::{json, Value};
    fn rejected(code: i64, extra: Value) -> crate::Error {
        let mut result = json!({"error":"rejected","code":code});
        if let Some(map) = extra.as_object() {
            for (key, value) in map {
                result[key] = value.clone();
            }
        }
        stove_error(&result)
    }
    #[test]
    fn expired_session_codes_require_a_new_login() {
        for code in [
            40100, 40101, 40102, 40103, 40104, 515, 516, 557, 558, 401000, 9001, 44010,
        ] {
            let error = rejected(code, json!({}));
            assert!(error.expired, "{code}");
            assert_eq!(error.key, "errors.session.expired");
        }
    }
    #[test]
    fn maintenance_window_accepts_both_spellings_and_numeric_strings() {
        // 1893553445000 ms = 2030-01-02 03:04:05 UTC
        for window in [
            json!({"endDt":1893553445000_i64}),
            json!({"end_dt":1893553445000_i64}),
            json!({"endDt":"1893553445000"}),
        ] {
            let error = rejected(503100, json!({"maintenance":window}));
            assert_eq!(error.key, "errors.stove.maintenanceUntil");
            assert_eq!(error.params["end"], "2030-01-02 03:04");
        }
        for extra in [json!({}), json!({"maintenance":{"title":"T"}})] {
            let error = rejected(503100, extra);
            assert_eq!(error.key, "errors.stove.maintenance");
            assert!(error.params.is_empty());
        }
    }
    #[test]
    fn sanctions_show_the_end_when_the_server_supplies_it() {
        let error = rejected(403201, json!({"sanction":{"end_dt":"2030-05-06 07:08:09"}}));
        assert_eq!(error.key, "errors.stove.sanctionedUntil");
        assert_eq!(error.params["end"], "2030-05-06 07:08");
        let error = rejected(403101, json!({"sanction":{"end_dt":1893553445000_i64}}));
        assert_eq!(error.params["end"], "2030-01-02 03:04");
        assert_eq!(rejected(403202, json!({})).key, "errors.stove.sanctioned");
        assert_eq!(
            rejected(403201, json!({"sanction":{"end_dt":"not a date"}})).key,
            "errors.stove.sanctioned"
        );
    }
    #[test]
    fn known_codes_map_to_catalog_keys_and_unknown_codes_report_the_code() {
        assert_eq!(
            rejected(406201, json!({})).key,
            "errors.stove.regionBlocked"
        );
        assert_eq!(
            rejected(49703, json!({})).key,
            "errors.stove.captchaRequired"
        );
        assert_eq!(rejected(8000, json!({})).key, "errors.stove.tryLater");
        let error = rejected(123456, json!({}));
        assert_eq!(error.key, "errors.stove.rejected");
        assert_eq!(error.params["code"], 123456);
        let error = stove_error(&json!({"error":"code","code":-10001}));
        assert_eq!(error.params["code"], -10001);
    }
    #[test]
    fn transport_failures_never_expose_server_text() {
        let error = stove_error(&json!({"error":"http","http_status":500,"message":"SECRET"}));
        assert_eq!(error.key, "errors.stove.http");
        assert_eq!(error.params["status"], 500);
        assert_eq!(error.http, Some(500));
        assert_eq!(
            stove_error(&json!({"error":"network"})).key,
            "errors.stove.network"
        );
        assert_eq!(
            stove_error(&json!({"error":"tokens"})).key,
            "errors.stove.tokens"
        );
        let error = stove_error(&json!({"error":"envelope","message":"SECRET"}));
        assert_eq!(error.key, "errors.stove.unexpected");
        assert_eq!(error.params["kind"], "envelope");
        assert!(!rejected(49500, json!({"message":"SECRET"}))
            .to_string()
            .contains("SECRET"));
    }
}

fn synthetic(extra: &str) -> &'static games::Game {
    let text = format!(
        r#"{{"games":[{{"id":"synthetic","stove_id":"STOVE_SYNTHETIC","title":"Synthetic",
        "brand":{{"publisher":"P","hero":["S"],"artwork":"/s.webp","tagline":{{"en":"a","es":"b"}}}}{extra}}}]}}"#
    );
    Box::leak(Box::new(games::parse(&text).unwrap().games.remove(0)))
}
const SYNTHETIC_INSTALL: &str = r#","install":{"folder":"SyntheticGame","loader":"bin/loader.exe","sdk":"bin/Sdk.dll",
    "boot_files":["bin/loader.exe"],"cdn":"synthetic-dl.example.com",
    "sdk_tested":["1111111111111111111111111111111111111111111111111111111111111111"],
    "process_hints":["syntheticgame"],"upf":{"locale":"en","type_code":2},
    "manifest_format":"dpms-v1","launch":"stove-loader","launch_args":["bin/loader.exe"],"anticheat":"stove-shield","dependencies":[]}"#;
/// Shaped like Epic Seven: loader, SDK and game executable at the game root, XIGNCODE3.
const EPIC_SHAPED_INSTALL: &str = r#","experimental":true,"install":{"folder":"EpicShaped","loader":"ucldr_epic_loader_x64.exe","sdk":"BaseSDK.dll",
    "boot_files":["ucldr_epic_loader_x64.exe","epicseven.exe"],"cdn":"epic-dl.example.com",
    "sdk_tested":["1111111111111111111111111111111111111111111111111111111111111111"],
    "process_hints":["EpicSeven"],"upf":{"locale":"kr","type_code":1},
    "manifest_format":"dpms-v1","launch":"stove-loader","launch_args":["EpicSeven.exe"],"anticheat":"xigncode3","dependencies":["webview2"]}"#;

#[test]
fn install_only_paths_report_not_supported_for_news_only_games() {
    let news_only = synthetic("");
    let temp = tempfile::tempdir().unwrap();
    for error in [
        install::Installation::discover_for(news_only, temp.path()).err(),
        install::Installation::fresh_for(news_only, temp.path()).err(),
        manifest::url(news_only, "https://x.example/a", 1).err(),
        manifest::default_url(news_only, 1).err(),
        manifest::fetch(news_only, 1, None).err(),
        manifest::parse(news_only, b"{}", 1).err(),
        download::package_url(news_only, &json!({"build":1,"chunk":1,"startpos":0})).err(),
    ] {
        assert_eq!(error.unwrap().key, "errors.install.notSupported");
    }
}

#[test]
fn a_second_game_gets_its_own_paths_hosts_and_identity() {
    let game = synthetic(SYNTHETIC_INSTALL);
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("prefix/drive_c/Smilegate");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(temp.path().join("prefix/system.reg"), b"x").unwrap();
    let i = install::Installation::discover_for(game, &root).unwrap();
    // Discovery canonicalizes the root (short and long names differ on Windows).
    assert_eq!(i.game_dir(), i.root.join("Games").join("SyntheticGame"));
    assert!(i.game_dir().ends_with("Games/SyntheticGame"));
    assert!(!i
        .game_dir()
        .starts_with(czn().install.as_ref().unwrap().folder.as_str()));
    let own = "/game/dpms_STOVE_SYNTHETIC/STOVE_SYNTHETIC_7.json";
    assert_eq!(
        manifest::default_url(game, 7).unwrap(),
        format!("https://synthetic-dl.example.com{own}")
    );
    assert!(manifest::url(game, &format!("https://synthetic-dl.example.com{own}"), 7).is_ok());
    // The first game's CDN and manifest path are not valid for the second game, and vice versa.
    let foreign = format!("https://{}{own}", cdn());
    assert!(manifest::url(game, &foreign, 7).is_err());
    let czn_path = format!("/game/dpms_{0}/{0}_7.json", czn().stove_id);
    assert!(manifest::url(
        game,
        &format!("https://synthetic-dl.example.com{czn_path}"),
        7
    )
    .is_err());
    assert!(manifest::url(czn(), &format!("https://synthetic-dl.example.com{own}"), 7).is_err());
    // Manifest identity follows the game's stove id.
    let raw = serde_json::to_vec(&json!({"service_code":"STOVE_SYNTHETIC","version_no":7,"files":[],"extract_size":"0","packed_size":"0","startpos":0})).unwrap();
    assert!(manifest::parse(game, &raw, 7).is_ok());
    assert!(manifest::parse(czn(), &raw, 7).is_err());
    assert!(
        download::package_url(game, &json!({"build":7,"chunk":1,"startpos":0}))
            .unwrap()
            .starts_with("https://synthetic-dl.example.com/game/dpms_STOVE_SYNTHETIC/")
    );
    assert!(game.install().unwrap().sdk_tested(&"1".repeat(64)));
    assert!(!game
        .install()
        .unwrap()
        .sdk_tested(&czn().install.as_ref().unwrap().sdk_tested[0]));
}

// ---- Multiple games on one root ----

fn synthetic_b() -> &'static games::Game {
    synthetic(SYNTHETIC_INSTALL)
}
fn bid() -> &'static str {
    synthetic_b().id.as_str()
}
/// The first game (installed, with update metadata) and a second one that is fresh on the same root.
fn two_games() -> (Fixture, engine::Shared) {
    let f = fixture();
    metadata(&f);
    let bin = f.i.game_dir().join("bin");
    std::fs::write(bin.join("ucldr_chaoszeronightmare_gl_loader_x64.exe"), b"x").unwrap();
    *install::TEST_LOCATION.lock().unwrap() = Some(f.temp.path().join("private"));
    let shared = Arc::new(Mutex::new(engine::Engine::with_games(
        Some(f.i.root.clone()),
        f.temp.path().join("helper"),
        vec![czn(), synthetic_b()],
    )));
    (f, shared)
}
fn connect(shared: &engine::Shared) {
    shared.lock().unwrap().session = Some(auth::Session(
        json!({"access_token":"PRIVATE_ACCESS","refresh_token":"PRIVATE_REFRESH","member_no":"123"}),
    ));
}
fn error_key(state: &serde_json::Value) -> &str {
    state["error"]["key"].as_str().unwrap_or("")
}

#[test]
fn two_games_on_one_root_report_installed_and_fresh() {
    let (f, shared) = two_games();
    let state = engine::Engine::dispatch(&shared, "state", &json!({}));
    let games = state["games"].as_object().unwrap();
    assert_eq!(games.len(), 2);
    let (a, b) = (&state["games"][gid()], &state["games"][bid()]);
    assert_eq!(a["game_installed"], true);
    assert_eq!(a["fresh_destination"], false);
    assert_eq!(a["version"], 54);
    assert_eq!(b["game_installed"], false);
    assert_eq!(b["fresh_destination"], true);
    assert_eq!(b["version"], serde_json::Value::Null);
    assert_eq!(
        b["game_directory"].as_str().unwrap(),
        f.i.root
            .join("Games")
            .join("SyntheticGame")
            .to_string_lossy()
    );
    // Per-game fields no longer live at the top level.
    for key in [
        "version",
        "game_installed",
        "game_running",
        "prepared",
        "updates",
    ] {
        assert!(state.get(key).is_none(), "{key}");
    }
    assert_eq!(state["job"], serde_json::Value::Null);
    assert_eq!(state["root"].as_str().unwrap(), f.i.root.to_string_lossy());
    // Both games share the prefix and the root.
    let e = shared.lock().unwrap();
    let (ia, ib) = (
        e.games[gid()].installation.as_ref().unwrap(),
        e.games[bid()].installation.as_ref().unwrap(),
    );
    assert_eq!((&ia.root, &ia.prefix), (&ib.root, &ib.prefix));
    drop(e);
    *install::TEST_LOCATION.lock().unwrap() = None;
}

#[test]
fn unknown_missing_and_news_only_game_ids_are_refused() {
    let f = fixture();
    *install::TEST_LOCATION.lock().unwrap() = Some(f.temp.path().join("private"));
    let news_only = synthetic("");
    let shared = Arc::new(Mutex::new(engine::Engine::with_games(
        Some(f.i.root.clone()),
        f.temp.path().join("helper"),
        vec![czn(), news_only],
    )));
    connect(&shared);
    for action in [
        "launch",
        "stop_game",
        "force_stop_game",
        "check_updates",
        "prepare",
        "cancel_download",
        "apply_update",
        "recover_update",
        "verify",
        "uninstall",
        "prepare_dependencies",
        "settings",
        "update",
        "open_folder",
    ] {
        for (payload, key) in [
            (json!({}), "errors.games.unknown"),
            (json!({"game_id":"nope"}), "errors.games.unknown"),
            (json!({"game_id":null}), "errors.games.unknown"),
            (
                json!({"game_id":"synthetic"}),
                "errors.install.notSupported",
            ),
        ] {
            let state = engine::Engine::dispatch(&shared, action, &payload);
            assert_eq!(error_key(&state), key, "{action} {payload}");
        }
    }
    // The news-only game has no installation state.
    let state = engine::Engine::dispatch(&shared, "state", &json!({}));
    assert!(state["games"].get("synthetic").is_none());
    assert!(state["games"][gid()].is_object());
    *install::TEST_LOCATION.lock().unwrap() = None;
}

#[test]
fn launch_is_allowed_while_a_job_runs_for_another_game() {
    let (_f, shared) = two_games();
    connect(&shared);
    shared.lock().unwrap().job =
        json!({"kind":"apply_update","game_id":bid(),"running":true,"error":null,"result":null});
    // Game A is not touched by the job: it proceeds past the job check (and stops later).
    let a = engine::Engine::dispatch(&shared, "launch", &ctx());
    assert_ne!(error_key(&a), "errors.engine.waitForOperation");
    assert!(error_key(&a).starts_with("errors."), "{a}");
    // Game B's own files are being modified: refused.
    let b = engine::Engine::dispatch(&shared, "launch", &json!({"game_id":bid()}));
    assert_eq!(error_key(&b), "errors.engine.waitForOperation");
    // A job without a game (prefix creation, account refresh) blocks every launch.
    shared.lock().unwrap().job =
        json!({"kind":"bootstrap","game_id":null,"running":true,"error":null,"result":null});
    for id in [gid(), bid()] {
        let state = engine::Engine::dispatch(&shared, "launch", &json!({"game_id":id}));
        assert_eq!(error_key(&state), "errors.engine.waitForOperation");
    }
    *install::TEST_LOCATION.lock().unwrap() = None;
}

#[test]
fn a_job_is_refused_while_its_own_game_runs_but_allowed_while_another_runs() {
    let (f, shared) = two_games();
    {
        let mut e = shared.lock().unwrap();
        game(&mut e).prepared = Some(f.work.clone());
        game(&mut e).launcher = Some(launch::Launcher::testing());
    }
    let refused = engine::Engine::dispatch(&shared, "apply_update", &ctx());
    assert_eq!(
        error_key(&refused),
        "errors.processes.closeGameBeforeModify"
    );
    assert_eq!(refused["job"], serde_json::Value::Null);
    assert_eq!(refused["games"][gid()]["game_starting"], false);
    {
        let mut e = shared.lock().unwrap();
        game(&mut e).launcher = None;
        e.games.get_mut(bid()).unwrap().launcher = Some(launch::Launcher::testing());
    }
    let started = engine::Engine::dispatch(&shared, "apply_update", &ctx());
    assert!(started["error"].is_null(), "{started}");
    assert_eq!(started["job"]["game_id"], gid());
    let state = wait_job(&shared);
    assert!(state["job"]["error"].is_null(), "{state}");
    assert_eq!(state["job"]["game_id"], gid());
    assert_eq!(state["games"][gid()]["version"], 55);
    // The other game keeps its own state untouched.
    assert_eq!(state["games"][bid()]["version"], serde_json::Value::Null);
    *install::TEST_LOCATION.lock().unwrap() = None;
}

#[test]
fn cancel_download_requires_the_jobs_own_game() {
    let (_f, shared) = two_games();
    shared.lock().unwrap().job =
        json!({"kind":"prepare","game_id":gid(),"running":true,"error":null,"result":null});
    let wrong = engine::Engine::dispatch(&shared, "cancel_download", &json!({"game_id":bid()}));
    assert_eq!(error_key(&wrong), "errors.updates.noDownloadInProgress");
    assert!(wrong["job"]["cancelling"].is_null());
    let right = engine::Engine::dispatch(&shared, "cancel_download", &ctx());
    assert!(right["error"].is_null());
    assert_eq!(right["job"]["cancelling"], true);
    *install::TEST_LOCATION.lock().unwrap() = None;
}

#[test]
fn stopping_a_game_does_not_need_the_job_slot() {
    let (_f, shared) = two_games();
    shared.lock().unwrap().job =
        json!({"kind":"prepare","game_id":bid(),"running":true,"error":null,"result":null});
    // Nothing of ours is running: a clear per-game error, not "operation in progress".
    let state = engine::Engine::dispatch(&shared, "stop_game", &ctx());
    assert_eq!(error_key(&state), "errors.launch.noEmberGame");
    *install::TEST_LOCATION.lock().unwrap() = None;
}

/// Canonical path without the Windows verbatim prefix, as the engine stores it.
fn plain(path: &std::path::Path) -> String {
    let path = path.canonicalize().unwrap().to_string_lossy().into_owned();
    path.strip_prefix(r"\\?\")
        .map(str::to_owned)
        .unwrap_or(path)
}

#[test]
fn choosing_an_installation_keeps_the_account_session() {
    let (f, shared) = two_games();
    connect(&shared);
    let runner = "sh";
    // Another folder of the same prefix, then back to the existing installation.
    let other = f.temp.path().join("prefix/drive_c/Library");
    std::fs::create_dir_all(&other).unwrap();
    let state = engine::Engine::dispatch(
        &shared,
        "new_installation",
        &json!({"root":other,"runner":runner,"game_id":bid()}),
    );
    assert!(state["error"].is_null(), "{state}");
    assert_eq!(state["connected"], true);
    assert_eq!(state["root"].as_str().unwrap(), plain(&other));
    assert!(shared.lock().unwrap().session.is_some());
    assert_eq!(state["games"][gid()]["fresh_destination"], true);
    assert_eq!(state["games"][bid()]["fresh_destination"], true);
    assert_eq!(install::settings()["root"].as_str().unwrap(), plain(&other));
    let state = engine::Engine::dispatch(
        &shared,
        "settings",
        &json!({"root":f.i.root,"runner":runner,"game_id":gid()}),
    );
    assert!(state["error"].is_null(), "{state}");
    assert_eq!(state["connected"], true);
    assert_eq!(state["games"][gid()]["game_installed"], true);
    assert_eq!(state["games"][gid()]["version"], 54);
    assert!(shared.lock().unwrap().session.is_some());
    // The selected game being fresh at the existing root is refused (its folder is absent but A's exists).
    let state = engine::Engine::dispatch(
        &shared,
        "new_installation",
        &json!({"root":f.i.root,"runner":runner,"game_id":gid()}),
    );
    assert_eq!(error_key(&state), "errors.install.gameFolderExists");
    assert_eq!(state["connected"], true);
    // Installing the second game at the root that has only the first one is allowed.
    let state = engine::Engine::dispatch(
        &shared,
        "new_installation",
        &json!({"root":f.i.root,"runner":runner,"game_id":bid()}),
    );
    assert!(state["error"].is_null(), "{state}");
    assert_eq!(state["connected"], true);
    // An open game blocks a root change: it is the prefix everything shares.
    shared
        .lock()
        .unwrap()
        .games
        .get_mut(bid())
        .unwrap()
        .launcher = Some(launch::Launcher::testing());
    let state = engine::Engine::dispatch(
        &shared,
        "settings",
        &json!({"root":f.i.root,"runner":runner,"game_id":gid()}),
    );
    assert_eq!(
        error_key(&state),
        "errors.install.closeGameBeforeChangeInstall"
    );
    assert_eq!(state["connected"], true);
    *install::TEST_LOCATION.lock().unwrap() = None;
}

#[test]
fn bootstrap_and_account_actions_need_no_game_id_but_validate_one_when_given() {
    let (_f, shared) = two_games();
    connect(&shared);
    shared
        .lock()
        .unwrap()
        .games
        .get_mut(gid())
        .unwrap()
        .launcher = Some(launch::Launcher::testing());
    // New prefix creation still requires that no game runs.
    let state = engine::Engine::dispatch(
        &shared,
        "bootstrap",
        &json!({"prefix":"/tmp/x","runner":"sh"}),
    );
    assert_eq!(error_key(&state), "errors.install.closeGameForNewPrefix");
    let state = engine::Engine::dispatch(
        &shared,
        "bootstrap",
        &json!({"prefix":"/tmp/x","runner":"sh","game_id":"nope"}),
    );
    assert_eq!(error_key(&state), "errors.games.unknown");
    // Signing out is refused while any game runs.
    let state = engine::Engine::dispatch(&shared, "logout", &json!({}));
    assert_eq!(
        error_key(&state),
        "errors.session.closeGameBeforeDisconnect"
    );
    *install::TEST_LOCATION.lock().unwrap() = None;
}

#[test]
fn pending_update_pointer_migrates_the_old_single_game_format() {
    let f = fixture();
    metadata(&f);
    *install::TEST_LOCATION.lock().unwrap() = Some(f.temp.path().join("private"));
    let staging = install::cache().join("updates").join("update-test");
    std::fs::create_dir_all(&staging).unwrap();
    for name in ["payload", "manifest.json", "prepared.json"] {
        std::fs::copy(f.work.join(name), staging.join(name)).unwrap();
    }
    let pointer = install::config().join("pending-update.json");
    // Old format: one {root, directory} for the first catalog game.
    fs::atomic_json(&pointer, &json!({"root":f.i.root,"directory":staging})).unwrap();
    let migrated = engine::pending_pointers();
    assert_eq!(migrated.keys().collect::<Vec<_>>(), vec![gid()]);
    assert_eq!(migrated[gid()]["directory"], json!(staging));
    let engine = engine::Engine::with_games(
        Some(f.i.root.clone()),
        f.temp.path().join("helper"),
        vec![czn(), synthetic_b()],
    );
    assert_eq!(
        engine.games[gid()].prepared.as_deref(),
        Some(staging.as_path())
    );
    assert!(engine.games[bid()].prepared.is_none());
    // New format keyed by game id; the other game's entry for another root is ignored.
    fs::atomic_json(
        &pointer,
        &json!({"games":{gid():{"root":f.i.root,"directory":staging},bid():{"root":"/elsewhere","directory":staging}}}),
    )
    .unwrap();
    let engine = engine::Engine::with_games(
        Some(f.i.root.clone()),
        f.temp.path().join("helper"),
        vec![czn(), synthetic_b()],
    );
    assert_eq!(
        engine.games[gid()].prepared.as_deref(),
        Some(staging.as_path())
    );
    assert!(engine.games[bid()].prepared.is_none());
    // Applying the update clears only this game's entry and rewrites the file.
    let shared = Arc::new(Mutex::new(engine));
    engine::Engine::dispatch(&shared, "apply_update", &ctx());
    let state = wait_job(&shared);
    assert!(state["job"]["error"].is_null(), "{state}");
    let remaining = engine::pending_pointers();
    assert!(!remaining.contains_key(gid()));
    assert!(remaining.contains_key(bid()));
    let saved: serde_json::Value = fs::json(&pointer).unwrap();
    assert!(saved["games"].is_object() && saved.get("root").is_none());
    *install::TEST_LOCATION.lock().unwrap() = None;
}

#[test]
fn per_game_runner_and_environment_override_the_defaults() {
    let (f, shared) = two_games();
    let default_runner = shared.lock().unwrap().runner.clone();
    let state = engine::Engine::dispatch(&shared, "state", &json!({}));
    assert_eq!(state["games"][bid()]["runner"], json!(default_runner));
    assert_eq!(
        state["games"][bid()]["runner_override"],
        serde_json::Value::Null
    );
    fs::atomic_json(
        &install::config().join("settings.json"),
        &json!({"root":f.i.root,"runner":"global-wine","env":"A=1","games":{bid():{"runner":"sh","env":"B=2\nC=3"}}}),
    )
    .unwrap();
    let e = shared.lock().unwrap();
    let a = e.runner_for(gid());
    assert_eq!(
        (a.path.as_str(), a.env.clone()),
        (
            default_runner.as_str(),
            vec![("A".to_string(), "1".to_string())]
        )
    );
    let b = e.runner_for(bid());
    assert_eq!(b.path, "sh");
    assert_eq!(
        b.env,
        vec![
            ("B".to_string(), "2".to_string()),
            ("C".to_string(), "3".to_string())
        ]
    );
    drop(e);
    let state = engine::Engine::dispatch(&shared, "state", &json!({}));
    assert_eq!(state["games"][bid()]["runner"], "sh");
    assert_eq!(state["games"][bid()]["env"], "B=2\nC=3");
    assert_eq!(state["games"][bid()]["runner_override"], "sh");
    assert_eq!(
        state["games"][gid()]["runner_override"],
        serde_json::Value::Null
    );
    assert_eq!(state["games"][gid()]["env"], "A=1");
    // Saving overrides through the settings action; null goes back to the default.
    let state = engine::Engine::dispatch(
        &shared,
        "settings",
        &json!({"game_id":gid(),"overrides":{"runner":"env","env":"D=4"}}),
    );
    assert!(state["error"].is_null(), "{state}");
    assert_eq!(state["games"][gid()]["runner"], "env");
    assert_eq!(state["games"][gid()]["env"], "D=4");
    assert_eq!(state["games"][bid()]["runner"], "sh");
    let state = engine::Engine::dispatch(
        &shared,
        "settings",
        &json!({"game_id":bid(),"overrides":{"runner":null,"env":null}}),
    );
    assert!(state["error"].is_null(), "{state}");
    assert_eq!(
        state["games"][bid()]["runner_override"],
        serde_json::Value::Null
    );
    assert_eq!(state["games"][bid()]["env"], "A=1");
    assert_eq!(install::settings()["games"][gid()]["runner"], "env");
    assert!(install::settings()["games"].get(bid()).is_none());
    // The environment is validated and an invalid one is not saved.
    let state = engine::Engine::dispatch(
        &shared,
        "settings",
        &json!({"game_id":gid(),"overrides":{"env":"WINEPREFIX=/tmp/x"}}),
    );
    assert_eq!(error_key(&state), "errors.install.wineprefixManaged");
    assert_eq!(install::settings()["games"][gid()]["env"], "D=4");
    *install::TEST_LOCATION.lock().unwrap() = None;
}

#[test]
fn a_session_job_blocks_launch_of_every_game() {
    let (_f, shared) = two_games();
    connect(&shared);
    for kind in [
        "prepare",
        "check_updates",
        "renew_session",
        "restore_account",
    ] {
        shared.lock().unwrap().job =
            json!({"kind":kind,"game_id":gid(),"running":true,"error":null,"result":null});
        let state = engine::Engine::dispatch(&shared, "launch", &json!({"game_id":bid()}));
        assert_eq!(
            error_key(&state),
            "errors.engine.waitForOperation",
            "{kind}"
        );
    }
    // A job that does not touch the session leaves other games alone.
    shared.lock().unwrap().job =
        json!({"kind":"apply_update","game_id":gid(),"running":true,"error":null,"result":null});
    let state = engine::Engine::dispatch(&shared, "launch", &json!({"game_id":bid()}));
    assert_ne!(error_key(&state), "errors.engine.waitForOperation");
    *install::TEST_LOCATION.lock().unwrap() = None;
}

#[test]
fn bootstrap_job_is_global_and_blocks_every_launch() {
    let (f, shared) = two_games();
    connect(&shared);
    let prefix = f.temp.path().join("newprefix");
    let state = engine::Engine::dispatch(
        &shared,
        "bootstrap",
        &json!({"prefix":prefix,"runner":"sh","game_id":bid()}),
    );
    assert!(state["error"].is_null(), "{state}");
    assert!(state["job"]["game_id"].is_null(), "{state}");
    shared.lock().unwrap().job =
        json!({"kind":"bootstrap","game_id":null,"running":true,"error":null,"result":null});
    for id in [gid(), bid()] {
        let state = engine::Engine::dispatch(&shared, "launch", &json!({"game_id":id}));
        assert_eq!(error_key(&state), "errors.engine.waitForOperation");
    }
    *install::TEST_LOCATION.lock().unwrap() = None;
}

#[test]
fn prepare_dependencies_is_refused_while_another_game_runs() {
    let (_f, shared) = two_games();
    shared
        .lock()
        .unwrap()
        .games
        .get_mut(bid())
        .unwrap()
        .launcher = Some(launch::Launcher::testing());
    let state = engine::Engine::dispatch(&shared, "prepare_dependencies", &ctx());
    assert_eq!(error_key(&state), "errors.processes.closeGameBeforeModify");
    *install::TEST_LOCATION.lock().unwrap() = None;
}

#[test]
fn an_unresolvable_runner_override_is_rejected() {
    let (_f, shared) = two_games();
    let state = engine::Engine::dispatch(
        &shared,
        "settings",
        &json!({"game_id":gid(),"overrides":{"runner":"/nonexistent/wine-xyz"}}),
    );
    if !cfg!(windows) {
        assert_eq!(error_key(&state), "errors.runtime.wineNotFound");
    }
    *install::TEST_LOCATION.lock().unwrap() = None;
}

// ---- Install capabilities: launch arguments, WebView2 location, experimental games ----

#[test]
fn launch_arguments_and_webview2_follow_the_catalog() {
    let install = czn().install.as_ref().unwrap();
    assert_eq!(install.windows_launch_args(), [r"bin\ssr-stove-shield.exe"]);
    assert_eq!(
        install.webview2_loader(),
        std::path::Path::new("bin/WebView2Loader.dll")
    );
    assert_eq!(install.anticheat, games::Anticheat::StoveShield);
    assert!(!czn().experimental);
    let epic = synthetic(EPIC_SHAPED_INSTALL);
    let install = epic.install().unwrap();
    assert_eq!(install.windows_launch_args(), ["EpicSeven.exe"]);
    assert_eq!(
        install.webview2_loader(),
        std::path::Path::new("WebView2Loader.dll")
    );
    assert!(epic.experimental && install.anticheat == games::Anticheat::Xigncode3);
    assert!(games::parse(&format!(
        r#"{{"games":[{{"id":"x","stove_id":"STOVE_X","title":"X","brand":{{"publisher":"P","hero":["X"]}}{SYNTHETIC_INSTALL}}}]}}"#
    ).replace(r#""anticheat":"stove-shield""#, r#""anticheat":"other""#))
    .is_err());
}

#[test]
fn root_level_game_detects_webview2_next_to_its_sdk() {
    let f = fixture();
    let epic = synthetic(EPIC_SHAPED_INSTALL);
    let i = install::Installation::discover_for(epic, &f.i.root).unwrap();
    assert_eq!(i.webview2_loader(), i.game_dir().join("WebView2Loader.dll"));
    assert_eq!(
        f.i.webview2_loader(),
        f.i.game_dir().join("bin/WebView2Loader.dll")
    );
}

#[test]
fn root_level_game_passes_the_fresh_install_boot_file_check() {
    let f = fixture();
    let epic = synthetic(EPIC_SHAPED_INSTALL);
    let i = install::Installation::discover_for(epic, &f.i.root).unwrap();
    let records = vec![
        record("BaseSDK.dll", b"synthetic-sdk", b"packed"),
        record("ucldr_epic_loader_x64.exe", b"loader", b"packed").replacen("1|", "2|", 1),
        record("EpicSeven.exe", b"game", b"packed").replacen("1|", "3|", 1),
    ];
    let raw = serde_json::to_vec(&json!({"service_code":epic.stove_id,"version_no":55,"files":records,"extract_size":"23","packed_size":"18","startpos":0})).unwrap();
    let empty = tempfile::tempdir().unwrap();
    let mut receipt = manifest::plan(epic, empty.path(), &raw, 55).unwrap();
    receipt["distribution_version"] = json!(0);
    receipt["published_version"] = json!(55);
    receipt["installation_root"] = json!(i.game_dir());
    receipt["staged"] = json!([{"path":"BaseSDK.dll","staged_file":"sdk"},{"path":"ucldr_epic_loader_x64.exe","staged_file":"loader"},{"path":"EpicSeven.exe","staged_file":"game"}]);
    for (p, data) in [
        ("sdk", b"synthetic-sdk".as_slice()),
        ("loader", b"loader"),
        ("game", b"game"),
    ] {
        fs::atomic(&f.work.join(p), data).unwrap();
    }
    let result = transaction::fresh(&i, &f.work, &raw, 55, &receipt).unwrap();
    assert_eq!(result["verified_files"], 3);
    assert!(i.executable().is_ok());
    assert!(i.game_dir().join("EpicSeven.exe").is_file());
}

#[test]
fn experimental_games_need_explicit_acceptance_for_launch_and_install() {
    let f = fixture();
    *install::TEST_LOCATION.lock().unwrap() = Some(f.temp.path().join("private"));
    let epic = synthetic(EPIC_SHAPED_INSTALL);
    let shared = Arc::new(Mutex::new(engine::Engine::with_games(
        Some(f.i.root.clone()),
        f.temp.path().join("helper"),
        vec![czn(), epic],
    )));
    connect(&shared);
    let id = epic.id.as_str();
    let refused = "errors.games.experimentalNotAccepted";
    for (action, payload) in [
        ("launch", json!({"game_id":id})),
        ("launch", json!({"game_id":id,"accept_experimental":"yes"})),
        ("prepare", json!({"game_id":id})),
        (
            "bootstrap",
            json!({"game_id":id,"prefix":"/x","runner":"wine"}),
        ),
        (
            "new_installation",
            json!({"game_id":id,"root":f.i.root,"runner":"wine"}),
        ),
    ] {
        let state = engine::Engine::dispatch(&shared, action, &payload);
        assert_eq!(error_key(&state), refused, "{action} {payload}");
    }
    // Accepted: the request proceeds past the gate (and stops at a later check).
    for (action, payload) in [
        ("launch", json!({"game_id":id,"accept_experimental":true})),
        ("prepare", json!({"game_id":id,"accept_experimental":true})),
    ] {
        let state = engine::Engine::dispatch(&shared, action, &payload);
        assert_ne!(error_key(&state), refused, "{action}");
    }
    // A catalog game that is not experimental never asks.
    let state = engine::Engine::dispatch(&shared, "launch", &ctx());
    assert_ne!(error_key(&state), refused);
    *install::TEST_LOCATION.lock().unwrap() = None;
}

// ---- A changed STOVE SDK never blocks updating or installing ----

#[test]
fn an_update_that_changes_the_sdk_to_an_unknown_one_applies() {
    let f = fixture();
    metadata(&f);
    let sdk = &czn().install.as_ref().unwrap().sdk;
    let data = b"a newer sdk";
    let raw = manifest_raw(vec![record(sdk, data, b"packed")], data.len() as u64, 6);
    let mut receipt = manifest::plan(czn(), &f.i.game_dir(), &raw, 55).unwrap();
    receipt["distribution_version"] = json!(54);
    receipt["published_version"] = json!(55);
    receipt["staged"] = json!([{ "path":sdk,"staged_file":"sdk"}]);
    receipt["manifest_sha256"] = json!(fs::sha(&raw));
    fs::atomic(&f.work.join("sdk"), data).unwrap();
    fs::atomic(&f.work.join("manifest.json"), &raw).unwrap();
    fs::atomic_json(&f.work.join("prepared.json"), &receipt).unwrap();
    let result = updates::apply(&f.i, &f.work).unwrap();
    assert_eq!(result["version"], 55);
    assert_eq!(std::fs::read(f.i.game_dir().join(sdk)).unwrap(), data);
}

#[test]
fn a_fresh_install_without_any_sdk_record_succeeds() {
    let f = fixture();
    std::fs::remove_dir_all(f.i.game_dir()).unwrap();
    let install = czn().install.as_ref().unwrap();
    let records = vec![
        "0|D|/bin".to_string(),
        record(&install.loader, b"loader", b"packed"),
        record("bin/ssr-stove-shield.exe", b"shield", b"packed").replacen("1|", "2|", 1),
    ];
    let raw = manifest_raw(records, 12, 12);
    let empty = tempfile::tempdir().unwrap();
    let mut receipt = manifest::plan(czn(), empty.path(), &raw, 55).unwrap();
    receipt["distribution_version"] = json!(0);
    receipt["published_version"] = json!(55);
    receipt["installation_root"] = json!(f.i.game_dir());
    receipt["staged"] = json!([{ "path":install.loader,"staged_file":"loader"},{"path":"bin/ssr-stove-shield.exe","staged_file":"shield"}]);
    fs::atomic(&f.work.join("loader"), b"loader").unwrap();
    fs::atomic(&f.work.join("shield"), b"shield").unwrap();
    let result = transaction::fresh(&f.i, &f.work, &raw, 55, &receipt).unwrap();
    assert_eq!(result["verified_files"], 2);
}

#[test]
fn sdk_status_reports_tested_from_the_catalog_or_a_local_confirmation() {
    let f = fixture();
    let known = fs::sha(b"known sdk");
    let game = synthetic(&SYNTHETIC_INSTALL.replace(&"1".repeat(64), &known));
    let i = install::Installation::discover_for(game, &f.i.root).unwrap();
    let path = i.game_dir().join("bin/Sdk.dll");
    let confirmations = f.temp.path().join("private/sdk-confirmed.json");
    let inspect = || sdk::inspect_at(&i, &confirmations);
    assert!(inspect().is_none());
    assert!(sdk::status(&i).is_null());
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, b"known sdk").unwrap();
    assert!(inspect().unwrap().tested);

    std::fs::write(&path, b"changed sdk").unwrap();
    let changed = inspect().unwrap();
    assert!(!changed.tested && changed.version.is_none());
    assert_eq!(changed.label(), &changed.hash[..8]);
    for corrupt in ["not json", "[1]", r#"{"games":{"synthetic":5}}"#] {
        fs::atomic(&confirmations, corrupt.as_bytes()).unwrap();
        assert!(!inspect().unwrap().tested, "{corrupt}");
        sdk::confirm_at(&confirmations, &i, &changed.hash).unwrap();
        assert!(inspect().unwrap().tested, "{corrupt}");
    }
    sdk::confirm_at(&confirmations, &i, &changed.hash).unwrap();
    assert_eq!(
        fs::json(&confirmations).unwrap(),
        json!({"games":{"synthetic":[changed.hash]}})
    );
}
#[test]
fn unknown_stove_client_never_blocks_the_profile() {
    let f = fixture();
    *install::TEST_LOCATION.lock().unwrap() = Some(f.temp.path().join("private"));
    std::fs::create_dir_all(f.i.root.join("STOVE")).unwrap();
    std::fs::write(f.i.root.join("STOVE/STOVE.exe"), b"a newer client").unwrap();
    std::fs::write(f.i.prefix.join("user.reg"), b"[Software\\\\SGUP]\n").unwrap();
    let first = auth::profile(&f.i).unwrap();
    assert_eq!(first.caller.len(), 40);
    // The generated identity is kept.
    assert_eq!(auth::profile(&f.i).unwrap().caller, first.caller);
    *install::TEST_LOCATION.lock().unwrap() = None;
}
