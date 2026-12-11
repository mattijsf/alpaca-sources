// SPDX-License-Identifier: GPL-3.0-or-later

//! HTTP transport for plex.tv and Plex Media Server API calls, behind a trait so tests run
//! against recorded responses with no network.

use std::fmt;
use std::io::Read;
use std::time::Duration;

use serde_json::Value;

/// Maximum bytes read for a single JSON API response (32 MiB).
const MAX_JSON_BYTES: u64 = 32 * 1024 * 1024;
/// Maximum bytes read for one cover image (16 MiB).
const MAX_IMAGE_BYTES: u64 = 16 * 1024 * 1024;

/// Failure returned by a Plex HTTP request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HttpError {
    /// Server answered HTTP 401 (revoked or invalid token).
    Unauthorized,
    /// Server answered HTTP 404 (e.g. expired PIN or missing item).
    NotFound,
    /// Server answered another non-2xx HTTP status.
    Http(u16),
    /// Network, I/O, or JSON decoding failure.
    Message(String),
}

impl fmt::Display for HttpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HttpError::Unauthorized => write!(f, "Unauthorized"),
            HttpError::NotFound => write!(f, "Not found"),
            HttpError::Http(code) => write!(f, "The server answered with HTTP {code}"),
            HttpError::Message(msg) => write!(f, "{msg}"),
        }
    }
}

/// Fetches Plex JSON endpoints and cover images.
pub trait Transport: Send + Sync {
    /// Sends a `GET` request with custom headers (`X-Plex-*`, paging) and parses JSON.
    ///
    /// # Errors
    /// Returns [`HttpError`] when unreachable, rejected, or not JSON.
    fn get_json(&self, url: &str, headers: &[(String, String)]) -> Result<Value, HttpError>;

    /// Sends a `POST` request with custom headers and an empty body, parsing JSON.
    ///
    /// # Errors
    /// Returns [`HttpError`] when unreachable, rejected, or not JSON.
    fn post_json(&self, url: &str, headers: &[(String, String)]) -> Result<Value, HttpError>;

    /// Sends a `DELETE` request with custom headers (used for `api/v2/users/signout`).
    ///
    /// # Errors
    /// Returns [`HttpError`] when unreachable or rejected.
    fn delete(&self, url: &str, headers: &[(String, String)]) -> Result<(), HttpError>;

    /// Fetches raw cover image bytes with custom headers (`X-Plex-Token`).
    ///
    /// # Errors
    /// Returns [`HttpError`] when the image could not be fetched.
    fn get_bytes(&self, url: &str, headers: &[(String, String)]) -> Result<Vec<u8>, HttpError>;

    /// Sends a `PUT` request with custom headers (used for metadata edits and ratings).
    ///
    /// # Errors
    /// Returns [`HttpError`] when unreachable or rejected.
    fn put(&self, _url: &str, _headers: &[(String, String)]) -> Result<(), HttpError> {
        Err(HttpError::Message("PUT not supported by transport".into()))
    }
}

/// Live HTTP transport over `ureq`.
pub(crate) struct UreqTransport {
    agent: ureq::Agent,
}

impl UreqTransport {
    pub(crate) fn new() -> UreqTransport {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_connect(Some(Duration::from_secs(10)))
            .timeout_recv_response(Some(Duration::from_secs(60)))
            .http_status_as_error(false)
            .build()
            .into();
        UreqTransport { agent }
    }
}

impl Transport for UreqTransport {
    fn get_json(&self, url: &str, headers: &[(String, String)]) -> Result<Value, HttpError> {
        let mut req = self
            .agent
            .get(url)
            .header("Accept", "application/json")
            .header("User-Agent", "Alpaca");
        for (k, v) in headers {
            req = req.header(k.as_str(), v.as_str());
        }
        let response = req
            .call()
            .map_err(|e| HttpError::Message(format!("Could not reach the server: {e}")))?;
        read_json_response(response)
    }

    fn post_json(&self, url: &str, headers: &[(String, String)]) -> Result<Value, HttpError> {
        let mut req = self
            .agent
            .post(url)
            .header("Accept", "application/json")
            .header("User-Agent", "Alpaca");
        for (k, v) in headers {
            req = req.header(k.as_str(), v.as_str());
        }
        let response = req
            .send_empty()
            .map_err(|e| HttpError::Message(format!("Could not reach the server: {e}")))?;
        read_json_response(response)
    }

    fn delete(&self, url: &str, headers: &[(String, String)]) -> Result<(), HttpError> {
        let mut req = self
            .agent
            .delete(url)
            .header("Accept", "application/json")
            .header("User-Agent", "Alpaca");
        for (k, v) in headers {
            req = req.header(k.as_str(), v.as_str());
        }
        let response = req
            .call()
            .map_err(|e| HttpError::Message(format!("Could not reach the server: {e}")))?;
        let status = response.status().as_u16();
        if status == 401 {
            return Err(HttpError::Unauthorized);
        }
        if status == 404 {
            return Err(HttpError::NotFound);
        }
        if !(200..300).contains(&status) {
            return Err(HttpError::Http(status));
        }
        Ok(())
    }

    fn get_bytes(&self, url: &str, headers: &[(String, String)]) -> Result<Vec<u8>, HttpError> {
        let mut req = self.agent.get(url).header("User-Agent", "Alpaca");
        for (k, v) in headers {
            req = req.header(k.as_str(), v.as_str());
        }
        let response = req
            .call()
            .map_err(|e| HttpError::Message(format!("Could not reach the server: {e}")))?;
        let status = response.status().as_u16();
        if status == 401 {
            return Err(HttpError::Unauthorized);
        }
        if status == 404 {
            return Err(HttpError::NotFound);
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

    fn put(&self, url: &str, headers: &[(String, String)]) -> Result<(), HttpError> {
        let mut req = self
            .agent
            .put(url)
            .header("Accept", "application/json")
            .header("User-Agent", "Alpaca");
        for (k, v) in headers {
            req = req.header(k.as_str(), v.as_str());
        }
        let response = req
            .send_empty()
            .map_err(|e| HttpError::Message(format!("Could not reach the server: {e}")))?;
        let status = response.status().as_u16();
        if status == 401 {
            return Err(HttpError::Unauthorized);
        }
        if status == 404 {
            return Err(HttpError::NotFound);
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
    if status == 404 {
        return Err(HttpError::NotFound);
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
        .map_err(|_| HttpError::Message("The answer was not a Plex response".into()))
}
