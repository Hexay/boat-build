#![allow(dead_code)]

use boat_build::boat::{Allowance, Boat, BoxSpec, Manifest, Saved, Stream};
use boat_build::build::{BuildOptions, Outcome, build};
use boat_build::context::Context;
use boat_build::plan::{Options, Plan, plan};
use boat_build::{Result, dockerfile};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

/// Records every call. Saves are ready at once unless named in `fail_save`.
#[derive(Default)]
pub struct FakeBoat {
    pub trial: bool,
    pub fail_exec_containing: Option<&'static str>,
    pub fail_save: Option<String>,
    pub calls: Mutex<Vec<String>>,
    /// Saved snapshot name -> status.
    pub saved: Mutex<BTreeMap<String, String>>,
    /// (path, owner) of every entry of every uploaded tar.
    pub tar_entries: Mutex<Vec<(String, String)>>,
    /// (remote path, content) of every non-tar upload.
    pub uploads: Mutex<Vec<(String, Vec<u8>)>>,
    /// Every exec command, verbatim, and the box it ran on.
    pub commands: Mutex<Vec<String>>,
    pub exec_boxes: Mutex<Vec<String>>,
    /// Saved snapshot name -> createdAt, and -> manifest.
    pub created: Mutex<BTreeMap<String, String>>,
    pub manifests: Mutex<BTreeMap<String, Manifest>>,
}

