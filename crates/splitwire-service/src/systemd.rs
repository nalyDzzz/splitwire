//! Turning the systemd unit on and off. The package installs the unit file;
//! these commands need root, which the app gets with a polkit prompt.

use std::fs::{self, DirBuilder};
use std::os::unix::fs::DirBuilderExt;
use std::path::Path;
use std::process::Command;

use anyhow::{bail, Context};
use sha2::{Digest, Sha256};
use splitwire_core::consts::SYSTEMD_UNIT;

const UNIT_DIRS: [&str; 3] = ["/etc/systemd/system", "/usr/local/lib/systemd/system", "/usr/lib/systemd/system"];

/// Starts the service now and at every boot.
pub fn install() -> anyhow::Result<()> {
    if !UNIT_DIRS.iter().any(|dir| Path::new(dir).join(SYSTEMD_UNIT).exists()) {
        bail!("{SYSTEMD_UNIT} isn't on this system. Install the Splitwire package, or use `splitwire-service run`.");
    }
    systemctl(&["daemon-reload"])?;
    systemctl(&["enable", "--now", SYSTEMD_UNIT])
}

pub fn uninstall() -> anyhow::Result<()> {
    systemctl(&["disable", "--now", SYSTEMD_UNIT])
}

pub fn start() -> anyhow::Result<()> {
    systemctl(&["start", SYSTEMD_UNIT])
}

pub fn stop() -> anyhow::Result<()> {
    systemctl(&["stop", SYSTEMD_UNIT])
}

/// Installs a Splitwire package the app downloaded and verified, then
/// restarts the service on it. One command, so one password prompt.
///
/// `sha256` is what the app verified. Other programs of the same user could
/// swap the file while the password prompt is open, so it's checked again, on
/// a copy only root can change.
pub fn update(package: &Path, sha256: &str) -> anyhow::Result<()> {
    let dir = Path::new("/run/splitwire-update");
    let _ = fs::remove_dir_all(dir);
    DirBuilder::new().mode(0o700).create(dir).context("couldn't make room for the package")?;
    let copy = dir.join("splitwire.pkg.tar.zst");
    let result = fs::copy(package, &copy)
        .with_context(|| format!("couldn't read {}", package.display()))
        .and_then(|_| check_sha256(&copy, sha256))
        .and_then(|()| install_package(&copy));
    let _ = fs::remove_dir_all(dir);
    result
}

fn check_sha256(file: &Path, expected: &str) -> anyhow::Result<()> {
    let actual: String = Sha256::digest(fs::read(file)?).iter().map(|byte| format!("{byte:02x}")).collect();
    if !actual.eq_ignore_ascii_case(expected) {
        bail!("the package isn't the one that was verified (its SHA-256 is {actual})");
    }
    Ok(())
}

fn install_package(package: &Path) -> anyhow::Result<()> {
    let query = Command::new("pacman").arg("-Qp").arg("--").arg(package).output().context("couldn't run pacman")?;
    let name = String::from_utf8_lossy(&query.stdout);
    if !query.status.success() || name.split_whitespace().next() != Some("splitwire") {
        bail!("the file isn't a Splitwire package");
    }
    let install = Command::new("pacman").args(["-U", "--noconfirm", "--"]).arg(package).status()?;
    if !install.success() {
        bail!("pacman couldn't install the package");
    }
    systemctl(&["try-restart", SYSTEMD_UNIT])
}

fn systemctl(args: &[&str]) -> anyhow::Result<()> {
    let status = Command::new("systemctl").args(args).status().context("couldn't run systemctl")?;
    if !status.success() {
        bail!("`systemctl {}` failed. See `journalctl -u {SYSTEMD_UNIT}`.", args.join(" "));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_a_package_that_changed() {
        let file = std::env::temp_dir().join(format!("splitwire-sha-{}", std::process::id()));
        fs::write(&file, "abc").unwrap();
        let abc = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert!(check_sha256(&file, abc).is_ok());
        assert!(check_sha256(&file, &abc.to_uppercase()).is_ok());
        assert!(check_sha256(&file, "").is_err());
        fs::write(&file, "abd").unwrap();
        assert!(check_sha256(&file, abc).is_err());
        fs::remove_file(&file).unwrap();
    }
}
