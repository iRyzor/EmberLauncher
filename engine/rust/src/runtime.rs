use crate::{
    fs,
    games::Dependency,
    install::{cache, Installation},
    now, processes, require, Error, Result,
};
use serde_json::{json, Value};
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, ExitStatus, Stdio},
    time::{Duration, Instant},
};
/// A Wine/Proton executable plus the extra environment it runs with. The effective
/// values are resolved per game (game override, else the global default).
#[derive(Clone, Debug)]
pub struct Runner {
    pub path: String,
    pub env: Vec<(String, String)>,
}
impl Runner {
    pub fn new(path: impl Into<String>, env: Vec<(String, String)>) -> Self {
        Self {
            path: path.into(),
            env,
        }
    }
}
pub fn command(runner: &Runner, prefix: &Path, exe: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut c = if cfg!(windows) {
        Command::new(exe)
    } else {
        let dist = proton_dist(Path::new(&runner.path));
        let mut c =
            Command::new(resolve(&runner.path).unwrap_or_else(|| runner.path.clone().into()));
        c.arg(exe)
            .env("WINEPREFIX", prefix)
            .env("WINEDEBUG", "-all");
        if let Some(dist) = dist {
            proton_env(&mut c, &dist);
        }
        c.envs(runner.env.iter().cloned());
        c
    };
    c.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x08000000);
    }
    c
}
/// Proton's `dist` directory (`files` or `dist`) for a Proton install directory
/// or the `bin/wine` executable inside one.
fn proton_dist(path: &Path) -> Option<PathBuf> {
    let dist = if path.is_dir() {
        ["files", "dist"]
            .iter()
            .map(|n| path.join(n))
            .find(|d| d.join("bin/wine").is_file())?
    } else if path.file_name()? == "wine" && path.parent()?.file_name()? == "bin" {
        path.parent()?.parent()?.to_path_buf()
    } else {
        return None;
    };
    (dist.join("bin/wine").is_file() && dist.join("lib/wine").is_dir()).then_some(dist)
}
fn proton_env(c: &mut Command, dist: &Path) {
    let lib = dist.join("lib");
    let join = |paths: Vec<PathBuf>, old: Option<std::ffi::OsString>| {
        let mut all = paths;
        all.extend(old.iter().flat_map(std::env::split_paths));
        std::env::join_paths(all).unwrap_or_default()
    };
    c.env(
        "LD_LIBRARY_PATH",
        join(
            vec![lib.join("x86_64-linux-gnu"), lib.join("i386-linux-gnu")],
            std::env::var_os("LD_LIBRARY_PATH"),
        ),
    )
    .env(
        "WINEDLLPATH",
        join(
            vec![lib.join("vkd3d"), lib.join("wine")],
            std::env::var_os("WINEDLLPATH"),
        ),
    )
    .env(
        "PATH",
        join(vec![dist.join("bin")], std::env::var_os("PATH")),
    );
}
/// Wine executable for a runner: a Proton directory, a path, or a name on `PATH`.
pub fn resolve(runner: &str) -> Option<PathBuf> {
    match proton_dist(Path::new(runner)) {
        Some(dist) => Some(dist.join("bin/wine")),
        None => which::which(runner).ok(),
    }
}
/// `wine` when available, otherwise the preferred detected Proton build.
pub fn default_runner() -> String {
    if cfg!(windows) {
        return "native".into();
    }
    if which::which("wine").is_ok() {
        return "wine".into();
    }
    let runners = runners();
    runners
        .iter()
        .rev()
        .find(|(n, _, _)| n.contains("GE"))
        .or(runners.first())
        .map_or("wine".into(), |(_, p, _)| p.to_string_lossy().into())
}
/// Wine and Proton builds found on this system: `(name, runner path, kind)`.
///
/// The scan touches the filesystem heavily and the UI requests a snapshot every
/// second, so results are cached briefly and reused across snapshots.
pub fn runners_cached() -> Vec<(String, PathBuf, &'static str)> {
    static CACHE: std::sync::Mutex<Option<(Instant, Vec<(String, PathBuf, &'static str)>)>> =
        std::sync::Mutex::new(None);
    const TTL: Duration = Duration::from_secs(10);
    let mut cache = CACHE.lock().unwrap();
    if let Some((at, runners)) = cache.as_ref() {
        if at.elapsed() < TTL {
            return runners.clone();
        }
    }
    let runners = runners();
    *cache = Some((Instant::now(), runners.clone()));
    runners
}

/// Scans Wine and Proton builds installed on this system.
pub fn runners() -> Vec<(String, PathBuf, &'static str)> {
    let Some(home) = directories::BaseDirs::new().map(|d| d.home_dir().to_path_buf()) else {
        return Vec::new();
    };
    let data = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".local/share"));
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".config"));
    let flatpak = home.join(".var/app");
    let steam_flatpak = flatpak.join("com.valvesoftware.Steam");
    let mut found: Vec<(String, PathBuf, &'static str)> = Vec::new();
    let mut add = |name: String, path: PathBuf, kind: &'static str| {
        let real = std::fs::canonicalize(&path).unwrap_or(path.clone());
        if !found
            .iter()
            .any(|(_, p, _)| std::fs::canonicalize(p).ok().as_ref() == Some(&real))
        {
            found.push((name, path, kind));
        }
    };
    if let Ok(path) = which::which("wine") {
        add("wine (sistema)".into(), path, "wine");
    }
    for steam in [
        data.join("Steam"),
        home.join(".steam/steam"),
        steam_flatpak.join(".local/share/Steam"),
        steam_flatpak.join(".steam/steam"),
    ] {
        for dir in ["compatibilitytools.d", "steamapps/common"] {
            let Ok(entries) = std::fs::read_dir(steam.join(dir)) else {
                continue;
            };
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                if (dir == "compatibilitytools.d" || name.starts_with("Proton"))
                    && proton_dist(&entry.path()).is_some()
                {
                    add(name, entry.path(), "proton");
                }
            }
        }
    }
    // Runner folders that contain a `bin/wine` (Lutris, Bottles, Heroic) or Proton builds.
    for (label, dir) in [
        ("Lutris", data.join("lutris/runners/wine")),
        (
            "Lutris",
            flatpak.join("net.lutris.Lutris/data/lutris/runners/wine"),
        ),
        ("Bottles", data.join("bottles/runners")),
        (
            "Bottles",
            flatpak.join("com.usebottles.bottles/data/bottles/runners"),
        ),
        ("Heroic", config.join("heroic/tools/wine")),
        ("Heroic", config.join("heroic/tools/proton")),
        (
            "Heroic",
            flatpak.join("com.heroicgameslauncher.hgl/config/heroic/tools/wine"),
        ),
        (
            "Heroic",
            flatpak.join("com.heroicgameslauncher.hgl/config/heroic/tools/proton"),
        ),
        ("Wine", PathBuf::from("/opt")),
    ] {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            if label == "Wine" && !name.starts_with("wine") {
                continue;
            }
            if proton_dist(&path).is_some() {
                add(format!("{name} ({label})"), path, "proton");
            } else if path.join("bin/wine").is_file() {
                add(format!("{name} ({label})"), path.join("bin/wine"), "wine");
            }
        }
    }
    found.sort_by(|a, b| a.0.cmp(&b.0));
    found
}
pub fn run(command: &mut Command, seconds: u64) -> Result<ExitStatus> {
    let mut child = command.spawn()?;
    let deadline = Instant::now() + Duration::from_secs(seconds);
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(Error::new("errors.runtime.operationTimeout"));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}
pub fn probe(i: &Installation, runner: &Runner, helper: &Path) -> Option<String> {
    let sdk = i.game_dir().join("bin/WebView2Loader.dll");
    if !sdk.is_file() {
        return None;
    }
    let probe = helper.with_file_name("webview-probe.exe");
    if !probe.is_file() {
        return None;
    }
    let mut c = command(runner, &i.prefix, probe);
    c.arg(i.windows(&sdk).ok()?).stdout(Stdio::piped());
    let mut child = c.spawn().ok()?;
    let stdout = child.stdout.take()?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let result = stdout.take(513).read_to_end(&mut buf);
        let _ = tx.send((result, buf));
    });
    let deadline = Instant::now() + Duration::from_secs(20);
    let status = loop {
        if let Ok(Some(status)) = child.try_wait() {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    if !status.success() {
        return None;
    }
    let (result, raw) = rx.recv_timeout(Duration::from_secs(1)).ok()?;
    result.ok()?;
    let text = std::str::from_utf8(&raw)
        .ok()?
        .strip_prefix("WEBVIEW2_VERSION=")?
        .strip_suffix('\n')?
        .trim_end_matches('\r');
    if valid_version(text) {
        Some(text.into())
    } else {
        None
    }
}
fn valid_version(s: &str) -> bool {
    s.len() <= 128
        && s.split('.').count() == 4
        && s.split('.')
            .all(|p| !p.is_empty() && p.bytes().all(|c| c.is_ascii_digit()))
}
pub fn files(i: &Installation) -> bool {
    let mut folders = if cfg!(windows) {
        ["PROGRAMFILES(X86)", "PROGRAMFILES", "LOCALAPPDATA"]
            .iter()
            .filter_map(|k| std::env::var_os(k).map(PathBuf::from))
            .map(|p| p.join("Microsoft/EdgeWebView/Application"))
            .collect::<Vec<_>>()
    } else {
        vec![
            i.prefix
                .join("drive_c/Program Files (x86)/Microsoft/EdgeWebView/Application"),
            i.prefix
                .join("drive_c/Program Files/Microsoft/EdgeWebView/Application"),
        ]
    };
    if let Ok(users) = std::fs::read_dir(i.prefix.join("drive_c/users")) {
        for u in users.flatten() {
            folders.push(
                u.path()
                    .join("AppData/Local/Microsoft/EdgeWebView/Application"),
            );
        }
    }
    files_in(&folders)
}
pub(crate) fn files_in(folders: &[PathBuf]) -> bool {
    folders.iter().any(|p| {
        std::fs::read_dir(p).ok().is_some_and(|dirs| {
            dirs.flatten().any(|e| {
                valid_version(&e.file_name().to_string_lossy())
                    && ["msedgewebview2.exe", "msedge.dll", "icudtl.dat"]
                        .iter()
                        .all(|n| e.path().join(n).is_file())
            })
        })
    })
}
pub fn require_runtime(i: &Installation, runner: &Runner, helper: &Path) -> Result<()> {
    for dependency in &i.install.dependencies {
        match dependency {
            Dependency::Webview2 => {
                let ready = if i.game_dir().join("bin/WebView2Loader.dll").is_file() {
                    probe(i, runner, helper).is_some()
                } else {
                    files(i)
                };
                require(ready, "errors.runtime.webview2NotDetected")?;
            }
        }
    }
    Ok(())
}
fn allowed(url: &reqwest::Url) -> bool {
    url.scheme() == "https"
        && matches!(
            url.host_str(),
            Some("go.microsoft.com" | "msedge.sf.dl.delivery.mp.microsoft.com")
        )
        && url.username().is_empty()
        && url.password().is_none()
        && url.port_or_known_default() == Some(443)
}
fn installer(progress: &mut impl FnMut(Value)) -> Result<PathBuf> {
    const URL: &str = "https://go.microsoft.com/fwlink/?linkid=2124701";
    const MAX: u64 = 300 * 1024 * 1024;
    let folder = cache().join("runtimes");
    let dir = fs::directory(&folder, true)?;
    let _lock = fs::Lock::at(&dir, ".download.lock")?;
    let target = folder.join("MicrosoftEdgeWebView2RuntimeInstallerX64.exe");
    let receipt = target.with_extension("json");
    if let Ok(v) = fs::json(&receipt) {
        if v["source"] == URL
            && v["downloaded_at"]
                .as_f64()
                .is_some_and(|t| now() - t >= 0.0 && now() - t < 30.0 * 86400.0)
            && target
                .metadata()
                .is_ok_and(|m| m.len() > 1024 * 1024 && m.len() <= MAX)
            && fs::hash_path(&target, false).ok().as_deref() == v["sha256"].as_str()
        {
            return Ok(target);
        }
    }
    for p in [&target, &receipt] {
        if let Ok(m) = std::fs::symlink_metadata(p) {
            require(
                !m.file_type().is_symlink(),
                "errors.runtime.dependencyCacheLink",
            )?;
        }
    }
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::custom(|a| {
            if a.previous().len() < 5 && allowed(a.url()) {
                a.follow()
            } else {
                a.stop()
            }
        }))
        .build()
        .map_err(|_| Error::new("errors.runtime.webview2DownloadFailed"))?;
    let mut response = client
        .get(URL)
        .send()
        .map_err(|_| Error::new("errors.runtime.webview2DownloadFromMicrosoftFailed"))?;
    require(
        response.status().is_success() && allowed(response.url()),
        "errors.runtime.unexpectedMicrosoftAddress",
    )?;
    let total = response.content_length().unwrap_or(0);
    require(total <= MAX, "errors.runtime.installerTooLarge")?;
    let name = format!(".webview2-{}", uuid::Uuid::new_v4().simple());
    let mut output = fs::open(&dir, &name, true, true)?;
    let mut count = 0;
    let mut buffer = [0u8; 262144];
    let result = (|| {
        loop {
            let n = response.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            if count == 0 {
                require(
                    buffer[..n].starts_with(b"MZ"),
                    "errors.runtime.invalidInstaller",
                )?;
            }
            count += n as u64;
            require(count <= MAX, "errors.runtime.installerTooLarge")?;
            output.write_all(&buffer[..n])?;
            progress(
                json!({"phase":"runtime_download","downloaded_bytes":count,"total_bytes":total}),
            );
        }
        require(
            count > 1024 * 1024 && (total == 0 || count == total),
            "errors.runtime.runtimeDownloadIncomplete",
        )?;
        output.sync_all()?;
        drop(output);
        dir.rename(&name, &dir, target.file_name().unwrap())?;
        fs::atomic_json(
            &receipt,
            &json!({"source":URL,"sha256":fs::hash_path(&target,false)?,"bytes":count,"downloaded_at":now()}),
        )?;
        Ok(target)
    })();
    let _ = dir.remove_file(name);
    result
}
/// Installs every runtime component the game declares and merges the reports.
pub fn prepare(
    i: &Installation,
    runner: &Runner,
    helper: &Path,
    mut progress: impl FnMut(Value),
) -> Result<Value> {
    let mut report = json!({"runtime_ready":true,"runtime_installed":false});
    for dependency in &i.install.dependencies {
        match dependency {
            Dependency::Webview2 => {
                let part = prepare_webview2(i, runner, helper, &mut progress)?;
                for (key, value) in part.as_object().cloned().unwrap_or_default() {
                    report[key] = value;
                }
            }
        }
    }
    Ok(report)
}
fn prepare_webview2(
    i: &Installation,
    runner: &Runner,
    helper: &Path,
    mut progress: impl FnMut(Value),
) -> Result<Value> {
    processes::idle(i)?;
    let dir = fs::directory(&i.prefix, false)?;
    let _lock = fs::Lock::at(&dir, ".ember-runtime.lock")?;
    processes::idle(i)?;
    let has_sdk = i.game_dir().join("bin/WebView2Loader.dll").is_file();
    let ready = if has_sdk {
        probe(i, runner, helper).is_some()
    } else {
        files(i)
    };
    let mut timed_out = false;
    if !ready {
        let installer = installer(&mut progress)?;
        processes::idle(i)?;
        progress(json!({"phase":"runtime_install"}));
        let mut c = command(runner, &i.prefix, installer);
        c.args(["/silent", "/install"]);
        timed_out = run(&mut c, 180).is_err();
    }
    if !cfg!(windows) {
        for (key, name, kind, value) in [
            (
                r"HKCU\Software\Wine\AppDefaults\msedgewebview2.exe",
                "Version",
                "REG_SZ",
                "win7",
            ),
            (
                r"HKLM\System\CurrentControlSet\Services\edgeupdate",
                "Start",
                "REG_DWORD",
                "3",
            ),
        ] {
            let mut c = command(runner, &i.prefix, "reg");
            c.args(["add", key, "/v", name, "/t", kind, "/d", value, "/f"]);
            require(
                run(&mut c, 30)?.success(),
                "errors.runtime.webview2CompatFailed",
            )?;
        }
    }
    let version = if has_sdk {
        probe(i, runner, helper)
    } else {
        None
    };
    require(
        if has_sdk { version.is_some() } else { files(i) },
        "errors.runtime.webview2StillMissing",
    )?;
    Ok(
        json!({"runtime_ready":true,"runtime_installed":!ready,"runtime_version":version,"installer_timed_out":timed_out}),
    )
}
