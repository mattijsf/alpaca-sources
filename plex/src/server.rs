// SPDX-License-Identifier: GPL-3.0-or-later

//! Plex server addresses, `X-Plex-*` device headers, and URL building.

use std::fmt::Write as _;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// Product name sent in `X-Plex-Product`.
const PRODUCT: &str = "Alpaca";
/// Version sent in `X-Plex-Version`.
const VERSION: &str = "0.1.0";
/// Base URL of plex.tv for PIN sign-in and resource discovery.
pub(crate) const PLEX_TV: &str = "https://plex.tv";
/// Page where the listener enters their 4-character Plex link code.
pub(crate) const LINK_URL: &str = "https://plex.tv/link";

static DEVICE_SEQ: AtomicU64 = AtomicU64::new(1);
static SESSION_SEQ: AtomicU64 = AtomicU64::new(1);

/// One connection URI listed by plex.tv for a server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Connection {
    pub(crate) uri: String,
    pub(crate) local: bool,
    pub(crate) relay: bool,
    pub(crate) address: String,
    pub(crate) port: u16,
}

impl Connection {
    /// Candidate URLs to try for this connection: the listed `uri`, plus a plain `http://`
    /// fallback for local `plex.direct` connections when a router blocks DNS rebinding.
    pub(crate) fn probe_urls(&self) -> Vec<String> {
        let mut urls = Vec::new();
        let trimmed = self.uri.trim_end_matches('/');
        if !trimmed.is_empty() {
            urls.push(trimmed.to_string());
        }
        if self.local && !self.address.is_empty() && self.port > 0 {
            let plain = format!("http://{}:{}", self.address, self.port);
            if !urls.iter().any(|u| u == &plain) {
                urls.push(plain);
            }
        }
        urls
    }
}

/// A Plex server discovered via plex.tv.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DiscoveredServer {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) access_token: String,
    pub(crate) owned: bool,
    pub(crate) connections: Vec<Connection>,
}

/// A music library section on a Plex Media Server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MusicSection {
    pub(crate) key: String,
    pub(crate) title: String,
}

/// Active signed-in Plex server and music library.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ActiveServer {
    /// plex.tv account token (for `DELETE /api/v2/users/signout` and re-discovering servers).
    pub(crate) account_token: String,
    /// plex.tv username or display title.
    pub(crate) account_name: String,
    /// Server `machineIdentifier` (`clientIdentifier` on plex.tv).
    pub(crate) server_id: String,
    /// Server friendly name.
    pub(crate) server_name: String,
    /// Reachable base URL of the Plex Media Server, no trailing slash.
    pub(crate) address: String,
    /// Token that opens this server (differs from `account_token` for shared servers).
    pub(crate) token: String,
    /// Chosen music library section key.
    pub(crate) section_key: String,
    /// Chosen music library section title.
    pub(crate) section_title: String,
}

impl ActiveServer {
    /// Builds a request URL for `path` under this server with percent-encoded query params.
    pub(crate) fn url(&self, path: &str, params: &[(&str, &str)]) -> String {
        build_url(&self.address, path, params)
    }

    /// Standard `X-Plex-*` headers carrying this server's token (never placed in the URL).
    pub(crate) fn headers(&self, device_id: &str) -> Vec<(String, String)> {
        plex_headers(device_id, Some(&self.token))
    }
}

/// Builds the standard `X-Plex-*` header pairs, optionally carrying `X-Plex-Token`.
pub(crate) fn plex_headers(device_id: &str, token: Option<&str>) -> Vec<(String, String)> {
    let mut headers = vec![
        ("X-Plex-Client-Identifier".into(), ascii(device_id)),
        ("X-Plex-Product".into(), PRODUCT.into()),
        ("X-Plex-Version".into(), VERSION.into()),
        ("X-Plex-Platform".into(), std::env::consts::OS.into()),
        ("X-Plex-Device".into(), PRODUCT.into()),
        ("X-Plex-Device-Name".into(), PRODUCT.into()),
    ];
    if let Some(tok) = token.filter(|t| !t.is_empty()) {
        headers.push(("X-Plex-Token".into(), ascii(tok)));
    }
    headers
}

/// Builds a URL from a base address, a relative path, and query parameters.
pub(crate) fn build_url(base: &str, path: &str, params: &[(&str, &str)]) -> String {
    let base = base.trim_end_matches('/');
    let rel = path.trim_start_matches('/');
    let mut out = if rel.is_empty() {
        base.to_string()
    } else {
        format!("{base}/{rel}")
    };
    for (i, (key, value)) in params.iter().enumerate() {
        out.push(if i == 0 { '?' } else { '&' });
        out.push_str(&percent_encode(key));
        out.push('=');
        out.push_str(&percent_encode(value));
    }
    out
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

/// Generates a unique per-request transcode session id.
pub(crate) fn new_session_id() -> String {
    let seq = SESSION_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    format!("alpaca-{pid}-{seq}")
}

fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

fn ascii(value: &str) -> String {
    value
        .chars()
        .map(|c| if (' '..='~').contains(&c) { c } else { '?' })
        .collect()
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
    fn builds_plex_headers_and_urls() {
        let headers = plex_headers("dev-1", Some("tok-1"));
        assert!(headers
            .iter()
            .any(|(k, v)| k == "X-Plex-Client-Identifier" && v == "dev-1"));
        assert!(headers
            .iter()
            .any(|(k, v)| k == "X-Plex-Token" && v == "tok-1"));

        let url = build_url(
            "http://127.0.0.1:32400/",
            "/library/sections/1/all",
            &[("type", "10"), ("query", "hello world")],
        );
        assert_eq!(
            url,
            "http://127.0.0.1:32400/library/sections/1/all?type=10&query=hello%20world"
        );
    }

    #[test]
    fn local_connection_includes_plain_http_fallback() {
        let conn = Connection {
            uri: "https://192-168-1-5.abc.plex.direct:32400".into(),
            local: true,
            relay: false,
            address: "192.168.1.5".into(),
            port: 32400,
        };
        let urls = conn.probe_urls();
        assert_eq!(
            urls,
            vec![
                "https://192-168-1-5.abc.plex.direct:32400",
                "http://192.168.1.5:32400",
            ]
        );
    }
}
