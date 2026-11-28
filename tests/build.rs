use boat_build::boat::{Boat, BoxSpec, Stream};
use boat_build::build::{BuildOptions, Outcome, build};
use boat_build::context::Context;
use boat_build::plan::{Options, Plan, plan};
use boat_build::{Result, dockerfile};
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

#[derive(Default)]
struct FakeBoat {
    trial: bool,
    fail_exec_containing: Option<&'static str>,
    calls: Mutex<Vec<String>>,
    /// (path, owner) of every entry of every uploaded tar.
    tar_entries: Mutex<Vec<(String, String)>>,
}

impl FakeBoat {
    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
    fn log(&self, s: String) {
        self.calls.lock().unwrap().push(s);
    }
}

impl Boat for FakeBoat {
    fn is_trial(&self) -> Result<bool> {
        self.log("is_trial".into());
        Ok(self.trial)
    }
    fn create(&self, spec: &BoxSpec) -> Result<String> {
        self.log(format!("create {} from={:?}", spec.box_type, spec.from));
        Ok("bx_fake".into())
    }
    fn exec(&self, _id: &str, command: &str, output: &mut dyn FnMut(Stream, &str)) -> Result<i32> {
        let kind = ["boat-build/env.sh", "run-", "tar -xf", "mkdir -p '/", "mkdir -p /tmp"]
            .iter()
            .find(|k| command.contains(**k))
            .copied()
            .unwrap_or("other");
        self.log(format!("exec {kind}"));
        output(Stream::Stdout, "ok\n");
        let fail = self.fail_exec_containing.is_some_and(|f| command.contains(f));
        Ok(if fail { 1 } else { 0 })
    }
    fn upload(&self, _id: &str, local: &Path, remote: &str) -> Result<()> {
        self.log(format!("upload {remote}"));
        let mut ar = tar::Archive::new(std::fs::File::open(local)?);
        for e in ar.entries()? {
            let e = e?;
            let owner = e.header().username().ok().flatten().unwrap_or("?").to_string();
            self.tar_entries.lock().unwrap().push((e.path()?.display().to_string(), owner));
        }
        Ok(())
    }
    fn extend(&self, _id: &str, _ttl: u64) -> Result<()> {
        self.log("extend".into());
        Ok(())
    }
    fn stop(&self, _id: &str) -> Result<()> {
        self.log("stop".into());
        Ok(())
    }
    fn save(&self, _id: &str, name: &str) -> Result<()> {
        self.log(format!("save {name}"));
        Ok(())
    }
    fn delete(&self, id: &str) -> Result<()> {
        self.log(format!("delete {id}"));
        Ok(())
    }
}

const DF: &str = "FROM boat\nWORKDIR /srv/app\nCOPY --chown=user:user src/ ./\nRUN make\nCMD [\"./app\"]\n";

fn fixture(df: &str) -> (tempfile::TempDir, Plan) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("src/lib")).unwrap();
    std::fs::write(dir.path().join("src/main.c"), "int main(){}").unwrap();
    std::fs::write(dir.path().join("src/lib/x.c"), "").unwrap();
    let ctx = Context::open(dir.path()).unwrap();
    let p = plan(&dockerfile::parse(df).unwrap(), &ctx, &Options { project: "demo".into(), ..Default::default() }).unwrap();
    (dir, p)
}

fn opts(save: bool) -> BuildOptions {
    BuildOptions {
        box_type: "small".into(),
        ttl_secs: 7200,
        keepalive: Duration::from_secs(3600),
        save,
        keep_box: false,
        tag: Some("demo".into()),
        version: "test".into(),
    }
}

fn run(boat: &FakeBoat, df: &str, o: &BuildOptions) -> Result<Outcome> {
    let (dir, p) = fixture(df);
    build(&p, &Context::open(dir.path()).unwrap(), boat, o, &mut |_| {})
}

#[test]
fn full_build_runs_steps_then_stops_saves_and_deletes() {
    let boat = FakeBoat::default();
    let out = run(&boat, DF, &opts(true)).unwrap();
    let (_, p) = fixture(DF);
    let fin = p.final_snapshot().to_string();
    assert_eq!(
        boat.calls(),
        vec![
            "is_trial".to_string(),
            "create small from=None".into(),
            "exec mkdir -p /tmp".into(),
            "exec mkdir -p '/".into(),
            "upload /tmp/boat-build/copy-2.tar".into(),
            "exec tar -xf".into(),
            "exec run-".into(),
            "exec boat-build/env.sh".into(),
            "stop".into(),
            format!("save {fin}"),
            "save demo".into(),
            "delete bx_fake".into(),
        ]
    );
    assert_eq!(out.saved, vec![fin, "demo".to_string()]);
    let mut entries = boat.tar_entries.lock().unwrap().clone();
    entries.sort();
    assert_eq!(
        entries,
        vec![("srv/app/lib/x.c".into(), "user".into()), ("srv/app/main.c".into(), "user".into())]
    );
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
    assert_eq!(calls[0], "create small from=Some(\"base\")");
    assert!(!calls.iter().any(|c| c.starts_with("delete")));
}
