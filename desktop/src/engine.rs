//! The engine child process: one JSON object per line over stdio, served by one
//! thread so the UI never blocks. User actions jump ahead of polls and news.

use futures::channel::oneshot;
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::{Arc, Condvar, Mutex},
    time::{Duration, Instant},
};

pub const REQUEST_LIMIT: usize = 16384;
pub const RESPONSE_LIMIT: usize = 1024 * 1024;
const SHUTDOWN_WAIT: Duration = Duration::from_secs(25);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Priority {
    /// Something the user asked for.
    User,
    Poll,
    /// News and images.
    Background,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EngineError {
    /// The process is gone; only a restart helps.
    Dead,
    RequestTooLarge,
    ResponseTooLarge,
    InvalidResponse,
}

impl EngineError {
    pub fn key(self) -> &'static str {
        match self {
            Self::Dead => "errors.engine.unavailable",
            Self::RequestTooLarge => "errors.request.invalid",
            Self::ResponseTooLarge => "errors.engine.responseTooLarge",
            Self::InvalidResponse => "errors.engine.invalidResponse",
        }
    }
}

pub type Reply = Result<Value, EngineError>;

struct Request {
    line: String,
    reply: oneshot::Sender<Reply>,
}

#[derive(Default)]
struct Queue {
    lanes: [VecDeque<Request>; 3],
    closed: bool,
}

type Shared = Arc<(Mutex<Queue>, Condvar)>;

pub struct Engine {
    queue: Shared,
    input: Arc<Mutex<ChildStdin>>,
    child: Child,
}

impl Engine {
    pub fn spawn(executable: &Path, helper: &Path) -> std::io::Result<Self> {
        let mut command = Command::new(executable);
        command
            .arg("--helper")
            .arg(helper)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let mut child = command.spawn()?;
        let input = Arc::new(Mutex::new(child.stdin.take().expect("piped stdin")));
        let output = BufReader::new(child.stdout.take().expect("piped stdout"));
        let queue: Shared = Default::default();
        let (q, i) = (queue.clone(), input.clone());
        std::thread::spawn(move || serve(q, i, output));
        Ok(Self {
            queue,
            input,
            child,
        })
    }

    pub fn request(
        &self,
        priority: Priority,
        action: &str,
        payload: Value,
    ) -> oneshot::Receiver<Reply> {
        let (reply, receiver) = oneshot::channel();
        let line = json!({"action": action, "payload": payload}).to_string();
        if line.len() + 1 > REQUEST_LIMIT {
            let _ = reply.send(Err(EngineError::RequestTooLarge));
            return receiver;
        }
        let (lock, wake) = &*self.queue;
        let mut queue = lock.lock().unwrap();
        if queue.closed {
            let _ = reply.send(Err(EngineError::Dead));
        } else {
            queue.lanes[priority as usize].push_back(Request { line, reply });
            wake.notify_one();
        }
        receiver
    }
}

/// Reads one line, bounded. An oversized line is consumed so the stream stays in step.
fn read_reply(output: &mut impl BufRead) -> Reply {
    let mut line = Vec::new();
    let read = output
        .by_ref()
        .take(RESPONSE_LIMIT as u64 + 2)
        .read_until(b'\n', &mut line)
        .map_err(|_| EngineError::Dead)?;
    if read == 0 {
        return Err(EngineError::Dead);
    }
    if line.last() != Some(&b'\n') {
        if line.len() <= RESPONSE_LIMIT {
            return Err(EngineError::Dead);
        }
        loop {
            line.clear();
            let n = output
                .by_ref()
                .take(65536)
                .read_until(b'\n', &mut line)
                .map_err(|_| EngineError::Dead)?;
            if n == 0 {
                return Err(EngineError::Dead);
            }
            if line.last() == Some(&b'\n') {
                return Err(EngineError::ResponseTooLarge);
            }
        }
    }
    if line.len() > RESPONSE_LIMIT + 1 {
        return Err(EngineError::ResponseTooLarge);
    }
    serde_json::from_slice(&line).map_err(|_| EngineError::InvalidResponse)
}

