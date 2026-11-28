//! The boat operations a build needs. `cli::CliBoat` drives the real `boat` CLI; tests use a fake.

pub mod cli;

use crate::Result;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoxSpec {
    pub name: String,
    pub box_type: String,
    pub ttl_secs: u64,
    /// Saved snapshot to start from (`FROM boat:<name>`, or a cache checkpoint from M3).
    pub from: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stream {
    Stdout,
    Stderr,
}

pub trait Boat: Sync {
    fn is_trial(&self) -> Result<bool>;
    /// Always without the creator's environment and with monitoring off (see docs/plan.md).
    fn create(&self, spec: &BoxSpec) -> Result<String>;
    /// Runs `command` to completion, streaming output; returns the exit code.
    fn exec(&self, id: &str, command: &str, output: &mut dyn FnMut(Stream, &str)) -> Result<i32>;
    fn upload(&self, id: &str, local: &Path, remote: &str) -> Result<()>;
    /// Sets the time left before auto-stop to `ttl_secs` from now.
    fn extend(&self, id: &str, ttl_secs: u64) -> Result<()>;
    fn stop(&self, id: &str) -> Result<()>;
    fn save(&self, id: &str, name: &str) -> Result<()>;
    fn delete(&self, id: &str) -> Result<()>;
}
