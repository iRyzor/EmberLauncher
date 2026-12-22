use crate::{
    fs,
    games::{Game, ManifestFormat},
    require, Error, Result,
};
use cap_fs_ext::DirExt;
use serde_json::{json, Value};
use std::{collections::HashSet, io::Read};
use unicode_casefold::UnicodeCaseFold;
pub const LIMIT: usize = 8 * 1024 * 1024;
/// Path of the version manifest on the CDN; the layout belongs to the manifest format.
fn manifest_path(game: &Game, version: u64) -> Result<String> {
    Ok(match game.install()?.manifest_format {
        ManifestFormat::DpmsV1 => {
            format!("/game/dpms_{id}/{id}_{version}.json", id = game.stove_id)
        }
    })
}
/// Directory holding packages for the game on the CDN.
pub fn package_root(game: &Game) -> Result<String> {
    Ok(match game.install()?.manifest_format {
        ManifestFormat::DpmsV1 => format!(
            "https://{}/game/dpms_{}",
            game.install()?.cdn,
            game.stove_id
        ),
    })
}
pub fn url(game: &Game, raw: &str, version: u64) -> Result<String> {
    let cdn = game.install()?.cdn.as_str();
    let path = manifest_path(game, version)?;
    require(
        raw.len() <= 8192 && !raw.contains('\\') && !raw.chars().any(|c| c <= ' ' || c == '\x7f'),
        "errors.stove.invalidVersionManifest",
    )?;
    let mut u = reqwest::Url::parse(raw)
        .map_err(|_| Error::new("errors.stove.unexpectedManifestAddress"))?;
    require(
        matches!(u.scheme(), "http" | "https")
            && u.host_str() == Some(cdn)
            && u.username().is_empty()
            && u.password().is_none()
            && u.fragment().is_none()
            && u.port_or_known_default() == Some(if u.scheme() == "https" { 443 } else { 80 })
            && u.path() == path,
        "errors.stove.unexpectedManifestAddress",
    )?;
    u.set_scheme("https")
        .map_err(|_| Error::new("errors.manifest.invalid"))?;
    Ok(u.to_string())
}
pub fn default_url(game: &Game, version: u64) -> Result<String> {
    Ok(format!(
        "https://{}{}",
        game.install()?.cdn,
        manifest_path(game, version)?
    ))
}
pub fn fetch(game: &Game, version: u64, location: Option<&str>) -> Result<Vec<u8>> {
    let default = default_url(game, version)?;
    let url = url(game, location.unwrap_or(&default), version)?;
    let client = reqwest::blocking::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .map_err(|_| Error::new("errors.manifest.downloadFailed"))?;
    let response = client
        .get(crate::outbound(url))
        .send()
        .map_err(|_| Error::new("errors.manifest.downloadFailed"))?;
    require(
        response.status().as_u16() == 200,
        "errors.manifest.downloadFailed",
    )?;
    let mut raw = Vec::new();
    response.take(LIMIT as u64 + 1).read_to_end(&mut raw)?;
    require(raw.len() <= LIMIT, "errors.manifest.tooLarge")?;
    Ok(raw)
}
pub fn folded(s: &str) -> String {
    s.case_fold().collect()
}
pub fn safe_relative(path: &str, reserved: bool) -> Result<()> {
    let parts: Vec<_> = path.split('/').collect();
    require(
        !path.is_empty()
            && !parts.iter().any(|p| {
                p.is_empty()
                    || matches!(*p, "." | "..")
                    || p.ends_with([' ', '.'])
                    || p.chars()
                        .any(|c| c <= '\x1f' || c == '\x7f' || "\\:<>\"?*".contains(c))
            }),
        "errors.manifest.unsafePath",
    )?;
    for p in &parts {
        let stem = p.split('.').next().unwrap_or("").to_uppercase();
        require(
            !matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
                && !(stem.len() == 4
                    && (stem.starts_with("COM") || stem.starts_with("LPT"))
                    && matches!(stem.as_bytes()[3], b'1'..=b'9')),
            "errors.manifest.reservedPath",
        )?;
    }
    if reserved {
        require(
            folded(parts[0]) != "combinedata_manifest"
                && !parts.iter().any(|p| folded(p).starts_with(".stove-")),
            "errors.manifest.reservedLauncherPath",
        )?;
    }
    Ok(())
}
fn integer(v: &Value) -> Result<u64> {
    v.as_u64()
        .or_else(|| {
            v.as_str()
                .filter(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit()))
                .and_then(|s| s.parse().ok())
        })
        .ok_or_else(|| Error::new("errors.manifest.invalidMetadata"))
}
pub fn parse(game: &Game, raw: &[u8], version: u64) -> Result<Vec<Value>> {
    match game.install()?.manifest_format {
        ManifestFormat::DpmsV1 => parse_dpms_v1(game, raw, version),
    }
}
fn parse_dpms_v1(game: &Game, raw: &[u8], version: u64) -> Result<Vec<Value>> {
    require(raw.len() <= LIMIT, "errors.manifest.tooLarge")?;
    let value: Value = serde_json::from_slice(raw)?;
    require(
        value["service_code"] == game.stove_id.as_str()
            && value["version_no"].as_u64() == Some(version),
        "errors.manifest.unexpectedIdentity",
    )?;
    let files = value["files"]
        .as_array()
        .ok_or_else(|| Error::new("errors.manifest.noFiles"))?;
    require(files.len() <= 100000, "errors.manifest.tooManyFiles")?;
    let mut ids = HashSet::new();
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    let mut size = 0u64;
    let mut packed = 0u64;
    for record in files {
        let record = record
            .as_str()
            .ok_or_else(|| Error::new("errors.manifest.invalidRecord"))?;
        require(record.chars().count() <= 8192, "errors.manifest.logTooLong")?;
        let f: Vec<_> = record.split('|').map(str::trim).collect();
        require(
            f.len() >= 3
                && !f[0].is_empty()
                && f[0].bytes().all(|c| c.is_ascii_digit())
                && ids.insert(f[0]),
            "errors.manifest.duplicateOrInvalidId",
        )?;
        let kind = f[1];
        let path = f[2].strip_prefix('/').unwrap_or(f[2]);
        safe_relative(path, true)?;
        require(seen.insert(folded(path)), "errors.manifest.duplicatePath")?;
        let mut item = json!({"kind":kind,"path":path});
        match kind {
            "F" => {
                require(
                    matches!(f.len(), 12 | 13 | 16) && f[5] == "gz",
                    "errors.manifest.unsupportedEncoding",
                )?;
                require(
                    match f.len() {
                        12 => f[10..] == ["a", ""],
                        13 => f[10..] == ["a", "", ""],
                        16 => f[10..] == ["a", "", "", "", "0", ""],
                        _ => false,
                    },
                    "errors.manifest.unsupportedHashProfile",
                )?;
                for i in [3, 4, 6, 7] {
                    require(
                        !f[i].is_empty() && f[i].bytes().all(|c| c.is_ascii_digit()),
                        "errors.manifest.invalidPackageCoordinate",
                    )?;
                }
                for i in [8, 9] {
                    require(
                        f[i].len() == 32 && f[i].bytes().all(|c| c.is_ascii_hexdigit()),
                        "errors.manifest.invalidPackageHash",
                    )?;
                }
                for (name, index) in [("build", 3), ("chunk", 4), ("size", 6), ("packed_size", 7)] {
                    item[name] = json!(f[index]
                        .parse::<u64>()
                        .map_err(|_| Error::new("errors.manifest.coordinateOutOfRange"))?);
                }
                item["md5"] = json!(f[8].to_lowercase());
                item["packed_md5"] = json!(f[9].to_lowercase());
                item["startpos"] = json!(integer(value.get("startpos").unwrap_or(&json!(0)))?);
                size = size
                    .checked_add(item["size"].as_u64().unwrap())
                    .ok_or_else(|| Error::new("errors.manifest.sizeOutOfRange"))?;
                packed = packed
                    .checked_add(item["packed_size"].as_u64().unwrap())
                    .ok_or_else(|| Error::new("errors.manifest.sizeOutOfRange"))?;
            }
            "D" => require(f.len() == 3, "errors.manifest.invalidDirectory")?,
            "G" => require(
                f.len() == 3
                    || (f.len() == 16
                        && f[3..14].iter().all(|s| s.is_empty())
                        && f[14..] == ["0", ""]),
                "errors.manifest.invalidGenerated",
            )?,
            "R" => require(
                f.len() == 3 || (f.len() == 4 && f[3].is_empty()),
                "errors.manifest.invalidDeletion",
            )?,
            _ => return Err(Error::new("errors.manifest.unsupportedInstruction")),
        }
        result.push(item);
    }
    require(
        integer(&value["extract_size"])? == size && integer(&value["packed_size"])? == packed,
        "errors.manifest.inconsistentSize",
    )?;
    Ok(result)
}
fn inspect(root: &cap_std::fs::Dir, item: &Value) -> Result<&'static str> {
    let kind = item["kind"].as_str().unwrap_or("");
    let absent = if kind == "R" { "absent" } else { "missing" };
    let parts: Vec<_> = item["path"].as_str().unwrap_or("").split('/').collect();
    let mut dir = root.try_clone()?;
    for p in &parts[..parts.len() - 1] {
        dir = match dir.open_dir_nofollow(p) {
            Ok(d) => d,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(absent),
            Err(_) => return Ok("blocked"),
        };
    }
    let name = parts.last().unwrap();
    let info = match dir.symlink_metadata(name) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(absent),
        Err(_) => return Ok("blocked"),
    };
    if info.file_type().is_symlink() {
        return Ok("blocked");
    }
    if kind == "D" {
        return Ok(if info.is_dir() { "matching" } else { "blocked" });
    }
    if !info.is_file() {
        return Ok("blocked");
    }
    if kind == "R" {
        return Ok("remove");
    }
    if kind == "G" {
        return Ok("generated_present");
    }
    let mut file = match fs::open(&dir, name, false, false) {
        Ok(f) => f,
        Err(_) => return Ok("blocked"),
    };
    if info.len() != item["size"].as_u64().unwrap_or(u64::MAX) {
        return Ok("modified");
    }
    match fs::hash(&mut file, true) {
        Ok(hash) => Ok(if Some(hash.as_str()) == item["md5"].as_str() {
            "matching"
        } else {
            "modified"
        }),
        Err(_) => Ok("changed_during_check"),
    }
}
pub fn plan(game: &Game, directory: &std::path::Path, raw: &[u8], version: u64) -> Result<Value> {
    let mut entries = parse(game, raw, version)?;
    let dir = fs::directory(directory, false)?;
    let mut download = 0u64;
    let mut staging = 0u64;
    let mut blocked = false;
    for item in &mut entries {
        let status = inspect(&dir, item)?;
        item["status"] = json!(status);
        if matches!(status, "blocked" | "changed_during_check") {
            blocked = true;
        }
        if item["kind"] == "F" && matches!(status, "missing" | "modified") {
            download = download
                .checked_add(item["packed_size"].as_u64().unwrap())
                .ok_or_else(|| Error::new("errors.manifest.sizeOutOfRange"))?;
            staging = staging
                .checked_add(item["size"].as_u64().unwrap())
                .and_then(|v| v.checked_add(item["packed_size"].as_u64().unwrap()))
                .ok_or_else(|| Error::new("errors.manifest.sizeOutOfRange"))?;
        }
    }
    Ok(
        json!({"game_id":game.stove_id,"reference_version":version,"remote_latest_checked":false,"read_only":true,"coverage":"DPMS distribution files only","manifest_sha256":fs::sha(raw),"download_bytes":download,"staging_bytes":staging,"blocked":blocked,"entries":entries}),
    )
}
pub fn verified(path: &std::path::Path, size: u64, hash: &str) -> Result<bool> {
    let dir = fs::directory(
        path.parent()
            .ok_or_else(|| Error::new("errors.fs.invalidPath"))?,
        false,
    )?;
    let name = path
        .file_name()
        .unwrap()
        .to_str()
        .ok_or_else(|| Error::new("errors.fs.invalidPath"))?;
    match dir.symlink_metadata(name) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.into()),
        Ok(m) => {
            require(
                m.is_file() && !m.file_type().is_symlink(),
                "errors.fs.unsafeCacheFile",
            )?;
            if m.len() != size {
                return Ok(false);
            }
        }
    }
    Ok(fs::hash(&mut fs::open(&dir, name, false, false)?, true)? == hash)
}