fn serve(queue: Shared, input: Arc<Mutex<ChildStdin>>, mut output: BufReader<ChildStdout>) {
    let (lock, wake) = &*queue;
    loop {
        let request = {
            let mut q = lock.lock().unwrap();
            loop {
                if q.closed {
                    return;
                }
                if let Some(r) = q.lanes.iter_mut().find_map(VecDeque::pop_front) {
                    break r;
                }
                q = wake.wait(q).unwrap();
            }
        };
        let sent = {
            let mut input = input.lock().unwrap();
            writeln!(input, "{}", request.line).and_then(|()| input.flush())
        };
        let reply = match sent {
            Ok(()) => read_reply(&mut output),
            Err(_) => Err(EngineError::Dead),
        };
        let dead = reply == Err(EngineError::Dead);
        let _ = request.reply.send(reply);
        if dead {
            let mut q = lock.lock().unwrap();
            q.closed = true;
            for request in q.lanes.iter_mut().flat_map(|l| l.drain(..)) {
                let _ = request.reply.send(Err(EngineError::Dead));
            }
            return;
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        {
            let (lock, wake) = &*self.queue;
            let mut q = lock.lock().unwrap();
            q.closed = true;
            q.lanes.iter_mut().for_each(VecDeque::clear);
            wake.notify_all();
        }
        if let Ok(mut input) = self.input.lock() {
            let _ = writeln!(input, "{}", json!({"action": "shutdown"}));
            let _ = input.flush();
        }
        // The engine may finish a bounded session-token rotation before exiting.
        let deadline = Instant::now() + SHUTDOWN_WAIT;
        while Instant::now() < deadline {
            if self.child.try_wait().ok().flatten().is_some() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Where the engine and its Windows helper live.
///
/// Installed layouts, first match wins: next to the executable (portable and
/// Windows), `<bin>/../lib/ember-launcher/` (.deb as /usr/lib/ember-launcher,
/// and AppImage) and `<bin>/../Resources/` (macOS bundle).
#[cfg_attr(debug_assertions, allow(dead_code))]
pub fn locate(
    executable_dir: &Path,
    windows: bool,
    exists: impl Fn(&Path) -> bool,
) -> (PathBuf, PathBuf) {
    let name = if windows {
        "stove-engine.exe"
    } else {
        "stove-engine"
    };
    let roots = [
        executable_dir.to_path_buf(),
        executable_dir.join("../lib/ember-launcher"),
        executable_dir.join("../Resources"),
    ];
    let pick = |relative: &Path| {
        roots
            .iter()
            .map(|r| r.join(relative))
            .find(|p| exists(p))
            .unwrap_or_else(|| executable_dir.join(relative))
    };
    (
        pick(&Path::new("engine").join(name)),
        pick(Path::new("native/pipe-bridge.exe")),
    )
}

/// Debug builds run the engine from the repository, or `EMBER_DEV_ENGINE`.
#[cfg(debug_assertions)]
pub fn discover() -> (PathBuf, PathBuf) {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let name = if cfg!(windows) {
        "stove-engine.exe"
    } else {
        "stove-engine"
    };
    let engine = std::env::var_os("EMBER_DEV_ENGINE")
        .map(PathBuf::from)
        .unwrap_or_else(|| repo.join("src-tauri/engine").join(name));
    (engine, repo.join("engine/native/pipe-bridge.exe"))
}

#[cfg(not(debug_assertions))]
pub fn discover() -> (PathBuf, PathBuf) {
    let dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_default();
    locate(&dir, cfg!(windows), Path::is_file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn responses_are_capped_and_the_stream_recovers() {
        let mut data = vec![b'a'; RESPONSE_LIMIT + 10];
        data.extend_from_slice(b"\n{\"ok\":true}\nnot json\n");
        let mut reader = BufReader::new(Cursor::new(data));
        assert_eq!(read_reply(&mut reader), Err(EngineError::ResponseTooLarge));
        assert_eq!(read_reply(&mut reader), Ok(json!({"ok": true})));
        assert_eq!(read_reply(&mut reader), Err(EngineError::InvalidResponse));
        assert_eq!(read_reply(&mut reader), Err(EngineError::Dead));
    }

    #[test]
    fn adjacent_files_win_over_the_installed_resources() {
        let dir = Path::new("/usr/bin");
        let (engine, helper) = locate(dir, false, |p| p.starts_with("/usr/bin/../lib"));
        assert_eq!(
            engine,
            Path::new("/usr/bin/../lib/ember-launcher/engine/stove-engine")
        );
        assert!(helper.ends_with("ember-launcher/native/pipe-bridge.exe"));
        let (engine, _) = locate(Path::new("/opt/x"), false, |_| true);
        assert_eq!(engine, Path::new("/opt/x/engine/stove-engine"));
        let (engine, _) = locate(Path::new("/opt/x"), true, |_| false);
        assert_eq!(engine, Path::new("/opt/x/engine/stove-engine.exe"));
    }
}
