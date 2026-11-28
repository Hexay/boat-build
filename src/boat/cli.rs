use super::api::Api;
use super::{Allowance, Boat, BoxSpec, Manifest, Saved, Stream};
use crate::{Error, Result};
use serde_json::Value;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Drives the installed `boat` CLI (`$BOAT_BIN`, else `boat` on PATH). Output formats: docs/plan.md, spike S6.
pub struct CliBoat {
    bin: PathBuf,
    org: Option<String>,
    api: Api,
}

impl CliBoat {
    pub fn new(org: Option<String>) -> Result<Self> {
        let bin = std::env::var_os("BOAT_BIN").map(PathBuf::from).unwrap_or_else(|| "boat".into());
        Ok(CliBoat { bin, api: Api::discover(org.clone())?, org })
    }

    /// `boat <args> --no-update [--org X] [--json]`; the boat CLI must not self-update mid-build.
    fn cmd(&self, args: &[&str], json: bool) -> Command {
        let mut c = Command::new(&self.bin);
        c.args(args).arg("--no-update");
        if let Some(org) = &self.org {
            c.args(["--org", org]);
        }
        if json {
            c.arg("--json");
        }
        c
    }

    fn run_json(&self, args: &[&str]) -> Result<Vec<Value>> {
        let what = args.first().copied().unwrap_or("boat");
        let out = self.cmd(args, true).stdin(Stdio::null()).output().map_err(|e| self.spawn_error(e))?;
        let events: Vec<Value> =
            String::from_utf8_lossy(&out.stdout).lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
        if let Some(err) = events.iter().find(|e| e["event"] == "error") {
            return Err(event_error(what, err));
        }
        if !out.status.success() {
            return Err(Error::new(format!("boat {what} failed: {}", tail(&out.stderr))));
        }
        Ok(events)
    }

    fn spawn_error(&self, e: std::io::Error) -> Error {
        Error::new(format!("cannot run `{}` ({e}); install the boat CLI or set BOAT_BIN", self.bin.display()))
    }
}

const STOP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15 * 60);

fn event_error(what: &str, e: &Value) -> Error {
    let msg = e["error"].as_str().or(e["message"].as_str()).unwrap_or("unknown error");
    match e["code"].as_str() {
        Some(code) => Error::new(format!("boat {what}: {msg} ({code})")),
        None => Error::new(format!("boat {what}: {msg}")),
    }
}

/// The box id from `boat new`/`boat fork --wait` JSON events.
fn ready_id(events: &[Value], what: &str) -> Result<String> {
    let ready = events.iter().rev().find(|e| e["event"] == "ready").or(events.iter().find(|e| e["id"].is_string()));
    ready.and_then(|e| e["id"].as_str()).map(str::to_string).ok_or_else(|| Error::new(format!("{what}: no sandbox id")))
}

fn tail(bytes: &[u8]) -> String {
    let s = String::from_utf8_lossy(bytes);
    let lines: Vec<&str> = s.lines().filter(|l| !l.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(3)..].join(" | ")
}

impl Boat for CliBoat {
    fn is_trial(&self) -> Result<bool> {
        let events = self.run_json(&["limits"])?;
        Ok(events.iter().any(|e| e["accessTier"] == "trial"))
    }

    fn create(&self, spec: &BoxSpec) -> Result<String> {
        let ttl = spec.ttl_secs.to_string();
        let mut args = vec!["new", "--type", &spec.box_type, "--no-env", "--no-monitoring", "--ttl", &ttl];
        args.extend(["--name", &spec.name]);
        if let Some(from) = &spec.from {
            args.extend(["--from", from]);
        }
        ready_id(&self.run_json(&args)?, "boat new")
    }

