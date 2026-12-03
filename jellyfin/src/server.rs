// SPDX-License-Identifier: GPL-3.0-or-later

//! Jellyfin server address, `MediaBrowser` authorization header, and URL building.

use std::fmt::Write as _;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// Client name sent in the `MediaBrowser` header.
const CLIENT_NAME: &str = "Alpaca";
/// Client version sent in the `MediaBrowser` header.
const CLIENT_VERSION: &str = "0.1.0";
/// Default device label sent in the `MediaBrowser` header.
const DEVICE_NAME: &str = "Alpaca";

static DEVICE_SEQ: AtomicU64 = AtomicU64::new(1);

/// Credentials for one signed-in Jellyfin server. The user's password is never stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Server {
    /// Base URL with scheme and no trailing slash, e.g. `https://media.example.com`.
    pub(crate) address: String,
    /// Jellyfin user id returned by `Users/AuthenticateByName`.
    pub(crate) user_id: String,
    /// Display name returned by `Users/AuthenticateByName` (or the login name).
    pub(crate) user_name: String,
    /// Access token returned by `Users/AuthenticateByName`.
    pub(crate) token: String,
}

impl Server {
    /// Builds a request URL for `path` (e.g. `"Items"` or `"Audio/1/universal"`) with
    /// percent-encoded query parameters.
    pub(crate) fn url(&self, path: &str, params: &[(&str, &str)]) -> String {
        build_url(&self.address, path, params)
    }

    /// The `MediaBrowser` `Authorization` header carrying this server's access token.
    pub(crate) fn authorization(&self, device_id: &str) -> String {
        authorization_header(device_id, Some(&self.token))
    }
}

/// Builds a URL from a normalized base address, a relative path, and query parameters.
pub(crate) fn build_url(base: &str, path: &str, params: &[(&str, &str)]) -> String {
    let mut out = format!(
        "{}/{}",
        base.trim_end_matches('/'),
        path.trim_start_matches('/')
    );
    for (i, (key, value)) in params.iter().enumerate() {
        out.push(if i == 0 { '?' } else { '&' });
        out.push_str(&percent_encode(key));
        out.push('=');
        out.push_str(&percent_encode(value));
    }
    out
}

/// Builds the Jellyfin `Authorization` header value:
/// `MediaBrowser Client="Alpaca", Device="Alpaca", DeviceId="...", Version="0.1.0"`
/// with `, Token="..."` appended when a token is present.
pub(crate) fn authorization_header(device_id: &str, token: Option<&str>) -> String {
    let mut header = format!(
        "MediaBrowser Client=\"{}\", Device=\"{}\", DeviceId=\"{}\", Version=\"{}\"",
        percent_encode(CLIENT_NAME),
        percent_encode(DEVICE_NAME),
        percent_encode(device_id),
        percent_encode(CLIENT_VERSION),
    );
    if let Some(tok) = token.filter(|t| !t.is_empty()) {
        let _ = write!(header, ", Token=\"{}\"", percent_encode(tok));
    }
    header
}

/// Normalizes a user-entered server address into `http(s)://host[:port][/prefix]` with no
/// trailing slash.
///
/// # Errors
/// Returns a user-facing message when the address is empty, uses an unsupported scheme, or
/// has no host.
pub(crate) fn normalize_base(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Enter the server address.".into());
    }
    let with_scheme = if trimmed.contains("://") {
        trimmed.to_string()
    } else {
        format!("https://{trimmed}")
    };
    let rest = if let Some(r) = with_scheme.strip_prefix("https://") {
        r
    } else if let Some(r) = with_scheme.strip_prefix("http://") {
        r
    } else {
        return Err("Server address must start with http:// or https://.".into());
    };
    let host = rest.split('/').next().unwrap_or("");
    if host.is_empty() || host.contains(char::is_whitespace) {
        return Err("Enter a valid server address.".into());
    }
    Ok(with_scheme.trim_end_matches('/').to_string())
}

/// Short host/path string shown next to the username in Preferences.
pub(crate) fn display_host(address: &str) -> String {
    address
        .strip_prefix("https://")
        .or_else(|| address.strip_prefix("http://"))
        .unwrap_or(address)
        .trim_end_matches('/')
        .to_string()
}

/// Generates a fresh 32-character hex device id to persist once per install.
pub(crate) fn new_device_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let pid = u64::from(std::process::id());
    let seq = DEVICE_SEQ.fetch_add(1, Ordering::Relaxed);
    let a = splitmix64((nanos as u64) ^ pid.rotate_left(17) ^ seq);
    let b = splitmix64(((nanos >> 64) as u64) ^ a.rotate_left(31) ^ seq.wrapping_mul(0x9E37_79B9));
    format!("{a:016x}{b:016x}")
}

fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

/// Percent-encodes a string per RFC 3986 (spaces as `%20`, never `+`).
pub(crate) fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        let unreserved = byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~');
        if unreserved {
            out.push(char::from(byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_server_addresses() {
        assert_eq!(
            normalize_base("media.example.com/").unwrap(),
            "https://media.example.com"
        );
        assert_eq!(
            normalize_base("http://127.0.0.1:8096/jellyfin/").unwrap(),
            "http://127.0.0.1:8096/jellyfin"
        );
        assert!(normalize_base("").is_err());
        assert!(normalize_base("https://").is_err());
        assert!(normalize_base("ftp://example.com").is_err());
    }

    #[test]
    fn formats_media_browser_header() {
        let pre = authorization_header("dev-1", None);
        assert_eq!(
            pre,
            "MediaBrowser Client=\"Alpaca\", Device=\"Alpaca\", DeviceId=\"dev-1\", Version=\"0.1.0\""
        );
        let signed = authorization_header("dev-1", Some("tok 1/2"));
        assert!(signed.ends_with(", Token=\"tok%201%2F2\""));
    }

    #[test]
    fn generates_distinct_device_ids() {
        let a = new_device_id();
        let b = new_device_id();
        assert_eq!(a.len(), 32);
        assert_eq!(b.len(), 32);
        assert_ne!(a, b);
    }
}
