use base64::Engine;
use boat_build::context::Context;
use boat_build::dockerfile::CmdForm;
use boat_build::plan::Op;
use boat_build::shell::sq;
use boat_build::step::run;
use std::collections::BTreeMap;
use std::fs;

fn ctx(files: &[&str]) -> (tempfile::TempDir, Context) {
    let dir = tempfile::tempdir().unwrap();
    for f in files {
        let p = dir.path().join(f);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, "x").unwrap();
    }
    let c = Context::open(dir.path()).unwrap();
    (dir, c)
}

fn map(c: &Context, srcs: &[&str], dest: &str) -> Vec<(String, String)> {
    c.copy_map(&srcs.iter().map(|s| s.to_string()).collect::<Vec<_>>(), dest).unwrap()
}

#[test]
fn copy_destinations_follow_docker() {
    let (_d, c) = ctx(&["a.txt", "b.txt", "src/x.rs", "src/sub/y.rs"]);
    assert_eq!(map(&c, &["a.txt"], "/app/a2.txt"), vec![("a.txt".into(), "/app/a2.txt".into())]);
    assert_eq!(map(&c, &["a.txt"], "/app/"), vec![("a.txt".into(), "/app/a.txt".into())]);
    assert_eq!(
        map(&c, &["src"], "/app"),
        vec![("src/sub/y.rs".into(), "/app/sub/y.rs".into()), ("src/x.rs".into(), "/app/x.rs".into())]
    );
    assert_eq!(
        map(&c, &["*.txt"], "/t/"),
        vec![("a.txt".into(), "/t/a.txt".into()), ("b.txt".into(), "/t/b.txt".into())]
    );
    assert_eq!(map(&c, &["s*"], "/g/").len(), 2, "a glob matching a dir copies its contents");
    assert_eq!(map(&c, &["src/x.rs"], "/"), vec![("src/x.rs".into(), "/x.rs".into())]);
    let srcs = vec!["a.txt".to_string(), "b.txt".to_string()];
    assert!(c.copy_map(&srcs, "/no-slash").unwrap_err().to_string().contains("ending in `/`"));
}

#[test]
fn run_script_is_embedded_not_requoted() {
    let op = Op::Run {
        cmd: CmdForm::Shell("echo \"it's $HOME\" | tee /tmp/x".into()),
        env: BTreeMap::from([("A".into(), "x y".into())]),
        user: "user".into(),
        workdir: "/srv/my app".into(),
        secrets: vec![],
    };
    let cmd = run(4, &op, &[]).unwrap();
    assert!(cmd.ends_with("sudo -H -u 'user' '/tmp/boat-build/run-4.sh'"), "{cmd}");
    let b64 = cmd.split("echo ").nth(1).unwrap().split(' ').next().unwrap();
    let script = String::from_utf8(base64::engine::general_purpose::STANDARD.decode(b64).unwrap()).unwrap();
    assert_eq!(
        script,
        "#!/bin/sh\ncd '/srv/my app' || exit 1\nexport A='x y'\nexec /bin/sh -c 'echo \"it'\\''s $HOME\" | tee /tmp/x'\n"
    );
}

#[test]
fn single_quoting() {
    assert_eq!(sq("plain"), "'plain'");
    assert_eq!(sq("it's"), r"'it'\''s'");
}