    fn exec(&self, id: &str, command: &str, output: &mut dyn FnMut(Stream, &str)) -> Result<i32> {
        let mut c = Command::new(&self.bin);
        c.args(["exec", id, "--timeout", "0", "--no-update"]);
        if let Some(org) = &self.org {
            c.args(["--org", org]);
        }
        c.args(["--", command]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = c.spawn().map_err(|e| self.spawn_error(e))?;
        let mut stderr = child.stderr.take().expect("piped");
        let stderr_reader = std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = stderr.read_to_end(&mut buf);
            buf
        });
        let mut exit = None;
        for line in BufReader::new(child.stdout.take().expect("piped")).lines() {
            let line = line?;
            let Ok(ev) = serde_json::from_str::<Value>(&line) else { continue };
            match ev["type"].as_str() {
                Some("stdout") => output(Stream::Stdout, ev["data"].as_str().unwrap_or("")),
                Some("stderr") => output(Stream::Stderr, ev["data"].as_str().unwrap_or("")),
                Some("exit") => exit = ev["exitCode"].as_i64(),
                _ if ev["event"] == "error" => return Err(event_error("exec", &ev)),
                _ => {}
            }
        }
        let status = child.wait()?;
        let stderr = stderr_reader.join().unwrap_or_default();
        match exit {
            Some(code) => Ok(code as i32),
            None if status.code() == Some(130) => Err(Error::new("interrupted")),
            None => Err(Error::new(format!("boat exec ended without an exit code: {}", tail(&stderr)))),
        }
    }

    fn upload(&self, id: &str, local: &Path, remote: &str) -> Result<()> {
        let local = local.to_str().ok_or_else(|| Error::new("non-UTF-8 temp path"))?;
        let out = self.cmd(&["scp", local, &format!("{id}:{remote}")], false).stdin(Stdio::null()).output();
        let out = out.map_err(|e| self.spawn_error(e))?;
        if !out.status.success() {
            return Err(Error::new(format!("boat scp failed: {}", tail(&out.stderr))));
        }
        Ok(())
    }

    fn extend(&self, id: &str, ttl_secs: u64) -> Result<()> {
        self.run_json(&["extend", id, "--ttl", &ttl_secs.to_string()]).map(drop)
    }

    /// `boat stop` answers while the stop is `pending` (spike S8: ~8 s on `small`); a save before `completed`
    /// would race the stop's own snapshot, so poll the operation.
    fn stop(&self, id: &str) -> Result<()> {
        let events = self.run_json(&["stop", id])?;
        let last = events.last().cloned().unwrap_or_default();
        let op = &last["operation"];
        let Some(stop_id) = op["id"].as_str() else {
            return Err(Error::new(format!("boat stop {id}: no operation id")));
        };
        let deadline = std::time::Instant::now() + STOP_TIMEOUT;
        let mut status = op["status"].as_str().unwrap_or("pending").to_string();
        loop {
            match status.as_str() {
                "completed" => return Ok(()),
                "pending" | "failing" if std::time::Instant::now() < deadline => {}
                "pending" | "failing" => {
                    return Err(Error::new(format!("boat stop {id}: still {status} after 15 min")));
                }
                s => return Err(Error::new(format!("boat stop {id}: the stop ended as {s}"))),
            }
            std::thread::sleep(std::time::Duration::from_secs(2));
            let events = self.run_json(&["stop", id, "--status", stop_id])?;
            let last = events.last().cloned().unwrap_or_default();
            status = last["stop"]["status"].as_str().unwrap_or("pending").to_string();
        }
    }

    fn fork(&self, id: &str, spec: &BoxSpec) -> Result<String> {
        let ttl = spec.ttl_secs.to_string();
        let args = ["fork", id, "--wait", "--no-env", "--no-monitoring", "--ttl", &ttl];
        ready_id(&self.run_json(&args)?, "boat fork")
    }

    /// Through the API: `boat snapshot` waits until the save is ready (about two minutes).
    fn save(&self, id: &str, name: &str) -> Result<()> {
        self.api.save(id, name)
    }

    fn delete(&self, id: &str) -> Result<()> {
        self.run_json(&["delete", id, "--yes"]).map(drop)
    }

    fn rename(&self, id: &str, name: &str) -> Result<()> {
        self.run_json(&["rename", id, name]).map(drop)
    }

    fn stale_boxes(&self, prefix: &str, before: &str) -> Result<Vec<String>> {
        self.api.stale_boxes(prefix, before)
    }

    fn list_saved(&self, prefix: &str) -> Result<Vec<Saved>> {
        self.api.list_saved(prefix)
    }

    fn get_saved(&self, name: &str) -> Result<Option<Saved>> {
        self.api.get_saved(name)
    }

    fn delete_saved(&self, name: &str) -> Result<bool> {
        self.api.delete_saved(name)
    }

    fn allowance(&self) -> Result<Option<Allowance>> {
        self.api.allowance()
    }

    fn manifest(&self, snapshot_id: &str) -> Result<Option<Manifest>> {
        self.api.manifest(snapshot_id)
    }
}
