mod common;

use common::*;
use std::time::Duration;

/// Steps: 0 FROM, 1 WORKDIR, 2 COPY, 3 RUN (forced checkpoint), 4 RUN, 5 CMD (final).
const CP: &str =
    "FROM boat\nWORKDIR /srv/app\nCOPY src/ ./\nRUN make\n# boat: checkpoint\nRUN make test\nCMD [\"./app\"]\n";

fn after<'a>(calls: &'a [String], prefix: &str) -> &'a [String] {
    let i = calls.iter().position(|c| c.starts_with(prefix)).unwrap_or_else(|| panic!("no `{prefix}` in {calls:?}"));
    &calls[i..]
}

#[test]
fn forced_checkpoint_saves_the_stopped_box_and_builds_on_a_fork() {
    let n = names(CP);
    let boat = FakeBoat::default();
    let out = run(&boat, CP, &opts(true)).unwrap();
    let calls = boat.calls();
    assert_eq!(
        after(&calls, "exec run-")[..6],
        [
            "exec run-".to_string(),
            "exec other".into(),
            "stop".into(),
            format!("save {}", n[3]),
            "fork bx_fake".into(),
            "exec mkdir -p /tmp".into()
        ]
    );
    let boxes = boat.exec_boxes.lock().unwrap();
    let scrub = boat.commands.lock().unwrap().iter().position(|c| c.contains(".ascii/processes")).unwrap();
    assert!(boxes[scrub + 1..].iter().all(|b| b == "bx_fork1"), "the saving box must not change: {boxes:?}");
    assert_eq!(out.saved, vec![n[3].clone(), n[5].clone(), "demo".into()]);
    let deletes: Vec<_> = calls.iter().filter(|c| c.starts_with("delete ")).collect();
    assert_eq!(deletes, ["delete bx_fake", "delete bx_fork1"], "both boxes go, after the saves");
    assert!(calls.iter().rposition(|c| c.starts_with("save ")) < calls.iter().position(|c| c == "delete bx_fake"));
}

#[test]
fn slow_steps_checkpoint_and_no_save_never_does() {
    let n = names(DF);
    let mut o = opts(true);
    o.checkpoint_after = Duration::ZERO;
    let boat = FakeBoat::default();
    let out = run(&boat, DF, &o).unwrap();
    // COPY (2) and RUN (3) are slow at a zero threshold; WORKDIR and the final CMD are not candidates.
    assert_eq!(out.saved, vec![n[2].clone(), n[3].clone(), n[4].clone(), "demo".into()]);

    o.save = false;
    let boat = FakeBoat::default();
    run(&boat, DF, &o).unwrap();
    assert!(!boat.calls().iter().any(|c| c == "stop" || c.starts_with("fork")));
}

#[test]
fn rebuild_starts_after_the_longest_ready_prefix() {
    let n = names(CP);
    let boat = FakeBoat::with_saved(&[&n[1], &n[3]]);
    let out = run(&boat, CP, &opts(true)).unwrap();
    let calls = boat.calls();
    assert_eq!(calls[2], format!("create small from=Some({:?})", n[3]));
    assert!(!calls.iter().any(|c| c.starts_with("upload")), "the COPY was cached: {calls:?}");
    assert_eq!(calls.iter().filter(|c| *c == "exec run-").count(), 1);
    assert_eq!(out.cached_steps, 3);
    assert_eq!(out.saved, vec![n[5].clone(), "demo".into()]);
}

#[test]
fn saving_and_failed_entries_are_not_cache_hits() {
    let n = names(CP);
    let boat = FakeBoat::with_saved(&[&n[1]]);
    boat.saved.lock().unwrap().insert(n[3].clone(), "saving".into());
    boat.saved.lock().unwrap().insert(n[5].clone(), "failed".into());
    run(&boat, CP, &opts(true)).unwrap();
    assert_eq!(boat.calls()[2], format!("create small from=Some({:?})", n[1]));
}

#[test]
fn fully_cached_without_a_tag_needs_no_box() {
    let n = names(DF);
    let boat = FakeBoat::with_saved(&[n.last().unwrap()]);
    let mut o = opts(true);
    o.tag = None;
    let out = run(&boat, DF, &o).unwrap();
    assert!(out.up_to_date);
    assert_eq!(boat.calls(), vec!["is_trial", "list bb-demo-"]);
}

#[test]
fn fully_cached_and_the_tag_already_holds_it_needs_no_box() {
    let fin = names(DF).pop().unwrap();
    let boat = FakeBoat::with_saved(&[&fin]);
    let m = boat_build::boat::Manifest { tool: "boat-build".into(), snapshot: fin.clone(), ..Default::default() };
    boat.put("demo", "2026-11-28T00:00:00Z", Some(m));
    let out = run(&boat, DF, &opts(true)).unwrap();
    assert!(out.up_to_date);
    assert_eq!(boat.calls(), vec!["is_trial", "list bb-demo-"]);
}

#[test]
fn fully_cached_with_a_tag_only_saves_the_tag() {
    let fin = names(DF).pop().unwrap();
    let boat = FakeBoat::with_saved(&[&fin]);
    let out = run(&boat, DF, &opts(true)).unwrap();
    assert_eq!(
        boat.calls(),
        vec![
            "is_trial".to_string(),
            "list bb-demo-".into(),
            format!("create small from=Some({fin:?})"),
            "exec other".into(),
            "stop".into(),
            "save demo".into(),
            "delete bx_fake".into(),
        ]
    );
    assert!(boat.commands.lock().unwrap()[0].contains(".ascii/processes"), "exec logs are scrubbed before a save");
    assert_eq!(out.saved, vec!["demo".to_string()]);
}

#[test]
fn no_cache_skips_the_lookup_and_replaces_names() {
    let n = names(DF);
    let boat = FakeBoat::with_saved(&[n.last().unwrap()]);
    let mut o = opts(true);
    o.use_cache = false;
    let out = run(&boat, DF, &o).unwrap();
    assert!(!boat.calls().iter().any(|c| c.starts_with("list")));
    assert_eq!(boat.calls()[1], "create small from=None");
    assert_eq!(out.saved[0], *n.last().unwrap());
}

#[test]
fn a_failure_after_a_checkpoint_keeps_the_checkpoint() {
    let n = names(CP);
    let boat = FakeBoat { fail_exec_containing: Some("run-4"), ..Default::default() };
    assert!(run(&boat, CP, &opts(true)).is_err());
    assert_eq!(boat.saved.lock().unwrap().get(&n[3]).map(String::as_str), Some("ready"));
    assert!(boat.calls().ends_with(&["delete bx_fake".into(), "delete bx_fork1".into()]));
}
