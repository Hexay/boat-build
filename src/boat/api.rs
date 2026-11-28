//! The endpoints the boat CLI lacks: saved-snapshot list/get/delete, and reading a file out of a snapshot.

use super::{Allowance, Manifest, Saved};
use crate::{Error, Result};
use serde_json::Value;
use std::time::Duration;

/// Where a snapshot's file API puts `/etc/boat-build/manifest.json` (spike S7: system paths sit under `__system__/`).
const MANIFEST_PATH: &str = "__system__/etc/boat-build/manifest.json";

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
            Ok(key) if !key.is_empty() => {
                (std::env::var("BOAT_API_URL").unwrap_or_else(|_| "https://boat.dev".into()), key)
            }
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
        let v = self.json("GET", &format!("/saved-snapshots?namePrefix={prefix}"))?.unwrap_or_default();
        serde_json::from_value(v["snapshots"].clone()).map_err(|e| Error::new(format!("saved-snapshot list: {e}")))
    }

    pub fn allowance(&self) -> Result<Option<Allowance>> {
        let v = self.json("GET", "/saved-snapshots?name=-")?.unwrap_or_default();
        Ok(serde_json::from_value(v["allowance"].clone()).ok())
    }

    pub fn get_saved(&self, name: &str) -> Result<Option<Saved>> {
        let Some(v) = self.json("GET", &format!("/saved-snapshots/{name}"))? else { return Ok(None) };
        serde_json::from_value(v["snapshot"].clone())
            .map(Some)
            .map_err(|e| Error::new(format!("saved snapshot {name}: {e}")))
    }

    pub fn stale_boxes(&self, prefix: &str, before: &str) -> Result<Vec<String>> {
        let path = format!("/sandboxes?namePrefix={prefix}&state=archived&stoppedBefore={before}&limit=200");
        let v = self.json("GET", &path)?.unwrap_or_default();
        let ids = v["sandboxes"].as_array().map(Vec::as_slice).unwrap_or_default();
        Ok(ids.iter().filter_map(|s| s["id"].as_str().map(str::to_string)).collect())
    }

    /// Answers 202 once the save is accepted; see `Boat::save`.
    pub fn save(&self, sandbox_id: &str, name: &str) -> Result<()> {
        let body = serde_json::json!({ "sandboxId": sandbox_id, "name": name }).to_string();
        let (status, resp) = self.call_with("POST", "/saved-snapshots", Some(&body))?;
        check(status, &resp, name).map(drop)
    }

    pub fn delete_saved(&self, name: &str) -> Result<bool> {
        match self.call("DELETE", &format!("/saved-snapshots/{name}"))? {
            (409, _) => Ok(false),
            (s, body) => check(s, &body, name).map(|_| true),
        }
    }

    pub fn manifest(&self, snapshot_id: &str) -> Result<Option<Manifest>> {
        let path = format!("/snapshots/{snapshot_id}/files?path={MANIFEST_PATH}");
        match self.call("GET", &path)? {
            (404, _) => Ok(None),
            (s, body) => {
                check(s, &body, &path)?;
                Ok(serde_json::from_str(&body).ok())
            }
        }
    }

    /// `Ok(None)` on 404.
    fn json(&self, method: &str, path: &str) -> Result<Option<Value>> {
        match self.call(method, path)? {
            (404, _) => Ok(None),
            (s, body) => check(s, &body, path).map(Some),
        }
    }

    fn call(&self, method: &str, path: &str) -> Result<(u16, String)> {
        self.call_with(method, path, None)
    }

    fn call_with(&self, method: &str, path: &str, body: Option<&str>) -> Result<(u16, String)> {
        let url = format!("{}{path}", self.base);
        let auth = format!("Bearer {}", self.token);
        let fail = |e: ureq::Error| Error::new(format!("boat API {path}: {e}"));
        let mut resp = match (method, body) {
            ("POST", Some(b)) => self
                .with_org(self.agent.post(&url).header("Authorization", &auth))
                .header("Content-Type", "application/json")
                .send(b),
            ("DELETE", _) => self.with_org(self.agent.delete(&url).header("Authorization", &auth)).call(),
            _ => self.with_org(self.agent.get(&url).header("Authorization", &auth)).call(),
        }
        .map_err(fail)?;
        let status = resp.status().as_u16();
        Ok((status, resp.body_mut().read_to_string().map_err(fail)?))
    }

    fn with_org<B>(&self, req: ureq::RequestBuilder<B>) -> ureq::RequestBuilder<B> {
        match &self.org {
            Some(org) => req.header("X-Boat-Org", org),
            None => req,
        }
    }
}

/// A 2xx body as JSON, else boat's error envelope as an error.
fn check(status: u16, body: &str, what: &str) -> Result<Value> {
    let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    if (200..300).contains(&status) {
        return Ok(v);
    }
    let msg = v["error"]["message"].as_str().or(v["message"].as_str()).unwrap_or("request failed");
    let code = v["error"]["code"].as_str().or(v["code"].as_str()).unwrap_or("");
    Err(Error::new(format!("boat API {what}: {status} {msg} {code}").trim_end().to_string()))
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
