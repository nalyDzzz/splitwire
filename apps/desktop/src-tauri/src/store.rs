//! Saved tunnels and settings, kept in the app's local data folder.
//!
//! Tunnels contain private keys, so on Windows the file is encrypted with
//! DPAPI for the current user (the same approach as WireGuard for Windows).
//! On Linux only the user can read the files, like SSH keys.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::Context;
use serde::{Deserialize, Serialize};
use splitwire_core::model::Tunnel;

const TUNNELS_FILE: &str = "tunnels.dat";
const SETTINGS_FILE: &str = "settings.json";
/// Written right before an update installs; holds the tunnel to reconnect.
const RESUME_FILE: &str = "resume-after-update.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub close_to_tray: bool,
    pub launch_at_login: bool,
    pub connect_on_launch: bool,
    pub last_tunnel_id: Option<String>,
    /// Check GitHub for new releases in the background.
    pub auto_check_updates: bool,
    /// Probe the tunnel by fetching a test page through it.
    pub health_check: bool,
    /// Take the colors of the desktop's theme, on Omarchy.
    pub follow_desktop_theme: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            close_to_tray: true,
            launch_at_login: false,
            connect_on_launch: false,
            last_tunnel_id: None,
            auto_check_updates: true,
            health_check: true,
            follow_desktop_theme: true,
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Resume {
    tunnel_id: String,
}

#[derive(Serialize, Deserialize)]
struct TunnelsFile {
    version: u32,
    tunnels: Vec<Tunnel>,
}

pub struct Store {
    dir: PathBuf,
    pub tunnels: Vec<Tunnel>,
    pub settings: Settings,
}

impl Store {
    pub fn load(dir: PathBuf) -> anyhow::Result<Self> {
        create_private_dir(&dir).with_context(|| format!("can't create {}", dir.display()))?;

        let tunnels = match fs::read(dir.join(TUNNELS_FILE)) {
            Ok(bytes) => {
                let plain = protect::unprotect(&bytes).context("can't decrypt saved tunnels")?;
                serde_json::from_slice::<TunnelsFile>(&plain).context("saved tunnels are corrupt")?.tunnels
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e).context("can't read saved tunnels"),
        };

        let settings = match fs::read(dir.join(SETTINGS_FILE)) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_default(),
            Err(_) => Settings::default(),
        };

        Ok(Self { dir, tunnels, settings })
    }

    pub fn tunnel(&self, id: &str) -> Option<&Tunnel> {
        self.tunnels.iter().find(|t| t.id == id)
    }

    pub fn upsert(&mut self, tunnel: Tunnel) -> anyhow::Result<()> {
        match self.tunnels.iter_mut().find(|t| t.id == tunnel.id) {
            Some(existing) => *existing = tunnel,
            None => self.tunnels.push(tunnel),
        }
        self.save_tunnels()
    }

    pub fn remove(&mut self, id: &str) -> anyhow::Result<()> {
        self.tunnels.retain(|t| t.id != id);
        self.sync_last_tunnel();
        if self.settings.last_tunnel_id.as_deref() == Some(id) {
            self.settings.last_tunnel_id = None;
            self.save_settings()?;
        }
        self.save_tunnels()
    }

    pub fn save_tunnels(&self) -> anyhow::Result<()> {
        let json = serde_json::to_vec(&TunnelsFile { version: 1, tunnels: self.tunnels.clone() })?;
        write_atomic(&self.dir.join(TUNNELS_FILE), &protect::protect(&json)?)
    }

    pub fn save_settings(&self) -> anyhow::Result<()> {
        write_atomic(&self.dir.join(SETTINGS_FILE), &serde_json::to_vec_pretty(&self.settings)?)
    }

    /// Picks up the tunnel used last from disk: `splitwire connect` in a
    /// terminal changes it while the app runs.
    pub fn sync_last_tunnel(&mut self) {
        let saved = fs::read(self.dir.join(SETTINGS_FILE)).ok().and_then(|bytes| serde_json::from_slice::<Settings>(&bytes).ok());
        if let Some(saved) = saved {
            self.settings.last_tunnel_id = saved.last_tunnel_id;
        }
    }

    /// Changes the settings a person can edit. The tunnel used last isn't one.
    pub fn update_settings(&mut self, settings: Settings) -> anyhow::Result<()> {
        self.sync_last_tunnel();
        self.settings = Settings { last_tunnel_id: self.settings.last_tunnel_id.take(), ..settings };
        self.save_settings()
    }

    /// Remembers a tunnel to reconnect once the updated app starts.
    pub fn set_resume(&self, tunnel_id: &str) -> anyhow::Result<()> {
        let resume = Resume { tunnel_id: tunnel_id.to_string() };
        write_atomic(&self.dir.join(RESUME_FILE), &serde_json::to_vec(&resume)?)
    }

    /// The tunnel to reconnect after an update, if any. Reading clears it.
    pub fn take_resume(&self) -> Option<String> {
        let path = self.dir.join(RESUME_FILE);
        let bytes = fs::read(&path).ok()?;
        let _ = fs::remove_file(&path);
        serde_json::from_slice::<Resume>(&bytes).ok().map(|r| r.tunnel_id)
    }
}

