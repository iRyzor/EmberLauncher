//! Developer subcommand for researching a new game: asks STOVE which version of a game is
//! live. It signs in with a throwaway QR session that is never saved and never printed.
use crate::{
    auth::{wipe, Client},
    engine::Engine,
    games::Game,
    require, Error, Result,
};
use base64::Engine as _;
use serde_json::{json, Value};
use std::{
    ffi::OsString,
    path::PathBuf,
    time::{Duration, Instant},
};

const POLL: Duration = Duration::from_secs(3);
const PATIENCE: Duration = Duration::from_secs(300);

/// The STOVE service code of a game, as used in request paths.
pub fn valid_stove_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
}

/// `<STOVE_ID> [--qr <png path>]` (the arguments after `--live-version`).
pub fn parse_arguments(args: &[OsString]) -> Result<(String, Option<PathBuf>)> {
    let invalid = || Error::new("errors.request.invalidArguments");
    let id = args.first().ok_or_else(invalid)?.to_string_lossy();
    require(valid_stove_id(&id), "errors.request.invalidArguments")?;
    let qr = match &args[1..] {
        [] => None,
        [flag, path] if flag == "--qr" && !path.is_empty() => Some(PathBuf::from(path)),
        _ => return Err(invalid()),
    };
    Ok((id.into_owned(), qr))
}

fn qr_path(chosen: Option<PathBuf>) -> PathBuf {
    chosen.unwrap_or_else(|| {
        std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .filter(|p| p.is_dir())
            .unwrap_or_else(std::env::temp_dir)
            .join("ember-qr.png")
    })
}

/// A minimal catalog-shaped game that only carries the STOVE id.
fn synthetic(stove_id: &str) -> Result<Game> {
    let game = json!({"id":"dev","stove_id":stove_id,"title":"dev","brand":{"publisher":"dev","hero":["dev"]}});
    Ok(serde_json::from_value(game)?)
}

fn sign_in(client: &mut Client, qr: PathBuf) -> Result<crate::auth::Session> {
    let image = client.begin()?;
    let png = base64::engine::general_purpose::STANDARD
        .decode(image.as_bytes())
        .map_err(|_| Error::new("errors.auth.invalidQr"))?;
    std::fs::write(&qr, png)?;
    eprintln!("Scan the QR code in {} with the STOVE app.", qr.display());
    let deadline = Instant::now() + PATIENCE;
    let session = loop {
        let (status, session) = client.poll()?;
        match (status, session) {
            (2, Some(session)) => break session,
            (3 | 4, _) => return Err(Error::new("errors.auth.generateNewQr")),
            _ if Instant::now() >= deadline => return Err(Error::new("errors.auth.generateNewQr")),
            _ => std::thread::sleep(POLL),
        }
    };
    let _ = std::fs::remove_file(&qr);
    Ok(session)
}

/// Prints one JSON line with the live version and manifest URL of `stove_id`.
pub fn live_version(args: &[OsString]) -> Result<()> {
    let (stove_id, qr) = parse_arguments(args)?;
    let game = synthetic(&stove_id)?;
    let helper = std::env::current_exe()
        .unwrap_or_default()
        .parent()
        .unwrap_or(std::path::Path::new("."))
        .join("../native/pipe-bridge.exe");
    let mut client = Engine::new(None, helper).protocol_client()?;
    let session = sign_in(&mut client, qr_path(qr))?;
    let mut raw = client.published(&session, &game, 0)?;
    let line = summary(&stove_id, &raw);
    wipe(&mut raw);
    println!("{}", line?);
    Ok(())
}

fn summary(stove_id: &str, raw: &Value) -> Result<Value> {
    let version = raw["live_version"]
        .as_u64()
        .ok_or_else(|| Error::new("errors.stove.invalidPublishedVersion"))?;
    let url = raw["live_project_file_url"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or(raw["live_project_url"].as_str())
        .ok_or_else(|| Error::new("errors.stove.invalidManifest"))?;
    let url = match url.strip_prefix("http://") {
        Some(rest) => format!("https://{rest}"),
        None => url.to_owned(),
    };
    Ok(json!({"game_id":stove_id,"live_version":version,"manifest_url":url}))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn args(values: &[&str]) -> Vec<OsString> {
        values.iter().map(OsString::from).collect()
    }
    #[test]
    fn arguments_are_validated() {
        let (id, qr) = parse_arguments(&args(&["STOVE_EPIC7"])).unwrap();
        assert_eq!((id.as_str(), qr), ("STOVE_EPIC7", None));
        let (_, qr) = parse_arguments(&args(&["A1", "--qr", "/tmp/x.png"])).unwrap();
        assert_eq!(qr, Some(PathBuf::from("/tmp/x.png")));
        assert!(valid_stove_id(&"A".repeat(64)));
        for bad in [
            args(&[]),
            args(&[""]),
            args(&["stove_epic7"]),
            args(&["STOVE-EPIC7"]),
            args(&["STOVE/../X"]),
            args(&["A?x=1"]),
            args(&[&"A".repeat(65)]),
            args(&["A", "--qr"]),
            args(&["A", "--out", "x"]),
            args(&["A", "--qr", "x", "y"]),
        ] {
            assert_eq!(
                parse_arguments(&bad).unwrap_err().key,
                "errors.request.invalidArguments"
            );
        }
    }
    #[test]
    fn summary_upgrades_to_https_and_carries_no_tokens() {
        let raw = json!({"live_version":54,"live_project_file_url":"http://cdn.example.com/m.json","access_token":"secret"});
        let line = summary("STOVE_X", &raw).unwrap();
        assert_eq!(line["manifest_url"], "https://cdn.example.com/m.json");
        assert_eq!(line["live_version"], 54);
        assert!(!line.to_string().contains("secret"));
        assert!(synthetic("STOVE_X").is_ok());
    }
}
