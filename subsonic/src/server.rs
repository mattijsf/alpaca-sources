// SPDX-License-Identifier: GPL-3.0-or-later

//! Server address normalization and Subsonic token authentication.

use std::collections::hash_map::RandomState;
use std::fmt;
use std::hash::{BuildHasher, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::md5;

/// Subsonic API version sent on every request.
const API_VERSION: &str = "1.16.1";
/// Client identifier sent as `c`.
const CLIENT: &str = "alpaca";

static SALT_COUNTER: AtomicU64 = AtomicU64::new(1);

/// A Subsonic server address and the credentials used to reach it.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Server {
    /// Raw address as typed by the listener (or normalized URL).
    pub(crate) address: String,
    /// Account user name on the server.
    pub(crate) user: String,
    /// Account password; never logged and only sent as `md5(password + salt)`.
    pub(crate) password: String,
}

impl fmt::Debug for Server {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Server")
            .field("address", &self.address)
            .field("user", &self.user)
            .field(
                "password",
                &if self.password.is_empty() {
                    "none"
                } else {
                    "…"
                },
            )
            .finish()
    }
}

impl Server {
    /// The normalized base URL (`http://...` or `https://...` without trailing slash), or
    /// `None` when the address is empty or not a web URL.
    pub(crate) fn base(&self) -> Option<String> {
        normalize_base(&self.address)
    }

    /// The server's host and optional path without its scheme, for display.
    pub(crate) fn host(&self) -> String {
        let base = self
            .base()
            .unwrap_or_else(|| self.address.trim().to_string());
        base.split_once("://")
            .map_or(base.as_str(), |(_, rest)| rest)
            .trim_end_matches('/')
            .to_string()
    }

    /// Builds `<base>/rest/<endpoint>` with fresh token authentication and `params`.
    pub(crate) fn url(&self, endpoint: &str, params: &[(&str, &str)]) -> Option<String> {
        let base = self.base()?;
        let salt = fresh_salt();
        let token = token(&self.password, &salt);
        let mut out = format!("{base}/rest/{endpoint}?");
        append_param(&mut out, "u", &self.user, true);
        append_param(&mut out, "t", &token, false);
        append_param(&mut out, "s", &salt, false);
        append_param(&mut out, "v", API_VERSION, false);
        append_param(&mut out, "c", CLIENT, false);
        append_param(&mut out, "f", "json", false);
        for (key, value) in params {
            append_param(&mut out, key, value, false);
        }
        Some(out)
    }
}

/// Normalizes a server address: trims whitespace and trailing slashes, prepends `https://`
/// when no scheme is present, and verifies it is an `http://` or `https://` URL with a
/// non-empty host and no whitespace or control characters.
pub(crate) fn normalize_base(address: &str) -> Option<String> {
    let trimmed = address.trim();
    if trimmed.is_empty() {
        return None;
    }
    let whole = if trimmed.contains("://") {
        trimmed.trim_end_matches('/').to_string()
    } else {
        let bare = trimmed.trim_end_matches('/');
        if bare.is_empty() {
            return None;
        }
        format!("https://{bare}")
    };
    let rest = whole
        .strip_prefix("https://")
        .or_else(|| whole.strip_prefix("http://"))?;
    let host = rest.split('/').next().unwrap_or("");
    if host.is_empty() || whole.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    Some(whole)
}

/// Computes Subsonic's authentication token `md5(password + salt)` as lower-case hex.
pub(crate) fn token(password: &str, salt: &str) -> String {
    let mut combined = String::with_capacity(password.len() + salt.len());
    combined.push_str(password);
    combined.push_str(salt);
    md5::hex(combined.as_bytes())
}

/// Generates a fresh 16-character hexadecimal salt from OS entropy, a monotonic counter and
/// the clock.
fn fresh_salt() -> String {
    let n = SALT_COUNTER.fetch_add(1, Ordering::Relaxed);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let a = RandomState::new().build_hasher().finish();
    let b = RandomState::new().build_hasher().finish();
    let mut seed = [0u8; 40];
    seed[0..8].copy_from_slice(&a.to_le_bytes());
    seed[8..16].copy_from_slice(&b.to_le_bytes());
    seed[16..24].copy_from_slice(&n.to_le_bytes());
    seed[24..40].copy_from_slice(&now.to_le_bytes());
    md5::hex(&seed)[..16].to_string()
}

fn append_param(out: &mut String, key: &str, value: &str, first: bool) {
    if !first {
        out.push('&');
    }
    percent_encode(out, key);
    out.push('=');
    percent_encode(out, value);
}

/// Percent-encodes `text` for a URL query component (RFC 3986 unreserved characters pass
/// through unchanged).
fn percent_encode(out: &mut String, text: &str) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    for &byte in text.as_bytes() {
        let unreserved = byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~');
        if unreserved {
            out.push(byte as char);
        } else {
            out.push('%');
            out.push(HEX[(byte >> 4) as usize] as char);
            out.push(HEX[(byte & 0x0f) as usize] as char);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{normalize_base, token, Server};

    #[test]
    fn normalizes_server_addresses() {
        assert_eq!(
            normalize_base("music.example.com"),
            Some("https://music.example.com".into())
        );
        assert_eq!(
            normalize_base("  http://localhost:4533/  "),
            Some("http://localhost:4533".into())
        );
        assert_eq!(
            normalize_base("https://home.example/music///"),
            Some("https://home.example/music".into())
        );
        assert_eq!(normalize_base(""), None);
        assert_eq!(normalize_base("ftp://example.com"), None);
        assert_eq!(normalize_base("https://"), None);
        assert_eq!(normalize_base("https://bad host"), None);
    }

    #[test]
    fn builds_authenticated_urls_with_unique_salts() {
        let server = Server {
            address: "http://localhost:4533".into(),
            user: "alice".into(),
            password: "secret".into(),
        };
        let first = server.url("ping", &[]).unwrap();
        let second = server.url("ping", &[("id", "a b/c")]).unwrap();
        assert!(first.starts_with("http://localhost:4533/rest/ping?u=alice&t="));
        assert!(first.contains("&v=1.16.1&c=alpaca&f=json"));
        assert!(!first.contains("secret"));
        assert_ne!(first, second);
        assert!(second.ends_with("&id=a%20b%2Fc"));
        assert_eq!(
            token("sesame", "c19b2d"),
            "26719a1196d2a940705a59634eb18eab"
        );
        assert!(!format!("{server:?}").contains("secret"));
    }
}