/// Creates the folder, which only the user can open.
fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Writes a file that holds secrets: on Linux, only the user can read it. (On
/// Windows, the user's folders already work that way.)
pub fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(path)?;
    #[cfg(unix)]
    {
        // The mode above only applies to new files.
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    std::io::Write::write_all(&mut file, bytes)
}

/// Writes to a temp file and renames it over the target, so a crash can't
/// leave a half-written file.
fn write_atomic(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    let tmp = path.with_extension("tmp");
    write_private(&tmp, bytes).with_context(|| format!("can't write {}", tmp.display()))?;
    fs::rename(&tmp, path).with_context(|| format!("can't replace {}", path.display()))
}

#[cfg(windows)]
mod protect {
    use anyhow::bail;
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    pub fn protect(data: &[u8]) -> anyhow::Result<Vec<u8>> {
        run(data, true)
    }

    pub fn unprotect(data: &[u8]) -> anyhow::Result<Vec<u8>> {
        run(data, false)
    }

    fn run(data: &[u8], encrypt: bool) -> anyhow::Result<Vec<u8>> {
        let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
        let mut output = CRYPT_INTEGER_BLOB::default();
        let result = unsafe {
            if encrypt {
                CryptProtectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut output)
            } else {
                CryptUnprotectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut output)
            }
        };
        if let Err(error) = result {
            bail!("DPAPI failed: {error}");
        }
        let bytes = unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec() };
        unsafe {
            LocalFree(Some(HLOCAL(output.pbData as *mut _)));
        }
        Ok(bytes)
    }
}

/// Other systems have nothing like DPAPI that's always there: a desktop
/// keyring may be missing, or locked when the app starts with the session.
#[cfg(not(windows))]
mod protect {
    pub fn protect(data: &[u8]) -> anyhow::Result<Vec<u8>> {
        Ok(data.to_vec())
    }

    pub fn unprotect(data: &[u8]) -> anyhow::Result<Vec<u8>> {
        Ok(data.to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_encrypted_tunnels() {
        let dir = std::env::temp_dir().join(format!("splitwire-store-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let text = format!(
            "[Interface]\nPrivateKey={}\nAddress=10.0.0.2/32\n[Peer]\nPublicKey={}\nEndpoint=1.2.3.4:51820\nAllowedIPs=0.0.0.0/0\n",
            splitwire_core::keys::generate_private_key(),
            splitwire_core::keys::public_key(&splitwire_core::keys::generate_private_key()).unwrap()
        );
        let tunnel = splitwire_core::wgconf::parse(&text, "t").unwrap().tunnel;

        let mut store = Store::load(dir.clone()).unwrap();
        store.upsert(tunnel.clone()).unwrap();
        let raw = fs::read(dir.join(TUNNELS_FILE)).unwrap();
        if cfg!(windows) {
            assert!(!String::from_utf8_lossy(&raw).contains(&tunnel.interface.private_key));
        }

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
            assert_eq!((mode(&dir), mode(&dir.join(TUNNELS_FILE))), (0o700, 0o600));
        }

        let reloaded = Store::load(dir.clone()).unwrap();
        assert_eq!(reloaded.tunnels, vec![tunnel]);

        // The resume marker is read once.
        assert_eq!(reloaded.take_resume(), None);
        reloaded.set_resume("abc").unwrap();
        assert_eq!(reloaded.take_resume().as_deref(), Some("abc"));
        assert_eq!(reloaded.take_resume(), None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn follows_the_tunnel_another_process_used_last() {
        let dir = std::env::temp_dir().join(format!("splitwire-last-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut app = Store::load(dir.clone()).unwrap();
        app.settings.last_tunnel_id = Some("a".into());
        app.save_settings().unwrap();
        let from_window = app.settings.clone();

        let mut cli = Store::load(dir.clone()).unwrap();
        cli.settings.last_tunnel_id = Some("b".into());
        cli.save_settings().unwrap();

        // The window still thinks it's "a" when it saves an unrelated change.
        app.update_settings(Settings { close_to_tray: false, ..from_window }).unwrap();
        assert_eq!(app.settings.last_tunnel_id.as_deref(), Some("b"));
        let saved = Store::load(dir.clone()).unwrap().settings;
        assert_eq!((saved.last_tunnel_id.as_deref(), saved.close_to_tray), (Some("b"), false));

        cli.settings.last_tunnel_id = Some("c".into());
        cli.save_settings().unwrap();
        app.sync_last_tunnel();
        assert_eq!(app.settings.last_tunnel_id.as_deref(), Some("c"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn old_settings_files_get_new_defaults() {
        let settings: Settings = serde_json::from_str(r#"{"closeToTray":false}"#).unwrap();
        assert!(!settings.close_to_tray);
        assert!(settings.auto_check_updates);
        assert!(settings.health_check);
    }
}
