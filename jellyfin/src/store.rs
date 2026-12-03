// SPDX-License-Identifier: GPL-3.0-or-later

//! Persisting the Jellyfin access token and settings in the source's data folder, readable
//! by the listener alone on Unix. The user's password is never written to disk.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::server::{new_device_id, Server};

const ACCOUNT_FILE: &str = "account.txt";
const SETTINGS_FILE: &str = "settings.txt";

static WRITE_COUNT: AtomicU64 = AtomicU64::new(0);

/// Saved state on disk for one Jellyfin source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Stored {
    /// Active server session, if signed in.
    pub(crate) server: Option<Server>,
    /// Stable device id for this install, kept across sign-outs.
    pub(crate) device_id: String,
    /// Last server address typed (pre-filled on sign-in).
    pub(crate) last_address: String,
    /// Last username typed (pre-filled on sign-in).
    pub(crate) last_user: String,
    /// Stream quality id (`auto`, `original`, `320`, `192`, `128`).
    pub(crate) quality: String,
}

impl Stored {
    /// Reads whatever is stored in `dir`; missing or unreadable files give defaults.
    pub(crate) fn load(dir: &Path) -> Stored {
        let mut stored = Stored {
            server: None,
            device_id: String::new(),
            last_address: String::new(),
            last_user: String::new(),
            quality: "auto".into(),
        };
        if let Ok(text) = fs::read_to_string(dir.join(SETTINGS_FILE)) {
            for line in text.lines() {
                if let Some((key, value)) = line.split_once('\t') {
                    match key {
                        "device_id" => stored.device_id = value.to_string(),
                        "quality" => stored.quality = value.to_string(),
                        "last_address" => stored.last_address = value.to_string(),
                        "last_user" => stored.last_user = value.to_string(),
                        _ => {}
                    }
                }
            }
        }
        if stored.device_id.is_empty() {
            stored.device_id = new_device_id();
        }
        if let Ok(text) = fs::read_to_string(dir.join(ACCOUNT_FILE)) {
            let (mut address, mut user_id, mut user_name, mut token) =
                (String::new(), String::new(), String::new(), String::new());
            for line in text.lines() {
                if let Some((key, value)) = line.split_once('\t') {
                    match key {
                        "address" => address = value.to_string(),
                        "user_id" => user_id = value.to_string(),
                        "user_name" => user_name = value.to_string(),
                        "token" => token = value.to_string(),
                        _ => {}
                    }
                }
            }
            if !address.is_empty() && !user_id.is_empty() && !token.is_empty() {
                stored.last_address.clone_from(&address);
                if !user_name.is_empty() {
                    stored.last_user.clone_from(&user_name);
                }
                stored.server = Some(Server {
                    address,
                    user_id,
                    user_name,
                    token,
                });
            }
        }
        stored
    }

    /// Saves the active token with user-only permissions (`0600` on Unix), or removes the
    /// account file when signed out.
    pub(crate) fn save_account(&self, dir: &Path) -> Result<(), String> {
        let path = dir.join(ACCOUNT_FILE);
        match &self.server {
            Some(server) => {
                let text = format!(
                    "address\t{}\nuser_id\t{}\nuser_name\t{}\ntoken\t{}\n",
                    clean(&server.address),
                    clean(&server.user_id),
                    clean(&server.user_name),
                    clean(&server.token),
                );
                write_private(&path, text.as_bytes())
            }
            None => match fs::remove_file(&path) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(e) => Err(format!("could not remove saved account: {e}")),
            },
        }
    }

    /// Saves non-secret settings (device id, quality, and last server/user).
    pub(crate) fn save_settings(&self, dir: &Path) -> Result<(), String> {
        let path = dir.join(SETTINGS_FILE);
        let text = format!(
            "device_id\t{}\nquality\t{}\nlast_address\t{}\nlast_user\t{}\n",
            clean(&self.device_id),
            clean(&self.quality),
            clean(&self.last_address),
            clean(&self.last_user),
        );
        write_private(&path, text.as_bytes())
    }
}

fn clean(value: &str) -> String {
    value
        .chars()
        .filter(|c| !matches!(c, '\t' | '\n' | '\r'))
        .collect()
}

/// Atomically writes `bytes` to `path`, creating the file with `0600` permissions on Unix
/// before writing any content.
fn write_private(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let Some(parent) = path.parent() else {
        return Err("invalid data folder".into());
    };
    fs::create_dir_all(parent).map_err(|e| format!("could not create data folder: {e}"))?;
    let seq = WRITE_COUNT.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let temp = temp_path(path, pid, seq);
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(&temp)
        .map_err(|e| format!("could not write {}: {e}", path.display()))?;
    if let Err(e) = file.write_all(bytes).and_then(|()| file.sync_all()) {
        let _ = fs::remove_file(&temp);
        return Err(format!("could not write {}: {e}", path.display()));
    }
    drop(file);
    if let Err(e) = fs::rename(&temp, path) {
        let _ = fs::remove_file(&temp);
        return Err(format!("could not replace {}: {e}", path.display()));
    }
    Ok(())
}

fn temp_path(path: &Path, pid: u32, seq: u64) -> PathBuf {
    let name = path
        .file_name()
        .map_or_else(|| "tmp".into(), |n| n.to_string_lossy().into_owned());
    path.with_file_name(format!(".{name}.{pid}.{seq}.part"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_token_with_user_only_permissions() {
        let dir =
            std::env::temp_dir().join(format!("alpaca-jellyfin-store-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let stored = Stored {
            server: Some(Server {
                address: "https://media.example".into(),
                user_id: "u1".into(),
                user_name: "alice".into(),
                token: "tok-secret".into(),
            }),
            device_id: "0123456789abcdef0123456789abcdef".into(),
            last_address: "https://media.example".into(),
            last_user: "alice".into(),
            quality: "192".into(),
        };
        stored.save_account(&dir).unwrap();
        stored.save_settings(&dir).unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(dir.join(ACCOUNT_FILE))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }

        let loaded = Stored::load(&dir);
        assert_eq!(loaded, stored);

        let mut out = loaded;
        out.server = None;
        out.save_account(&dir).unwrap();
        assert!(!dir.join(ACCOUNT_FILE).exists());
        let after = Stored::load(&dir);
        assert_eq!(after.server, None);
        assert_eq!(after.device_id, "0123456789abcdef0123456789abcdef");
        assert_eq!(after.quality, "192");

        let _ = fs::remove_dir_all(&dir);
    }
}