impl FakeBoat {
    pub fn with_saved(names: &[&str]) -> Self {
        let fake = FakeBoat::default();
        fake.saved.lock().unwrap().extend(names.iter().map(|n| (n.to_string(), "ready".to_string())));
        fake
    }
    pub fn calls(&self) -> Vec<String> {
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
    fn exec(&self, id: &str, command: &str, output: &mut dyn FnMut(Stream, &str)) -> Result<i32> {
        self.exec_boxes.lock().unwrap().push(id.into());
        let kind = ["boat-build/env.sh", "run-", "tar -xf", "mkdir -p '/", "mkdir -p /tmp"]
            .iter()
            .find(|k| command.contains(**k))
            .copied()
            .unwrap_or("other");
        self.log(format!("exec {kind}"));
        self.commands.lock().unwrap().push(command.into());
        output(Stream::Stdout, "ok\n");
        let fail = self.fail_exec_containing.is_some_and(|f| command.contains(f));
        Ok(if fail { 1 } else { 0 })
    }
    fn upload(&self, _id: &str, local: &Path, remote: &str) -> Result<()> {
        self.log(format!("upload {remote}"));
        if !remote.ends_with(".tar") {
            self.uploads.lock().unwrap().push((remote.into(), std::fs::read(local)?));
            return Ok(());
        }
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
    fn fork(&self, id: &str, _spec: &BoxSpec) -> Result<String> {
        let n = self.calls().iter().filter(|c| c.starts_with("fork ")).count() + 1;
        self.log(format!("fork {id}"));
        Ok(format!("bx_fork{n}"))
    }
    fn save(&self, _id: &str, name: &str) -> Result<()> {
        self.log(format!("save {name}"));
        let status = if self.fail_save.as_deref() == Some(name) { "failed" } else { "ready" };
        self.saved.lock().unwrap().insert(name.into(), status.into());
        Ok(())
    }
    fn delete(&self, id: &str) -> Result<()> {
        self.log(format!("delete {id}"));
        Ok(())
    }
    fn rename(&self, id: &str, name: &str) -> Result<()> {
        self.log(format!("rename {id} {name}"));
        Ok(())
    }
    fn stale_boxes(&self, prefix: &str, _before: &str) -> Result<Vec<String>> {
        self.log(format!("stale_boxes {prefix}"));
        Ok(Vec::new())
    }
    fn list_saved(&self, prefix: &str) -> Result<Vec<Saved>> {
        self.log(format!("list {prefix}"));
        let saved = self.saved.lock().unwrap();
        Ok(saved.keys().filter(|n| n.starts_with(prefix)).map(|n| self.entry(n, &saved[n])).collect())
    }
    fn get_saved(&self, name: &str) -> Result<Option<Saved>> {
        Ok(self.saved.lock().unwrap().get(name).map(|st| self.entry(name, st)))
    }
    fn delete_saved(&self, name: &str) -> Result<bool> {
        self.log(format!("delete_saved {name}"));
        Ok(self.saved.lock().unwrap().remove(name).is_some())
    }
    fn allowance(&self) -> Result<Option<Allowance>> {
        Ok(None)
    }
    fn manifest(&self, snapshot_id: &str) -> Result<Option<Manifest>> {
        let name = snapshot_id.strip_prefix("snap_").unwrap_or(snapshot_id);
        Ok(self.manifests.lock().unwrap().get(name).cloned())
    }
}

impl FakeBoat {
    fn entry(&self, name: &str, status: &str) -> Saved {
        let error = (status == "failed").then(|| "disk full".to_string());
        let created_at = self.created.lock().unwrap().get(name).cloned();
        Saved {
            name: name.into(),
            status: status.into(),
            error,
            snapshot_id: Some(format!("snap_{name}")),
            created_at,
            size_bytes: None,
        }
    }

    /// Adds a ready saved snapshot created at `created` (ISO text), with the manifest a finished build writes.
    pub fn put(&self, name: &str, created: &str, manifest: Option<Manifest>) {
        self.saved.lock().unwrap().insert(name.into(), "ready".into());
        self.created.lock().unwrap().insert(name.into(), created.into());
        if let Some(m) = manifest {
            self.manifests.lock().unwrap().insert(name.into(), m);
        }
    }
}

pub const DF: &str = "FROM boat\nWORKDIR /srv/app\nCOPY --chown=user:user src/ ./\nRUN make\nCMD [\"./app\"]\n";

/// Decodes every base64 script embedded in an exec command (see `shell::install`).
pub fn scripts_in(command: &str) -> Vec<String> {
    use base64::Engine;
    command
        .split("echo ")
        .skip(1)
        .filter_map(|s| s.split(' ').next())
        .filter_map(|b| base64::engine::general_purpose::STANDARD.decode(b).ok())
        .map(|b| String::from_utf8(b).unwrap())
        .collect()
}

/// (path, mode, owner name, content) of every entry in a local tar.
pub fn tar_contents(path: &Path) -> Vec<(String, u32, String, Vec<u8>)> {
    use std::io::Read;
    let mut ar = tar::Archive::new(std::fs::File::open(path).unwrap());
    let mut out = Vec::new();
    for e in ar.entries().unwrap() {
        let mut e = e.unwrap();
        let mut body = Vec::new();
        e.read_to_end(&mut body).unwrap();
        let h = e.header();
        let owner = h.username().ok().flatten().unwrap_or("?").to_string();
        out.push((e.path().unwrap().display().to_string(), h.mode().unwrap(), owner, body));
    }
    out
}

pub fn fixture(df: &str) -> (tempfile::TempDir, Plan) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("src/lib")).unwrap();
    std::fs::write(dir.path().join("src/main.c"), "int main(){}").unwrap();
    std::fs::write(dir.path().join("src/lib/x.c"), "").unwrap();
    let ctx = Context::open(dir.path()).unwrap();
    let p =
        plan(&dockerfile::parse(df).unwrap(), &ctx, &Options { project: "demo".into(), ..Default::default() }).unwrap();
    (dir, p)
}

pub fn opts(save: bool) -> BuildOptions {
    BuildOptions {
        box_type: "small".into(),
        ttl_secs: 7200,
        keepalive: Duration::from_secs(3600),
        save,
        keep_box: false,
        tag: Some("demo".into()),
        version: "test".into(),
        use_cache: true,
        checkpoint_after: Duration::from_secs(3600),
        poll: Duration::ZERO,
        wait: true,
        secrets: Default::default(),
    }
}

pub fn run(boat: &FakeBoat, df: &str, o: &BuildOptions) -> Result<Outcome> {
    let (dir, p) = fixture(df);
    build(&p, &Context::open(dir.path()).unwrap(), boat, o, &mut |_| {})
}

/// The snapshot names of a plan's steps, by position.
pub fn names(df: &str) -> Vec<String> {
    fixture(df).1.steps.iter().map(|s| s.snapshot.clone()).collect()
}
