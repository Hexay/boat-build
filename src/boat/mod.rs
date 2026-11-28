//! The boat operations a build needs. `cli::CliBoat` drives the real `boat` CLI; tests use a fake.

pub mod api;
pub mod cli;

use crate::Result;
use serde::Deserialize;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoxSpec {
    pub name: String,
    pub box_type: String,
    pub ttl_secs: u64,
    /// Saved snapshot to start from: `FROM boat:<name>`, or a cache checkpoint.
    pub from: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stream {
    Stdout,
    Stderr,
}

/// A saved snapshot as the API lists it (`SavedSnapshot` in boat's OpenAPI).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Saved {
    pub name: String,
    /// `saving`, `ready` or `failed`.
    pub status: String,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default, rename = "snapshotId")]
    pub snapshot_id: Option<String>,
    #[serde(default, rename = "createdAt")]
    pub created_at: Option<String>,
    #[serde(default, rename = "sizeBytes")]
    pub size_bytes: Option<u64>,
}

/// `/etc/boat-build/manifest.json` in a final snapshot (written by `step::finalize`). Checkpoints have none.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Manifest {
    #[serde(default)]
    pub tool: String,
    #[serde(default)]
    pub project: String,
    /// The cache name of the build's final step.
    #[serde(default)]
    pub snapshot: String,
    /// Every step's cache name, FROM to final: the checkpoints this result can be rebuilt from.
    #[serde(default)]
    pub chain: Vec<String>,
}

/// The wallet's saved-snapshot allowance (`SavedSnapshotAllowance`).
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Allowance {
    #[serde(default)]
    pub included: u64,
    #[serde(default)]
    pub used: u64,
    #[serde(default)]
    pub extra: u64,
    #[serde(default)]
    pub extra_daily_dollars: f64,
    #[serde(default)]
    pub price_per_extra_daily_dollars: f64,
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
    /// Returns once the stop has completed, so its snapshot holds every write.
    fn stop(&self, id: &str) -> Result<()>;
    /// A new running box from `id`'s latest snapshot (a stopped box's stop snapshot), set up like `create`.
    /// Counts as one start against boat's rate limit.
    fn fork(&self, id: &str, spec: &BoxSpec) -> Result<String>;
    /// Starts saving `name` and returns at once; it is usable once `get_saved` reports `ready`. Reusing a name
    /// replaces it. Boat captures late, so `id` must not change until then (docs/plan.md, S10).
    fn save(&self, id: &str, name: &str) -> Result<()>;
    fn delete(&self, id: &str) -> Result<()>;
    fn rename(&self, id: &str, name: &str) -> Result<()>;
    /// Ids of stopped boxes whose name starts with `prefix` and that stopped before `before` (ISO 8601).
    fn stale_boxes(&self, prefix: &str, before: &str) -> Result<Vec<String>>;
    fn list_saved(&self, prefix: &str) -> Result<Vec<Saved>>;
    fn get_saved(&self, name: &str) -> Result<Option<Saved>>;
    /// `Ok(false)` when a save under that name is still running.
    fn delete_saved(&self, name: &str) -> Result<bool>;
    fn allowance(&self) -> Result<Option<Allowance>>;
    /// The boat-build manifest inside a snapshot, read without a machine; `None` if absent.
    fn manifest(&self, snapshot_id: &str) -> Result<Option<Manifest>>;
}
