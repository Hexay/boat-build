mod common;

use boat_build::boat::Manifest;
use boat_build::cache::{self, Kind, cache_project, prune_candidates};
use common::*;

fn bb(project: &str, n: u8) -> String {
    format!("bb-{project}-{:016x}", n)
}

fn manifest(project: &str, final_name: &str, chain: &[&str]) -> Option<Manifest> {
    Some(Manifest {
        tool: "boat-build".into(),
        project: project.into(),
        snapshot: final_name.into(),
        chain: chain.iter().map(|s| s.to_string()).collect(),
    })
}

/// app: an old build (cp 1, final 2) and a new one (cp 1, cp 3, final 4) that tag `app` points at; plus an orphan
/// checkpoint 5 from a failed build, a project `web` with two finals, and an unrelated saved snapshot.
fn fixture() -> FakeBoat {
    let (c1, f2, c3, f4, c5) = (bb("app", 1), bb("app", 2), bb("app", 3), bb("app", 4), bb("app", 5));
    let boat = FakeBoat::default();
    boat.put(&c1, "2026-11-01T00:00:00Z", None);
    boat.put(&f2, "2026-11-02T00:00:00Z", manifest("app", &f2, &[&c1, &f2]));
    boat.put(&c3, "2026-11-03T00:00:00Z", None);
    boat.put(&f4, "2026-11-04T00:00:00Z", manifest("app", &f4, &[&c1, &c3, &f4]));
    boat.put("app", "2026-11-04T00:01:00Z", manifest("app", &f4, &[&c1, &c3, &f4]));
    boat.put(&c5, "2026-11-05T00:00:00Z", None);
    boat.put(&bb("web", 1), "2026-11-01T00:00:00Z", manifest("web", &bb("web", 1), &[&bb("web", 1)]));
    boat.put(&bb("web", 2), "2026-11-02T00:00:00Z", manifest("web", &bb("web", 2), &[&bb("web", 2)]));
    boat.put("my-golden-image", "2026-10-01T00:00:00Z", None);
    boat
}

fn names(v: &[&cache::Entry]) -> Vec<String> {
    let mut n: Vec<String> = v.iter().map(|e| e.saved.name.clone()).collect();
    n.sort();
    n
}

#[test]
fn entries_classify_and_link_tags() {
    let entries = cache::entries(&fixture()).unwrap();
    assert!(!entries.iter().any(|e| e.saved.name == "my-golden-image"), "not ours");
    let by = |n: &str| entries.iter().find(|e| e.saved.name == n).unwrap();
    assert_eq!(by("app").kind, Kind::Tag);
    assert_eq!(by(&bb("app", 4)).kind, Kind::Final);
    assert_eq!(by(&bb("app", 3)).kind, Kind::Checkpoint);
    assert_eq!(by(&bb("app", 3)).used_by, vec!["app"]);
    assert!(by(&bb("app", 5)).used_by.is_empty());
    assert_eq!(entries[0].saved.name, bb("app", 5), "newest first");
}

#[test]
fn prune_keeps_tag_chains_and_newest_finals() {
    let entries = cache::entries(&fixture()).unwrap();
    // keep=1: app's newest final (4) is the tag's anyway; old final 2 goes, its cp 1 stays (tag chain); orphan 5 goes.
    assert_eq!(names(&prune_candidates(&entries, 1, None)), vec![bb("app", 2), bb("app", 5), bb("web", 1)]);
    assert_eq!(names(&prune_candidates(&entries, 2, None)), vec![bb("app", 5)]);
    assert_eq!(names(&prune_candidates(&entries, 0, Some("web"))), vec![bb("web", 1), bb("web", 2)]);
}

#[test]
fn saves_in_progress_are_never_pruned() {
    let boat = fixture();
    boat.saved.lock().unwrap().insert(bb("app", 5), "saving".into());
    let entries = cache::entries(&boat).unwrap();
    assert!(!names(&prune_candidates(&entries, 1, None)).contains(&bb("app", 5)));
}

#[test]
fn cache_names_parse() {
    assert_eq!(cache_project("bb-my-app-0123456789abcdef").as_deref(), Some("my-app"));
    assert_eq!(cache_project("bb-app-short"), None);
    assert_eq!(cache_project("app"), None);
}
