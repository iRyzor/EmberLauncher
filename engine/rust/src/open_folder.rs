//! Shows the installed game directory in the system file manager.
use crate::{fs, install::Installation, require, Error, Result};
use std::process::{Command, Stdio};
/// The command for the validated directory of an installed game.
fn command(installation: Option<&Installation>) -> Result<Command> {
    let i = installation.ok_or_else(|| Error::new("errors.install.select"))?;
    let folder = fs::physical(&i.game_dir())?;
    require(
        folder.is_dir() && i.executable().is_ok_and(|p| p.is_file()),
        "errors.install.selectedVerifyFailed",
    )?;
    let mut command = Command::new(if cfg!(windows) {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    });
    command
        .arg(folder)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    Ok(command)
}
pub(super) fn open(installation: Option<&Installation>) -> Result<()> {
    let mut command = command(installation)?;
    // Tests never open a window on the machine running them.
    if cfg!(test) {
        return Ok(());
    }
    let mut child = command
        .spawn()
        .map_err(|_| Error::new("errors.install.openFolderFailed"))?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}
