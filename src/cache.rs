//! The step cache. Checkpoints are saved snapshots named `bb-<project>-<key16>` (`plan::snapshot_name`), so boat's
//! own list is the index and teammates in an org share it.

use crate::Result;
use crate::boat::Boat;
use crate::plan::Plan;
use std::collections::BTreeSet;

/// Names of this project's cache snapshots that are ready to start from.
pub fn ready(boat: &dyn Boat, project: &str) -> Result<BTreeSet<String>> {
    let saved = boat.list_saved(&format!("bb-{project}-"))?;
    Ok(saved.into_iter().filter(|s| s.status == "ready").map(|s| s.name).collect())
}

/// Position of the last step whose snapshot is ready; the build resumes after it. `None` starts from the base.
pub fn longest_prefix(plan: &Plan, ready: &BTreeSet<String>) -> Option<usize> {
    plan.steps.iter().rposition(|s| ready.contains(&s.snapshot))
}
