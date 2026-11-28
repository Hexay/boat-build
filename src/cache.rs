//! The step cache. Checkpoints are saved snapshots named `bb-<project>-<key16>` (`plan::snapshot_name`), so boat's
//! own list is the index and teammates in an org share it. `ls` and `prune` read each result's manifest, whose
//! `chain` names the checkpoints it can be rebuilt from.

use crate::Result;
use crate::boat::{Boat, Manifest, Saved};
use crate::plan::Plan;
use std::collections::{BTreeMap, BTreeSet};

/// Names of this project's cache snapshots that are ready to start from.
pub fn ready(boat: &dyn Boat, project: &str) -> Result<BTreeSet<String>> {
    let saved = boat.list_saved(&format!("bb-{project}-"))?;
    Ok(saved.into_iter().filter(|s| s.status == "ready").map(|s| s.name).collect())
}

/// Position of the last step whose snapshot is ready; the build resumes after it. `None` starts from the base.
pub fn longest_prefix(plan: &Plan, ready: &BTreeSet<String>) -> Option<usize> {
    plan.steps.iter().rposition(|s| ready.contains(&s.snapshot))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A plain name (`-t`) whose snapshot carries a boat-build manifest.
    Tag,
    /// `bb-…` holding a finished build.
    Final,
    /// `bb-…` saved mid-build; it has no manifest yet.
    Checkpoint,
}

#[derive(Debug, Clone)]
pub struct Entry {
    pub saved: Saved,
    pub manifest: Option<Manifest>,
    pub kind: Kind,
    pub project: String,
    /// Tags whose chain includes this entry.
    pub used_by: Vec<String>,
}

/// boat-build's saved snapshots, newest first; other saved snapshots are left out. One manifest read per entry.
pub fn entries(boat: &dyn Boat) -> Result<Vec<Entry>> {
    let mut out = Vec::new();
    for saved in boat.list_saved("")? {
        let manifest = match (&saved.snapshot_id, saved.status.as_str()) {
            (Some(id), "ready") => boat.manifest(id)?.filter(|m| m.tool == "boat-build"),
            _ => None,
        };
        if let Some(e) = classify(saved, manifest) {
            out.push(e);
        }
    }
    let mut used: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for tag in out.iter().filter(|e| e.kind == Kind::Tag) {
        for name in tag.manifest.iter().flat_map(|m| &m.chain) {
            used.entry(name.clone()).or_default().push(tag.saved.name.clone());
        }
    }
    for e in &mut out {
        e.used_by = used.remove(&e.saved.name).unwrap_or_default();
    }
    out.sort_by(|a, b| b.saved.created_at.cmp(&a.saved.created_at));
    Ok(out)
}

fn classify(saved: Saved, manifest: Option<Manifest>) -> Option<Entry> {
    let (kind, project) = match (&manifest, cache_project(&saved.name)) {
        (Some(m), Some(p)) if m.snapshot == saved.name => (Kind::Final, p),
        (_, Some(p)) => (Kind::Checkpoint, p),
        (Some(m), None) => (Kind::Tag, m.project.clone()),
        (None, None) => return None,
    };
    Some(Entry { saved, manifest, kind, project, used_by: Vec::new() })
}

/// `bb-<project>-<key16>` -> `<project>`.
pub fn cache_project(name: &str) -> Option<String> {
    let rest = name.strip_prefix("bb-")?;
    let (project, key) = rest.rsplit_once('-')?;
    (key.len() == 16 && key.bytes().all(|b| b.is_ascii_hexdigit()) && !project.is_empty()).then(|| project.to_string())
}

/// Cache entries to delete: every `bb-` entry no tag needs and that is not among the `keep` newest finals of its
/// project (with their chains). Saves in progress are never touched. `entries` must be newest first.
pub fn prune_candidates<'a>(entries: &'a [Entry], keep: usize, project: Option<&str>) -> Vec<&'a Entry> {
    let mut needed: BTreeSet<&str> = BTreeSet::new();
    let mut finals_seen: BTreeMap<&str, usize> = BTreeMap::new();
    for e in entries {
        let keep_this = match e.kind {
            Kind::Tag => true,
            Kind::Final => {
                let n = finals_seen.entry(e.project.as_str()).or_default();
                *n += 1;
                *n <= keep
            }
            Kind::Checkpoint => false,
        };
        if keep_this {
            needed.insert(&e.saved.name);
            needed.extend(e.manifest.iter().flat_map(|m| m.chain.iter().map(String::as_str)));
        }
    }
    entries
        .iter()
        .filter(|e| e.kind != Kind::Tag && e.saved.status != "saving")
        .filter(|e| project.is_none_or(|p| e.project == p))
        .filter(|e| !needed.contains(e.saved.name.as_str()))
        .collect()
}
