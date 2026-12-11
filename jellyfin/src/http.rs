// SPDX-License-Identifier: GPL-3.0-or-later

//! HTTP transport for Jellyfin API calls, behind a trait so tests run against recorded
//! responses with no network.

use std::fmt;
use std::io::Read;
use std::time::Duration;

use serde_json::Value;

/// Maximum bytes read for a single JSON API response (32 MiB).
const MAX_JSON_BYTES: u64 = 32 * 1024 * 1024;
/// Maximum bytes read for one cover image (16 MiB).
const MAX_IMAGE_BYTES: u64 = 16 * 1024 * 1024;

/// Failure returned by a Jellyfin HTTP request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HttpError {
    /// Server answered HTTP 401 (bad credentials or revoked token).
    Unauthorized,
    /// Server answered another non-2xx HTTP status.
    Http(u16),
    /// Network, I/O, or JSON decoding failure.
    Message(String),
}

impl fmt::Display for HttpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HttpError::Unauthorized => write!(f, "Unauthorized"),
            HttpError::Http(code) => write!(f, "The server answered with HTTP {code}"),
            HttpError::Message(msg) => write!(f, "{msg}"),
        }
    }
}

/// Fetches Jellyfin JSON endpoints and cover images.
pub trait Transport: Send + Sync {
    /// Sends a `GET` request with the `MediaBrowser` `Authorization` header and returns the
    /// parsed JSON body.
    ///
    /// # Errors
    /// Returns [`HttpError`] when unreachable, rejected, or not JSON.
    fn get_json(&self, url: &str, auth: &str) -> Result<Value, HttpError>;

    /// Sends a `POST` request with the `MediaBrowser` `Authorization` header and an optional
    /// JSON body. A `204 No Content` or empty `2xx` body returns `Ok(Value::Null)`.
    ///
    /// # Errors
    /// Returns [`HttpError`] when unreachable, rejected, or invalid JSON.
    fn post_json(&self, url: &str, auth: &str, body: Option<&Value>) -> Result<Value, HttpError>;

    /// Fetches raw cover image bytes with the `MediaBrowser` `Authorization` header.
    ///
    /// # Errors
    /// Returns [`HttpError`] when the image could not be fetched.
    fn get_bytes(&self, url: &str, auth: &str) -> Result<Vec<u8>, HttpError>;

    /// Sends a `DELETE` request with the `MediaBrowser` `Authorization` header.
    ///
    /// # Errors
    /// Returns [`HttpError`] when unreachable or rejected.
    fn delete(&self, _url: &str, _auth: &str) -> Result<(), HttpError> {
        Err(HttpError::Message(
            "DELETE not supported by transport".into(),
        ))
    }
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
    fn get_json(&self, url: &str, auth: &str) -> Result<Value, HttpError> {
        let response = self
            .agent
            .get(url)
            .header("Authorization", auth)
            .header("Accept", "application/json")
            .header("User-Agent", "Alpaca")
            .call()
            .map_err(|e| HttpError::Message(format!("Could not reach the server: {e}")))?;
        read_json_response(response)
    }

    fn post_json(&self, url: &str, auth: &str, body: Option<&Value>) -> Result<Value, HttpError> {
        let request = self
            .agent
            .post(url)
            .header("Authorization", auth)
            .header("Accept", "application/json")
            .header("User-Agent", "Alpaca");
        let response = match body {
            Some(json) => {
                let encoded = serde_json::to_string(json)
                    .map_err(|e| HttpError::Message(format!("Could not encode request: {e}")))?;
                request
                    .header("Content-Type", "application/json")
                    .send(encoded.as_str())
            }
            None => request.send_empty(),
        }
        .map_err(|e| HttpError::Message(format!("Could not reach the server: {e}")))?;
        read_json_response(response)
    }

    fn get_bytes(&self, url: &str, auth: &str) -> Result<Vec<u8>, HttpError> {
        let response = self
            .agent
            .get(url)
            .header("Authorization", auth)
            .header("User-Agent", "Alpaca")
            .call()
            .map_err(|e| HttpError::Message(format!("Could not reach the server: {e}")))?;
        let status = response.status().as_u16();
        if status == 401 {
            return Err(HttpError::Unauthorized);
        }
        if !(200..300).contains(&status) {
            return Err(HttpError::Http(status));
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
            .map_err(|e| HttpError::Message(format!("The answer stopped part way: {e}")))?;
        if content_type.contains("json") || content_type.contains("xml") || bytes.is_empty() {
            return Err(HttpError::Message("No cover image returned".into()));
        }
        Ok(bytes)
    }

    fn delete(&self, url: &str, auth: &str) -> Result<(), HttpError> {
        let response = self
            .agent
            .delete(url)
            .header("Authorization", auth)
            .header("Accept", "application/json")
            .header("User-Agent", "Alpaca")
            .call()
            .map_err(|e| HttpError::Message(format!("Could not reach the server: {e}")))?;
        let status = response.status().as_u16();
        if status == 401 {
            return Err(HttpError::Unauthorized);
        }
        if !(200..300).contains(&status) {
            return Err(HttpError::Http(status));
        }
        Ok(())
    }
}

fn read_json_response(response: ureq::http::Response<ureq::Body>) -> Result<Value, HttpError> {
    let status = response.status().as_u16();
    if status == 401 {
        return Err(HttpError::Unauthorized);
    }
    if !(200..300).contains(&status) {
        return Err(HttpError::Http(status));
    }
    if status == 204 {
        return Ok(Value::Null);
    }
    let mut body = String::new();
    response
        .into_body()
        .into_reader()
        .take(MAX_JSON_BYTES)
        .read_to_string(&mut body)
        .map_err(|e| HttpError::Message(format!("The answer stopped part way: {e}")))?;
    if body.trim().is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_str(&body)
        .map_err(|_| HttpError::Message("The answer was not a Jellyfin response".into()))
}
