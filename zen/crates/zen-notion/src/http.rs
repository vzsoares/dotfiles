use std::time::Duration;

use serde_json::Value;
use zen_core::{py, secrets};

use crate::{Error, Result, text};

const NOTION_VERSION: &str = "2025-09-03";
const RETRIES: u32 = 2;

/// `$ZEN_NOTION_API` overrides the host, loopback only: the token goes with it.
pub fn api_base() -> String {
    let base = std::env::var("ZEN_NOTION_API").unwrap_or_default();
    if is_loopback(&base) {
        format!("{base}/v1")
    } else {
        "https://api.notion.com/v1".into()
    }
}

/// Exactly a loopback host and a port: anything more could name another host.
fn is_loopback(base: &str) -> bool {
    ["http://127.0.0.1:", "http://localhost:"]
        .iter()
        .filter_map(|host| base.strip_prefix(host))
        .any(|port| !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()))
}

/// `NOTION_TOKEN` from the env, else from `~/.zshrc.local`.
pub fn load_token() -> Result<String> {
    secrets::get("NOTION_TOKEN").ok_or_else(|| {
        Error::config(
            "NOTION_TOKEN is not set: export it, or add `export NOTION_TOKEN=...` to ~/.zshrc.local",
        )
    })
}

pub struct Client {
    token: String,
    base: String,
    agent: ureq::Agent,
}

impl Client {
    pub fn new(token: String) -> Self {
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(30)))
            .build()
            .into();
        Self {
            token,
            base: api_base(),
            agent,
        }
    }

    /// One call, retrying a 429 twice after its `retry-after`.
    pub fn request(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value> {
        let data = body.map(|b| py::dumps(b, None));
        let mut attempt = 0;
        loop {
            let (status, wait, raw) = self
                .send(method, path, data.as_deref())
                .map_err(|e| Error::api(format!("{method} {path}: {e}")))?;
            if status == 429 && attempt < RETRIES {
                attempt += 1;
                std::thread::sleep(wait);
                continue;
            }
            let payload: Value = serde_json::from_slice(&raw).unwrap_or(Value::Null);
            let payload = if payload.is_object() {
                payload
            } else {
                Value::Object(Default::default())
            };
            if status >= 400 {
                let detail = text(&payload["message"]);
                return Err(Error::api(
                    format!("{method} {path}: HTTP {status} {detail}")
                        .trim_end()
                        .to_string(),
                ));
            }
            return Ok(payload);
        }
    }

    fn send(
        &self,
        method: &str,
        path: &str,
        data: Option<&str>,
    ) -> std::result::Result<(u16, Duration, Vec<u8>), ureq::Error> {
        let request = ureq::http::Request::builder()
            .method(method)
            .uri(format!("{}{path}", self.base))
            .header("Authorization", format!("Bearer {}", self.token))
            .header("Notion-Version", NOTION_VERSION)
            .header("Content-Type", "application/json");
        let mut response = match data {
            Some(d) => self.agent.run(request.body(d.to_string())?)?,
            None => self.agent.run(request.body(())?)?,
        };
        let wait = response
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok())
            .map_or(1.0, |v| v.trim().parse::<f64>().unwrap_or(1.0));
        let wait = Duration::try_from_secs_f64(wait.max(0.0)).unwrap_or(Duration::from_secs(1));
        let raw = response.body_mut().read_to_vec()?;
        Ok((response.status().as_u16(), wait, raw))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn override_is_loopback_only() {
        assert!(is_loopback("http://127.0.0.1:8080"));
        assert!(is_loopback("http://localhost:1"));
        for other in [
            "http://localhost:1@evil.example",
            "http://127.0.0.1:1.evil.example",
            "http://localhost:",
            "http://localhost.evil.example:1",
            "https://api.example",
        ] {
            assert!(!is_loopback(other), "{other}");
        }
    }
}
