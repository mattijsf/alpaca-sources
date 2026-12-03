// SPDX-License-Identifier: GPL-3.0-or-later

//! HTTP transport for Subsonic API calls, behind a trait so tests run against recorded
//! responses with no network.

use std::io::Read;
use std::time::Duration;

use serde_json::Value;

/// Maximum bytes read for a single JSON API response (32 MiB, generous for huge libraries).
const MAX_JSON_BYTES: u64 = 32 * 1024 * 1024;
/// Maximum bytes read for one cover image (16 MiB).
const MAX_IMAGE_BYTES: u64 = 16 * 1024 * 1024;

/// Fetches Subsonic API JSON responses and cover art bytes.
pub trait Transport: Send + Sync {
    /// Fetches a Subsonic REST endpoint URL and returns the parsed `subsonic-response`
    /// JSON object, or a human-readable error if unreachable, rejected, or refused.
    ///
    /// # Errors
    /// Returns why the server could not be reached or refused the request.
    fn get_json(&self, url: &str) -> Result<Value, String>;

    /// Fetches raw image bytes from `getCoverArt`.
    ///
    /// # Errors
    /// Returns why the image could not be fetched.
    fn get_bytes(&self, url: &str) -> Result<Vec<u8>, String>;
}

/// Parses a Subsonic JSON response body, extracting the `subsonic-response` object and
/// reporting Subsonic-level errors (`"status": "failed"`) as `Err`.
///
/// # Errors
/// Returns why the response is not a valid Subsonic answer or why the server refused it.
pub fn parse_envelope(body: &str) -> Result<Value, String> {
    let root: Value = serde_json::from_str(body)
        .map_err(|_| "The answer was not a Subsonic response".to_string())?;
    let response = root
        .get("subsonic-response")
        .filter(|v| v.is_object())
        .ok_or_else(|| "The answer was not a Subsonic response".to_string())?;
    let failed = response.get("status").and_then(Value::as_str) == Some("failed");
    let error = response.get("error").filter(|v| v.is_object());
    if failed || error.is_some() {
        let message = error
            .and_then(|e| e.get("message"))
            .and_then(Value::as_str)
            .filter(|m| !m.is_empty())
            .unwrap_or("request refused");
        return Err(format!("The server said no: {message}"));
    }
    Ok(response.clone())
}

/// Live HTTP transport over `ureq`.
pub(crate) struct UreqTransport {
    agent: ureq::Agent,
}

impl UreqTransport {
    pub(crate) fn new() -> UreqTransport {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_connect(Some(Duration::from_secs(15)))
            .timeout_recv_response(Some(Duration::from_secs(60)))
            .http_status_as_error(false)
            .build()
            .into();
        UreqTransport { agent }
    }
}

impl Transport for UreqTransport {
    fn get_json(&self, url: &str) -> Result<Value, String> {
        let response = self
            .agent
            .get(url)
            .header("User-Agent", "Alpaca")
            .call()
            .map_err(|e| format!("Could not reach the server: {e}"))?;
        let status = response.status().as_u16();
        if !(200..300).contains(&status) {
            return Err(format!("The server answered with HTTP {status}"));
        }
        let mut body = String::new();
        response
            .into_body()
            .into_reader()
            .take(MAX_JSON_BYTES)
            .read_to_string(&mut body)
            .map_err(|e| format!("The answer stopped part way: {e}"))?;
        parse_envelope(&body)
    }

    fn get_bytes(&self, url: &str) -> Result<Vec<u8>, String> {
        let response = self
            .agent
            .get(url)
            .header("User-Agent", "Alpaca")
            .call()
            .map_err(|e| format!("Could not reach the server: {e}"))?;
        let status = response.status().as_u16();
        if !(200..300).contains(&status) {
            return Err(format!("The server answered with HTTP {status}"));
        }
        let content_type = response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();
        let mut bytes = Vec::new();
        response
            .into_body()
            .into_reader()
            .take(MAX_IMAGE_BYTES)
            .read_to_end(&mut bytes)
            .map_err(|e| format!("The answer stopped part way: {e}"))?;
        if content_type.contains("json") || content_type.contains("xml") || bytes.is_empty() {
            return Err("No cover image returned".into());
        }
        Ok(bytes)
    }
}
