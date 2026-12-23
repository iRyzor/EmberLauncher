//! One running app. A second start hands its request over a loopback socket
//! protected by a token only this user can read, then exits.

use crate::model::catalog;
use futures::channel::mpsc;
use std::{
    fs::{self, File, OpenOptions},
    hash::{BuildHasher, Hasher},
    io::{self, BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

/// What a start asks for: focus, optionally playing a game.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Request {
    pub play: Option<String>,
}

pub enum Instance {
    /// Keep the guard alive for as long as the app runs.
    Primary(Guard, mpsc::UnboundedReceiver<Request>),
    /// Another instance took the request.
    Forwarded,
}

pub struct Guard {
    _lock: File,
    /// Set once the window is gone: requests are no longer acknowledged.
    pub closing: Arc<AtomicBool>,
}

/// Only catalog games can be asked for.
pub fn parse_line(line: &str) -> Option<Request> {
    let line = line.trim_end();
    if line == "focus" {
        return Some(Request::default());
    }
    let id = line.strip_prefix("play ")?;
    catalog::get(id).filter(|g| g.installable)?;
    Some(Request {
        play: Some(id.into()),
    })
}

fn directory() -> PathBuf {
    if let Some(dir) = std::env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(dir).join("ember-launcher");
    }
    if cfg!(windows)
        && let Some(dir) = std::env::var_os("LOCALAPPDATA")
    {
        return PathBuf::from(dir).join("ember-launcher");
    }
    let user = std::env::var("USER").unwrap_or_default();
    std::env::temp_dir().join(format!("ember-launcher-{user}"))
}

fn private_dir(path: &Path) -> io::Result<()> {
    fs::create_dir_all(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Unpredictable enough for a local secret: the hasher keys come from the OS.
fn token() -> String {
    (0..2)
        .map(|_| {
            let value = std::collections::hash_map::RandomState::new()
                .build_hasher()
                .finish();
            format!("{value:016x}")
        })
        .collect()
}

pub fn acquire(request: &Request) -> io::Result<Instance> {
    acquire_in(&directory(), request)
}

fn acquire_in(dir: &Path, request: &Request) -> io::Result<Instance> {
    private_dir(dir)?;
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join("lock"))?;
    let info = dir.join("port");
    // A running instance acknowledges; one that is closing is waited for.
    let deadline = Instant::now() + Duration::from_secs(30);
    while lock.try_lock().is_err() {
        if send(&info, request).is_ok() {
            return Ok(Instance::Forwarded);
        }
        if Instant::now() > deadline {
            return Err(io::ErrorKind::TimedOut.into());
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let secret = token();
    let mut options = OpenOptions::new();
    options.create(true).truncate(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    write!(
        options.open(&info)?,
        "{}\n{secret}\n",
        listener.local_addr()?.port()
    )?;
    let (sender, receiver) = mpsc::unbounded();
    let closing = Arc::new(AtomicBool::new(false));
    let closed = closing.clone();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            if let Some(request) = receive(&stream, &secret) {
                if closed.load(Ordering::SeqCst) {
                    continue;
                }
                if sender.unbounded_send(request).is_err() {
                    break;
                }
                let _ = stream.write_all(b"ok\n");
            }
        }
    });
    Ok(Instance::Primary(
        Guard {
            _lock: lock,
            closing,
        },
        receiver,
    ))
}

fn receive(stream: &TcpStream, secret: &str) -> Option<Request> {
    stream.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
    let mut reader = BufReader::new(stream.take(256));
    let (mut given, mut line) = (String::new(), String::new());
    reader.read_line(&mut given).ok()?;
    reader.read_line(&mut line).ok()?;
    (given.trim_end() == secret)
        .then(|| parse_line(&line))
        .flatten()
}

fn send(info: &Path, request: &Request) -> io::Result<()> {
    let text = fs::read_to_string(info)?;
    let mut lines = text.lines();
    let port: u16 = lines
        .next()
        .and_then(|p| p.parse().ok())
        .ok_or(io::ErrorKind::InvalidData)?;
    let secret = lines.next().ok_or(io::ErrorKind::InvalidData)?;
    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port))?;
    let line = match &request.play {
        Some(id) => format!("play {id}"),
        None => "focus".into(),
    };
    write!(stream, "{secret}\n{line}\n")?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut answer = String::new();
    BufReader::new(stream.take(8)).read_line(&mut answer)?;
    (answer == "ok\n")
        .then_some(())
        .ok_or_else(|| io::ErrorKind::NotConnected.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::{StreamExt, executor::block_on};

    #[test]
    fn requests_are_validated_against_the_catalog() {
        assert_eq!(parse_line("focus\n"), Some(Request::default()));
        assert_eq!(
            parse_line("play epic-seven\n").unwrap().play.as_deref(),
            Some("epic-seven")
        );
        for bad in ["play nope", "play ../x", "play", "quit", ""] {
            assert_eq!(parse_line(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_second_start_reaches_the_first() {
        let dir = std::env::temp_dir().join(format!("ember-instance-{}", token()));
        let request = Request {
            play: Some("epic-seven".into()),
        };
        let Instance::Primary(_guard, mut receiver) =
            acquire_in(&dir, &Request::default()).unwrap()
        else {
            panic!("first start must be primary");
        };
        assert!(matches!(
            acquire_in(&dir, &request).unwrap(),
            Instance::Forwarded
        ));
        assert_eq!(block_on(receiver.next()), Some(request));
        let _ = fs::remove_dir_all(dir);
    }
}
