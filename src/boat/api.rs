//! The saved-snapshot endpoints the boat CLI lacks (`GET /api/v1/saved-snapshots[/{name}]`).

use super::Saved;
use crate::{Error, Result};
use serde_json::Value;
use std::time::Duration;

pub struct Api {
    base: String,
    token: String,
    org: Option<String>,
    agent: ureq::Agent,
}

impl Api {
    /// `BOAT_API_KEY` (+ optional `BOAT_API_URL`), else the CLI login in `~/.config/ascii/boat/config.json`.
    pub fn discover(org: Option<String>) -> Result<Api> {
        let (url, token) = match std::env::var("BOAT_API_KEY") {
            Ok(key) if !key.is_empty() => (std::env::var("BOAT_API_URL").unwrap_or_else(|_| "https://boat.dev".into()), key),
            _ => cli_login()?,
        };
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(30)))
            .http_status_as_error(false)
            .build()
            .into();
        Ok(Api { base: format!("{}/api/v1", url.trim_end_matches('/')), token, org, agent })
    }

    pub fn list_saved(&self, prefix: &str) -> Result<Vec<Saved>> {
        let v = self.get(&format!("/saved-snapshots?namePrefix={prefix}"))?.unwrap_or_default();
        serde_json::from_value(v["snapshots"].clone()).map_err(|e| Error::new(format!("saved-snapshot list: {e}")))
    }

    pub fn get_saved(&self, name: &str) -> Result<Option<Saved>> {
        let Some(v) = self.get(&format!("/saved-snapshots/{name}"))? else { return Ok(None) };
        serde_json::from_value(v["snapshot"].clone()).map(Some).map_err(|e| Error::new(format!("saved snapshot {name}: {e}")))
    }

    /// `Ok(None)` on 404.
    fn get(&self, path: &str) -> Result<Option<Value>> {
        let mut req = self.agent.get(format!("{}{path}", self.base)).header("Authorization", format!("Bearer {}", self.token));
        if let Some(org) = &self.org {
            req = req.header("X-Boat-Org", org);
        }
        let mut resp = req.call().map_err(|e| Error::new(format!("boat API {path}: {e}")))?;
        let status = resp.status().as_u16();
        let body = resp.body_mut().read_to_string().map_err(|e| Error::new(format!("boat API {path}: {e}")))?;
        if status == 404 {
            return Ok(None);
        }
        let v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
        if !(200..300).contains(&status) {
            let msg = v["error"]["message"].as_str().or(v["message"].as_str()).unwrap_or("request failed");
            let code = v["error"]["code"].as_str().or(v["code"].as_str()).unwrap_or("");
            return Err(Error::new(format!("boat API {path}: {status} {msg} {code}").trim_end().to_string()));
        }
        Ok(Some(v))
    }
}

fn cli_login() -> Result<(String, String)> {
    let home = std::env::var_os("HOME").ok_or_else(|| Error::new("HOME is not set"))?;
    let path = std::path::Path::new(&home).join(".config/ascii/boat/config.json");
    let not_logged_in = || Error::new("not logged in to boat: run `boat login`, or set BOAT_API_KEY");
    let raw = std::fs::read_to_string(&path).map_err(|_| not_logged_in())?;
    let v: Value = serde_json::from_str(&raw).map_err(|_| not_logged_in())?;
    match (v["api_url"].as_str(), v["token"].as_str()) {
        (Some(url), Some(token)) if !token.is_empty() => Ok((url.to_string(), token.to_string())),
        _ => Err(not_logged_in()),
    }
}
