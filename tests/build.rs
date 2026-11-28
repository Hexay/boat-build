mod common;

use common::*;

#[test]
fn full_build_runs_steps_then_stops_saves_and_deletes() {
    let boat = FakeBoat::default();
    let out = run(&boat, DF, &opts(true)).unwrap();
    let fin = names(DF).pop().unwrap();
    assert_eq!(
        boat.calls(),
        vec![
            "is_trial".to_string(),
            "list bb-demo-".into(),
            "create small from=None".into(),
            "exec mkdir -p /tmp".into(),
            "exec mkdir -p '/".into(),
            "upload /tmp/boat-build/copy-2.tar".into(),
            "exec tar -xf".into(),
            "exec run-".into(),
            "exec boat-build/env.sh".into(),
            "exec other".into(),
            "stop".into(),
            format!("save {fin}"),
            "save demo".into(),
            "delete bx_fake".into(),
        ]
    );
    assert_eq!(out.saved, vec![fin, "demo".to_string()]);
    let mut entries = boat.tar_entries.lock().unwrap().clone();
    entries.sort();
    assert_eq!(entries, vec![("srv/app/lib/x.c".into(), "user".into()), ("srv/app/main.c".into(), "user".into())]);
}

#[test]
fn failing_run_reports_the_line_and_still_deletes_the_box() {
    let boat = FakeBoat { fail_exec_containing: Some("run-3"), ..Default::default() };
    let err = run(&boat, DF, &opts(true)).unwrap_err().to_string();
    assert!(err.contains("line 4") && err.contains("exited with 1"), "{err}");
    let calls = boat.calls();
    assert_eq!(calls.last().unwrap(), "delete bx_fake");
    assert!(!calls.iter().any(|c| c.starts_with("save") || c == "stop"));
}

#[test]
fn trial_accounts_are_refused_before_any_box_exists() {
    let boat = FakeBoat { trial: true, ..Default::default() };
    let err = run(&boat, DF, &opts(true)).unwrap_err().to_string();
    assert!(err.contains("free trial") && err.contains("--no-save"));
    assert_eq!(boat.calls(), vec!["is_trial"]);
}

#[test]
fn no_save_skips_the_trial_check_and_saving() {
    let boat = FakeBoat { trial: true, ..Default::default() };
    let out = run(&boat, DF, &opts(false)).unwrap();
    let calls = boat.calls();
    assert!(out.saved.is_empty());
    assert!(!calls.iter().any(|c| c == "is_trial" || c == "stop" || c.starts_with("save")));
    assert_eq!(calls.last().unwrap(), "delete bx_fake");
}

#[test]
fn keep_box_and_snapshot_bases() {
    let boat = FakeBoat::default();
    let mut o = opts(false);
    o.keep_box = true;
    let out = run(&boat, "FROM boat:base\nRUN true\n", &o).unwrap();
    assert_eq!(out.kept_box.as_deref(), Some("bx_fake"));
    let calls = boat.calls();
    assert_eq!(calls[1], "create small from=Some(\"base\")");
    assert!(!calls.iter().any(|c| c.starts_with("delete")));
}

#[test]
fn a_failed_save_fails_the_build() {
    let fin = names(DF).pop().unwrap();
    let boat = FakeBoat { fail_save: Some(fin.clone()), ..Default::default() };
    let err = run(&boat, DF, &opts(true)).unwrap_err().to_string();
    assert!(err.contains(&format!("saving {fin} failed: disk full")), "{err}");
    assert_eq!(boat.calls().last().unwrap(), "delete bx_fake");
}
