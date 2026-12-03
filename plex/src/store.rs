// SPDX-License-Identifier: GPL-3.0-or-later

//! Persisting Plex tokens and settings in the source's data folder, readable by the
//! listener alone on Unix (`0600`).

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::server::{new_device_id, ActiveServer};

const ACCOUNT_FILE: &str = "account.txt";
const SETTINGS_FILE: &str = "settings.txt";

static WRITE_COUNT: AtomicU64 = AtomicU64::new(0);

/// Saved state on disk for one Plex source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Stored {
    /// Active signed-in server, if any.
    pub(crate) server: Option<ActiveServer>,
    /// Stable `X-Plex-Client-Identifier` for this install, kept across sign-outs.
    pub(crate) device_id: String,
    /// Stream quality id (`auto`, `original`, `320`, `192`, `128`).
    pub(crate) quality: String,
}

impl Stored {
    /// Reads whatever is stored in `dir`; missing or unreadable files give defaults.
    pub(crate) fn load(dir: &Path) -> Stored {
        let mut stored = Stored {
            server: None,
            device_id: String::new(),
            quality: "auto".into(),
        };
        if let Ok(text) = fs::read_to_string(dir.join(SETTINGS_FILE)) {
            for line in text.lines() {
                if let Some((key, value)) = line.split_once('\t') {
                    match key {
                        "device_id" => stored.device_id = value.to_string(),
                        "quality" => stored.quality = value.to_string(),
                        _ => {}
                    }
                }
            }
        }
        if stored.device_id.is_empty() {
            stored.device_id = new_device_id();
        }
        if let Ok(text) = fs::read_to_string(dir.join(ACCOUNT_FILE)) {
            stored.server = parse_account(&text);
        }
        stored
    }

    /// Saves the active tokens with user-only permissions (`0600` on Unix), or removes the
    /// account file when signed out.
    pub(crate) fn save_account(&self, dir: &Path) -> Result<(), String> {
        let path = dir.join(ACCOUNT_FILE);
        match &self.server {
            Some(server) => {
                let text = format!(
                    "account_token\t{}\naccount_name\t{}\nserver_id\t{}\nserver_name\t{}\naddress\t{}\ntoken\t{}\nsection_key\t{}\nsection_title\t{}\n",
                    clean(&server.account_token),
                    clean(&server.account_name),
                    clean(&server.server_id),
                    clean(&server.server_name),
                    clean(&server.address),
                    clean(&server.token),
                    clean(&server.section_key),
                    clean(&server.section_title),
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

    /// Saves non-secret settings (device id and quality).
    pub(crate) fn save_settings(&self, dir: &Path) -> Result<(), String> {
        let path = dir.join(SETTINGS_FILE);
        let text = format!(
            "device_id\t{}\nquality\t{}\n",
            clean(&self.device_id),
            clean(&self.quality),
        );
        write_private(&path, text.as_bytes())
    }
}

fn parse_account(text: &str) -> Option<ActiveServer> {
    let mut account_token = String::new();
    let mut account_name = String::new();
    let mut server_id = String::new();
    let mut server_name = String::new();
    let mut address = String::new();
    let mut token = String::new();
    let mut section_key = String::new();
    let mut section_title = String::new();
    for line in text.lines() {
        if let Some((key, value)) = line.split_once('\t') {
            match key {
                "account_token" => account_token = value.to_string(),
                "account_name" => account_name = value.to_string(),
                "server_id" => server_id = value.to_string(),
                "server_name" => server_name = value.to_string(),
                "address" => address = value.to_string(),
                "token" => token = value.to_string(),
                "section_key" => section_key = value.to_string(),
                "section_title" => section_title = value.to_string(),
                _ => {}
            }
        }
    }
    if address.is_empty() || token.is_empty() || section_key.is_empty() {
        return None;
    }
    Some(ActiveServer {
        account_token,
        account_name,
        server_id,
        server_name,
        address,
        token,
        section_key,
        section_title,
    })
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
    fn round_trips_tokens_with_user_only_permissions() {
        let dir = std::env::temp_dir().join(format!("alpaca-plex-store-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let stored = Stored {
            server: Some(ActiveServer {
                account_token: "acct-tok".into(),
                account_name: "alice".into(),
                server_id: "srv-1".into(),
                server_name: "Home Server".into(),
                address: "http://192.168.1.10:32400".into(),
                token: "srv-tok".into(),
                section_key: "3".into(),
                section_title: "Music".into(),
            }),
            device_id: "abcdef0123456789abcdef0123456789".into(),
            quality: "320".into(),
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
        assert_eq!(after.device_id, "abcdef0123456789abcdef0123456789");
        assert_eq!(after.quality, "320");

        let _ = fs::remove_dir_all(&dir);
    }
}
