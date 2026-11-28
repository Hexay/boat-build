mod common;

use boat_build::build::{REAP_PREFIX, reap};
use common::*;
use std::time::Duration;

const CP: &str =
    "FROM boat\nWORKDIR /srv/app\nCOPY src/ ./\nRUN make\n# boat: checkpoint\nRUN make test\nCMD [\"./app\"]\n";

fn no_wait() -> boat_build::build::BuildOptions {
    let mut o = opts(true);
    o.wait = false;
    o
}

#[test]
fn hands_off_every_box_renamed_and_deletes_none() {
    let n = names(CP);
    let boat = FakeBoat::default();
    let out = run(&boat, CP, &no_wait()).unwrap();
    let calls = boat.calls();
    assert_eq!(out.handed_off, ["bx_fake", "bx_fork1"]);
    assert_eq!(out.saved, vec![n[3].clone(), n[5].clone(), "demo".into()]);
    let renames: Vec<_> = calls.iter().filter(|c| c.starts_with("rename ")).cloned().collect();
    let name = format!("{REAP_PREFIX}demo");
    assert_eq!(renames, [format!("rename bx_fake {name}"), format!("rename bx_fork1 {name}")]);
    assert!(!calls.iter().any(|c| c.starts_with("delete ")), "the helper deletes them: {calls:?}");
}

#[test]
fn a_failed_build_still_waits_and_cleans_up() {
    let boat = FakeBoat { fail_exec_containing: Some("run-4"), ..Default::default() };
    run(&boat, CP, &no_wait()).unwrap_err();
    let calls = boat.calls();
    assert!(!calls.iter().any(|c| c.starts_with("rename ")));
    assert!(calls.iter().any(|c| c == "delete bx_fake") && calls.iter().any(|c| c == "delete bx_fork1"));
}

#[test]
fn reap_deletes_the_boxes_even_when_a_save_failed() {
    let boat = FakeBoat::default();
    boat.saved.lock().unwrap().extend([("a".into(), "ready".into()), ("b".into(), "failed".into())]);
    let boxes = ["bx_1".to_string(), "bx_2".into()];
    let err = reap(&boat, &boxes, &["a".into(), "b".into()], Duration::ZERO).unwrap_err();
    assert!(err.to_string().contains("saving b failed"), "{err}");
    assert_eq!(boat.calls(), ["delete bx_1", "delete bx_2"]);
}
