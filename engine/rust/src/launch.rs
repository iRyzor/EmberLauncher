//! Private SDK worker. Account values never enter argv, environment or logs.
use crate::{
    auth::{self, Session},
    fs,
    games::{Game, LaunchStrategy},
    install::Installation,
    msg, msg_with, require, runtime, sdk, Error, Result,
};
use rand::RngCore;
use serde_json::{json, Value};
use std::{
    io::{Read, Write},
    path::Path,
    process::{Child, ChildStdin, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;
const NETWORK_ERROR: &str = "errors.launch.wineNetworkService";

/// `gds` is the user's `Region::gds()` value, the same context sent with every HTTP request.
fn information(game: &Game, gds: &Value, tokens: &Value, received: u64) -> Value {
    // Region comes from the user; the client language stays English as before.
    let mut info = json!({"game_id":game.stove_id,"access_token":tokens["access_token"],"refresh_token":tokens["refresh_token"],"env":"live","gds_isdefault_yn":"n","gds_nation":gds["nation"],"gds_regulation":gds["regulation"],"gds_timezone":gds["timezone"],"gds_utcoffset":gds["utc_offset"].to_string(),"language":"en"});
    for (source, target) in [
        ("expire_in", "expire_in"),
        ("member_no", "member_no"),
        ("user_id", "guid"),
    ] {
        if let Some(v) = tokens.get(source) {
            if !v.is_null() && v.as_str() != Some("") {
                info[target] = json!(v
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| v.to_string()));
            }
        }
    }
    if let Some(expires) = tokens["expires_in"].as_u64() {
        info["expire_time"] = json!(received.saturating_add(expires).to_string());
    }
    info
}
struct Handshake {
    handle: *mut std::ffi::c_void,
    key: Zeroizing<[u8; 32]>,
    info: Zeroizing<Vec<u8>>,
}
impl Drop for Handshake {
    fn drop(&mut self) {
        unsafe { ember_protocol::sdk::ember_sdk_free(self.handle) }
    }
}
impl Handshake {
    fn new(game: &Game, gds: &Value, mut tokens: Value, received: u64) -> Result<Self> {
        let mut info = information(game, gds, &tokens, received);
        auth::wipe(&mut tokens);
        let raw = Zeroizing::new(serde_json::to_vec(&info)?);
        auth::wipe(&mut info);
        require(
            unsafe { ember_protocol::sdk::ember_sdk_info(raw.as_ptr(), raw.len()) } == 0,
            "errors.launch.invalidSdkInfo",
        )?;
        let mut random = Zeroizing::new([0u8; 16]);
        rand::rngs::OsRng.fill_bytes(&mut *random);
        let hex = Zeroizing::new(
            random
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>(),
        );
        let mut key = Zeroizing::new([0u8; 32]);
        key.copy_from_slice(hex.as_bytes());
        Ok(Self {
            handle: ember_protocol::sdk::ember_sdk_new(),
            key,
            info: raw,
        })
    }
    fn receive(&mut self, id: u16, payload: &[u8]) -> Result<Vec<u8>> {
        let action = unsafe {
            ember_protocol::sdk::ember_sdk_step(
                self.handle,
                0,
                id as u32,
                payload.as_ptr(),
                payload.len(),
            )
        };
        // A newer SDK may send packets this build does not know. Only a bad or
        // repeated session request (1000) ends the channel.
        if action < 0 && id != 1000 {
            return Ok(Vec::new());
        }
        require(action >= 0, "errors.launch.sdkExchangeFailed")?;
        if action == 2 {
            return Ok(Vec::new());
        }
        let mut output = vec![0u8; 2 * 65535];
        let count = unsafe {
            ember_protocol::sdk::ember_sdk_responses(
                payload.as_ptr(),
                payload.len(),
                self.key.as_ptr(),
                self.key.len(),
                self.info.as_ptr(),
                self.info.len(),
                output.as_mut_ptr(),
                output.len(),
            )
        };
        require(count >= 0, "errors.launch.sdkResponsesFailed")?;
        output.truncate(count as usize);
        require(
            unsafe { ember_protocol::sdk::ember_sdk_step(self.handle, 1, 0, std::ptr::null(), 0) }
                == 0,
            "errors.launch.invalidSdkState",
        )?;
        Ok(output)
    }
    fn heartbeat(&self) -> u64 {
        unsafe { ember_protocol::sdk::ember_sdk_step(self.handle, 3, 0, std::ptr::null(), 0) }
            .max(0) as u64
    }
}
fn reader(
    mut stream: impl Read + Send + 'static,
    chunk: usize,
) -> mpsc::Receiver<std::io::Result<Vec<u8>>> {
    let (tx, rx) = mpsc::sync_channel(4);
    thread::spawn(move || loop {
        let mut buffer = vec![0u8; chunk];
        let result = stream.read(&mut buffer).map(|n| {
            buffer.truncate(n);
            buffer
        });
        let finished = result.as_ref().map_or(true, |b| b.is_empty());
        if tx.send(result).is_err() || finished {
            break;
        }
    });
    rx
}
fn status(state: &Arc<Mutex<Value>>, phase: &str, detail: &str, heartbeats: u64) {
    if let Ok(mut v) = state.lock() {
        *v = json!({"phase":phase,"detail":msg(detail),"heartbeats":heartbeats});
    }
}
/// The message for a failed launch. `untested` names an SDK that is not known to
/// work and did not connect during this launch.
fn failure_detail(error: &str, channel_config: bool, untested: Option<&str>) -> Value {
    if error == NETWORK_ERROR {
        msg(NETWORK_ERROR)
    } else if channel_config {
        msg("errors.launch.sdkChannelConfigNeedsReview")
    } else if let Some(version) = untested {
        msg_with(
            "errors.launch.untestedSdkFailed",
            json!({ "version": version }),
        )
    } else {
        msg("errors.launch.sdkStartupExchangeFailed")
    }
}
pub struct Launcher {
    pub state: Arc<Mutex<Value>>,
    /// An untested SDK completed the connection during this launch.
    confirmed: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    done: mpsc::Receiver<()>,
    thread: Option<thread::JoinHandle<()>>,
}
impl Launcher {
    pub fn start(
        i: Installation,
        runner: crate::runtime::Runner,
        helper: std::path::PathBuf,
        tokens: Value,
        gds: Value,
    ) -> Result<Self> {
        i.executable()?;
        require(
            helper.is_file() && (cfg!(windows) || crate::runtime::resolve(&runner.path).is_some()),
            "errors.launch.missingWineOrComponent",
        )?;
        let users = if cfg!(windows) {
            std::env::var_os("LOCALAPPDATA")
                .map(|p| vec![std::path::PathBuf::from(p)])
                .unwrap_or_default()
        } else {
            std::fs::read_dir(i.prefix.join("drive_c/users"))
                .map(|r| {
                    r.flatten()
                        .map(|e| e.path().join("AppData/Local"))
                        .collect()
                })
                .unwrap_or_default()
        };
        // Not a reason to refuse the launch; it only explains a later failure.
        let mut channel_config = false;
        for user in users {
            if let Ok(entries) = std::fs::read_dir(user) {
                for entry in entries.flatten() {
                    if entry
                        .file_name()
                        .to_string_lossy()
                        .starts_with("STOVEPCSDK3")
                        && entry.path().join("StoveConfigs/launcherData.json").exists()
                    {
                        channel_config = true;
                    }
                }
            }
        }
        let lock = fs::Lock::game(&i.game_dir())?;
        // The SDK never blocks a launch, whatever its hash, or if it is missing.
        let untested = sdk::inspect(&i).filter(|s| !s.tested);
        let confirmed = Arc::new(AtomicBool::new(false));
        let local_confirmed = confirmed.clone();
        let state = Arc::new(Mutex::new(
            json!({"phase":"launch_preparing","detail":msg("state.preparingSdkChannel"),"heartbeats":0}),
        ));
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, done) = mpsc::channel();
        let local_state = state.clone();
        let local_stop = stop.clone();
        let thread = thread::spawn(move || {
            let _lock = lock;
            let mut tokens = Session(tokens);
            let received = tokens.0["_received_at_ms"]
                .as_u64()
                .unwrap_or((crate::now() * 1000.0) as u64);
            let connected = || {
                if let Some(sdk) = &untested {
                    if !local_confirmed.swap(true, Ordering::Relaxed) {
                        // Failing to remember it only brings the notice back.
                        let _ = sdk::confirm(&i, &sdk.hash);
                    }
                }
            };
            let result = Handshake::new(i.game, &gds, std::mem::take(&mut tokens.0), received)
                .and_then(|handshake| {
                    worker(
                        &i,
                        &runner,
                        &helper,
                        handshake,
                        &local_state,
                        &local_stop,
                        &connected,
                    )
                });
            if let Err(error) = result {
                if !local_stop.load(Ordering::Relaxed) {
                    let failed = untested
                        .as_ref()
                        .filter(|_| !local_confirmed.load(Ordering::Relaxed))
                        .map(|s| s.label());
                    let detail = failure_detail(&error.key, channel_config, failed);
                    if let Ok(mut v) = local_state.lock() {
                        *v = json!({"phase":"launch_error","detail":detail,"heartbeats":0});
                    }
                }
            }
            let _ = tx.send(());
        });
        Ok(Self {
            state,
            confirmed,
            stop,
            done,
            thread: Some(thread),
        })
    }
    pub fn snapshot(&self) -> Value {
        self.state.lock().map(|s| s.clone()).unwrap_or(
            json!({"phase":"launch_error","detail":msg("errors.engine.unavailable"),"heartbeats":0}),
        )
    }
    pub fn sdk_confirmed(&self) -> bool {
        self.confirmed.load(Ordering::Relaxed)
    }
    pub fn close(&mut self) {
        if self.thread.is_none() {
            return;
        }
        self.stop.store(true, Ordering::Relaxed);
        if self.done.recv_timeout(Duration::from_secs(6)).is_ok() {
            if let Some(t) = self.thread.take() {
                let _ = t.join();
            }
        } else {
            self.thread.take();
        }
    }
}
impl Drop for Launcher {
    fn drop(&mut self) {
        self.close()
    }
}
struct Bridge(Child);
impl Drop for Bridge {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
fn writer(
    mut stream: ChildStdin,
    stop: Arc<AtomicBool>,
) -> (mpsc::SyncSender<Vec<u8>>, mpsc::Receiver<bool>) {
    let (tx, rx) = mpsc::sync_channel::<Vec<u8>>(1);
    let (ack, done) = mpsc::channel();
    thread::spawn(move || {
        while let Ok(frame) = rx.recv() {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            let ok = stream
                .write_all(&frame)
                .and_then(|_| stream.flush())
                .is_ok();
            let _ = ack.send(ok);
            if !ok {
                break;
            }
        }
    });
    (tx, done)
}
fn worker(
    i: &Installation,
    runner: &runtime::Runner,
    helper: &Path,
    mut handshake: Handshake,
    state: &Arc<Mutex<Value>>,
    stop: &Arc<AtomicBool>,
    connected: &dyn Fn(),
) -> Result<()> {
    let pipe = format!(
        r"\\.\pipe\15BADE76-0E87-422B-A75B-B2049FE5F5F5\{}",
        i.game.stove_id
    );
    let mut command = runtime::command(runner, &i.prefix, helper);
    command
        .args([&pipe, "300"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut bridge = Bridge(command.spawn()?);
    let stderr = reader(
        bridge
            .0
            .stderr
            .take()
            .ok_or_else(|| Error::new("errors.launch.channelUnavailable"))?,
        512,
    );
    let stdout = reader(
        bridge
            .0
            .stdout
            .take()
            .ok_or_else(|| Error::new("errors.launch.channelUnavailable"))?,
        65535,
    );
    let (tx, ack) = writer(
        bridge
            .0
            .stdin
            .take()
            .ok_or_else(|| Error::new("errors.launch.channelUnavailable"))?,
        stop.clone(),
    );
    let mut diagnostics = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(45);
    loop {
        if stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        require(
            Instant::now() < deadline,
            "errors.launch.commComponentTimeout",
        )?;
        match stderr.recv_timeout(Duration::from_millis(500)) {
            Ok(Ok(data)) => {
                require(
                    !data.is_empty() && diagnostics.len() + data.len() <= 8192,
                    "errors.launch.componentUnavailable",
                )?;
                diagnostics.extend(data);
                let clean: Vec<_> = diagnostics
                    .iter()
                    .filter(|b| **b != b'\r')
                    .copied()
                    .collect();
                if clean
                    .split(|byte| *byte == b'\n')
                    .any(|line| line.starts_with(b"NETWORK_ERROR="))
                {
                    return Err(Error::new(NETWORK_ERROR));
                }
                if clean.windows(11).any(|w| w == b"PIPE_READY\n") {
                    break;
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => (),
            _ => return Err(Error::new("errors.launch.componentUnavailable")),
        }
    }
    if stop.load(Ordering::Relaxed) {
        return Ok(());
    }
    let mut game = match i.install.launch {
        LaunchStrategy::StoveLoader => {
            let mut command = runtime::command(runner, &i.prefix, i.windows(&i.executable()?)?);
            command
                .args(i.install.windows_launch_args())
                .current_dir(i.game_dir());
            command.spawn()?
        }
    };
    status(
        state,
        "launch_waiting_sdk",
        "state.gameStartedWaitingSdk",
        0,
    );
    let mut decoder = ember_protocol::codec::Decoder::new();
    let mut deadline = Instant::now() + Duration::from_secs(180);
    struct Packets(Vec<(u16, Vec<u8>)>);
    unsafe extern "C" fn sink(
        context: *mut std::ffi::c_void,
        id: u16,
        data: *const u8,
        size: usize,
    ) -> i32 {
        (*(context as *mut Packets))
            .0
            .push((id, std::slice::from_raw_parts(data, size).to_vec()));
        0
    }
    while !stop.load(Ordering::Relaxed) {
        let _ = game.try_wait();
        require(
            Instant::now() < deadline,
            "errors.launch.sdkConnectionTimeout",
        )?;
        match stdout.recv_timeout(Duration::from_millis(500)) {
            Ok(Ok(data)) => {
                if data.is_empty() {
                    require(decoder.finish() == 0, "errors.launch.sdkPackageIncomplete")?;
                    status(
                        state,
                        "launch_closed",
                        "state.sdkConnectionClosed",
                        handshake.heartbeat(),
                    );
                    return Ok(());
                }
                let mut packets = Packets(Vec::new());
                require(
                    unsafe { decoder.feed(&data, sink, (&mut packets as *mut Packets).cast()) }
                        == 0,
                    "errors.launch.sdkPackageInvalid",
                )?;
                for (id, payload) in packets.0 {
                    let response = handshake.receive(id, &payload)?;
                    if !response.is_empty() {
                        tx.send(response)
                            .map_err(|_| Error::new("errors.launch.channelUnavailable"))?;
                        require(
                            ack.recv_timeout(Duration::from_secs(5)).unwrap_or(false),
                            "errors.launch.channelNoResponses",
                        )?;
                    }
                    if unsafe {
                        ember_protocol::sdk::ember_sdk_step(
                            handshake.handle,
                            2,
                            0,
                            std::ptr::null(),
                            0,
                        )
                    } == 1
                    {
                        deadline = Instant::now() + Duration::from_secs(300);
                        status(
                            state,
                            "launch_info_sent",
                            "state.sessionDataSent",
                            handshake.heartbeat(),
                        );
                        if handshake.heartbeat() >= 1 {
                            connected();
                        }
                    }
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => (),
            _ => return Err(Error::new("errors.launch.sdkChannelUnavailable")),
        }
    }
    Ok(())
}

#[cfg(test)]
impl Launcher {
    pub(crate) fn testing() -> Self {
        let (_tx, done) = mpsc::channel();
        Self {
            state: Arc::new(Mutex::new(
                json!({"phase":"launch_info_sent","detail":msg("state.sessionDataSent"),"heartbeats":1}),
            )),
            confirmed: Arc::new(AtomicBool::new(false)),
            stop: Arc::new(AtomicBool::new(false)),
            done,
            thread: None,
        }
    }
}

#[cfg(all(test, unix))]
mod network_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn fragmented_network_failure_blocks_game_before_launch_without_exposing_details() {
        let temp = tempfile::tempdir().unwrap();
        let runner = temp.path().join("runner");
        std::fs::write(
            &runner,
            "#!/bin/sh\nprintf 'Wine startup notice\\nNETWORK_' >&2\nsleep 0.05\nprintf 'ERROR=1058\\n' >&2\nexit 6\n",
        ).unwrap();
        std::fs::set_permissions(&runner, std::fs::Permissions::from_mode(0o700)).unwrap();
        let installation = Installation {
            root: temp.path().join("absent-library"),
            prefix: temp.path().to_owned(),
            game: crate::games::primary(),
            install: crate::games::primary().install().unwrap(),
        };
        let state = Arc::new(Mutex::new(json!({})));
        let stop = Arc::new(AtomicBool::new(false));
        let error = worker(
            &installation,
            &runtime::Runner::new(runner.to_str().unwrap(), vec![]),
            &temp.path().join("helper.exe"),
            Handshake::new(
                installation.game,
                &json!({"nation":"US","regulation":"ETC","timezone":"Etc/UTC","utc_offset":0,"lang":"en"}),
                json!({"access_token":"synthetic-access", "refresh_token":"synthetic-refresh"}),
                0,
            )
            .unwrap(),
            &state,
            &stop,
            &|| panic!("a failed launch never connects"),
        )
        .unwrap_err();
        assert_eq!(error.key, NETWORK_ERROR);
        assert!(error.params.is_empty());
        assert!(!error.to_string().contains("1058"));
        assert!(!error.to_string().contains("synthetic"));
        assert!(!installation.root.exists());
    }
}

#[cfg(test)]
mod sdk_tolerance_tests {
    use super::*;

    fn handshake() -> Handshake {
        Handshake::new(
            crate::games::primary(),
            &json!({"nation":"US","regulation":"ETC","timezone":"Etc/UTC","utc_offset":0,"lang":"en"}),
            json!({"access_token":"synthetic-access", "refresh_token":"synthetic-refresh"}),
            0,
        )
        .unwrap()
    }

    #[test]
    fn unknown_packets_and_odd_heartbeats_are_ignored() {
        let mut handshake = handshake();
        for (id, payload) in [
            (4242u16, br#"{"code":0,"value":""}"#.as_slice()),
            (1001, br#"{"code":0,"value":"new-shape"}"#),
            (1001, b"not json"),
            (4242, br#"{"code":9}"#),
        ] {
            assert!(handshake.receive(id, payload).unwrap().is_empty());
        }
        assert_eq!(handshake.heartbeat(), 0);
    }

    #[test]
    fn a_bad_or_repeated_session_request_still_fails() {
        let bad = handshake().receive(1000, br#"{"code":0,"value":{}}"#);
        assert_eq!(bad.unwrap_err().key, "errors.launch.sdkExchangeFailed");
        let mut handshake = handshake();
        // The state after the responses were sent.
        let committed = unsafe {
            ember_protocol::sdk::ember_sdk_step(handshake.handle, 1, 0, std::ptr::null(), 0)
        };
        assert_eq!(committed, 0);
        let repeated = handshake.receive(1000, br#"{"code":0,"value":{"processId":"1"}}"#);
        assert_eq!(repeated.unwrap_err().key, "errors.launch.sdkExchangeFailed");
    }

    #[test]
    fn failure_detail_prefers_the_most_specific_cause() {
        assert_eq!(
            failure_detail(NETWORK_ERROR, true, Some("1.2"))["key"],
            NETWORK_ERROR
        );
        assert_eq!(
            failure_detail("x", true, Some("1.2"))["key"],
            "errors.launch.sdkChannelConfigNeedsReview"
        );
        let untested = failure_detail("x", false, Some("1.2"));
        assert_eq!(untested["key"], "errors.launch.untestedSdkFailed");
        assert_eq!(untested["params"]["version"], "1.2");
        assert_eq!(
            failure_detail("x", false, None)["key"],
            "errors.launch.sdkStartupExchangeFailed"
        );
    }
}

#[cfg(test)]
mod information_tests {
    use super::*;

    #[test]
    fn sdk_information_uses_the_users_region_and_the_games_id() {
        let game = crate::games::primary();
        let gds = json!({"is_default":false,"nation":"ES","regulation":"ETC","timezone":"Europe/Madrid","utc_offset":60,"lang":"es"});
        let info = information(
            game,
            &gds,
            &json!({"access_token":"a","refresh_token":"r"}),
            0,
        );
        assert_eq!(info["game_id"], game.stove_id.as_str());
        assert_eq!(info["gds_nation"], "ES");
        assert_eq!(info["gds_timezone"], "Europe/Madrid");
        assert_eq!(info["gds_utcoffset"], "60");
        assert_eq!(info["gds_regulation"], "ETC");
        assert_eq!(info["language"], "en");
        let west = json!({"nation":"US","regulation":"ETC","timezone":"America/New_York","utc_offset":-300,"lang":"en"});
        assert_eq!(
            information(game, &west, &json!({}), 0)["gds_utcoffset"],
            "-300"
        );
        let text = info.to_string();
        assert!(!text.contains("DO") && !text.contains("Santo_Domingo"));
    }

    #[test]
    fn region_context_feeds_the_information_fields() {
        let region = crate::region::Region {
            country: "DE".into(),
            language: "de-DE".into(),
        };
        let gds = region.gds().unwrap();
        let info = information(crate::games::primary(), &gds, &json!({}), 0);
        assert_eq!(info["gds_nation"], "DE");
        assert_eq!(info["language"], "en");
        assert_eq!(info["gds_utcoffset"], "0");
    }
}
