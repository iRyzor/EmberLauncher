//! A desktop shortcut that runs `ember-launcher --play <id>`.

use crate::model::catalog::Game;
use std::{io, path::PathBuf};

/// macOS has no comparable shortcut.
pub fn supported() -> bool {
    !cfg!(target_os = "macos")
}

#[cfg(any(not(windows), test))]
/// An `Exec` argument quoted as the Desktop Entry specification requires: the
/// quoting rule escapes first, then the string-value rule doubles backslashes.
pub fn exec_argument(value: &str) -> String {
    let mut quoted = String::from("\"");
    for c in value.chars() {
        match c {
            '"' | '`' | '$' | '\\' => {
                quoted.push('\\');
                quoted.push(c);
            }
            '%' => quoted.push_str("%%"),
            _ => quoted.push(c),
        }
    }
    quoted.push('"');
    value_escape(&quoted)
}

#[cfg(any(not(windows), test))]
fn value_escape(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('\n', "\\n")
        .replace('\t', "\\t")
        .replace('\r', "\\r")
}

#[cfg(any(not(windows), test))]
pub fn desktop_entry(executable: &str, game: &Game) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nVersion=1.0\nName={}\nExec={} --play {}\nIcon=ember-launcher\nTerminal=false\nCategories=Game;\n",
        value_escape(&game.title),
        exec_argument(executable),
        game.id
    )
}

/// The AppImage itself, not the temporary mount it runs from.
fn launcher_path() -> io::Result<PathBuf> {
    match std::env::var_os("APPIMAGE").filter(|v| !v.is_empty()) {
        Some(path) => Ok(path.into()),
        None => std::env::current_exe(),
    }
}

#[cfg(not(windows))]
fn desktop_dir() -> io::Result<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME").ok_or(io::ErrorKind::NotFound)?);
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".config"));
    let configured = std::fs::read_to_string(config.join("user-dirs.dirs"))
        .unwrap_or_default()
        .lines()
        .find_map(|l| l.trim().strip_prefix("XDG_DESKTOP_DIR="))
        .map(|v| v.trim_matches('"').to_string());
    Ok(match configured {
        Some(v) => match v.strip_prefix("$HOME/") {
            Some(rest) => home.join(rest),
            None => PathBuf::from(v),
        },
        None => home.join("Desktop"),
    })
}

#[cfg(not(windows))]
pub fn create(game: &Game) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let dir = desktop_dir()?;
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(format!("ember-{}.desktop", game.id));
    let executable = launcher_path()?;
    let executable = executable.to_str().ok_or(io::ErrorKind::InvalidData)?;
    std::fs::write(&path, desktop_entry(executable, game))?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))?;
    // GNOME only runs desktop files marked as trusted; others ignore this.
    if let Ok(mut child) = std::process::Command::new("gio")
        .args(["set"])
        .arg(&path)
        .args(["metadata::trusted", "true"])
        .stderr(std::process::Stdio::null())
        .spawn()
    {
        let _ = child.wait();
    }
    Ok(())
}

#[cfg(windows)]
pub fn create(game: &Game) -> io::Result<()> {
    use std::os::windows::process::CommandExt;
    // Values travel in the environment, never inside the script text.
    const SCRIPT: &str = "$d=[Environment]::GetFolderPath('Desktop');\
        $s=(New-Object -ComObject WScript.Shell).CreateShortcut((Join-Path $d $env:EMBER_LNK));\
        $s.TargetPath=$env:EMBER_TARGET;$s.Arguments=$env:EMBER_ARGS;$s.Save()";
    let name: String = game
        .title
        .chars()
        .filter(|c| !"\\/:*?\"<>|".contains(*c))
        .collect();
    let status = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT])
        .env("EMBER_LNK", format!("{name}.lnk"))
        .env("EMBER_TARGET", launcher_path()?)
        .env("EMBER_ARGS", format!("--play {}", game.id))
        .creation_flags(0x0800_0000)
        .status()?;
    status
        .success()
        .then_some(())
        .ok_or_else(|| io::ErrorKind::Other.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exec_paths_are_escaped() {
        assert_eq!(exec_argument("/opt/a b/ember"), "\"/opt/a b/ember\"");
        assert_eq!(exec_argument("/a\"b"), "\"/a\\\\\"b\"");
        assert_eq!(exec_argument("/$HOME`x`"), "\"/\\\\$HOME\\\\`x\\\\`\"");
        assert_eq!(exec_argument("/a\\b"), "\"/a\\\\\\\\b\"");
        assert_eq!(exec_argument("/100%/e"), "\"/100%%/e\"");
    }

    #[test]
    fn entry_names_the_game_and_plays_it() {
        let game = Game {
            id: "g".into(),
            title: "A\nExec=evil".into(),
            ..Game::default()
        };
        let entry = desktop_entry("/usr/bin/ember-launcher", &game);
        assert!(entry.contains("Name=A\\nExec=evil\n"));
        assert!(entry.contains("Exec=\"/usr/bin/ember-launcher\" --play g\n"));
        assert_eq!(entry.lines().filter(|l| l.starts_with("Exec=")).count(), 1);
    }
}
