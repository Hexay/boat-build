mod common;

use boat_build::context::Context;
use boat_build::dockerfile::parse;
use boat_build::plan::{Archive, Op, Options, Payload, Plan, plan};
use boat_build::step::{copy_extract, copy_tar};
use common::tar_contents;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

const SUM: &str = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"; // sha256("hello")

struct Env {
    dir: tempfile::TempDir,
    body: Rc<RefCell<Vec<u8>>>,
    fetches: Rc<Cell<usize>>,
}

impl Env {
    fn new(files: &[(&str, &[u8])]) -> Env {
        let dir = tempfile::tempdir().unwrap();
        for (p, body) in files {
            std::fs::write(dir.path().join(p), body).unwrap();
        }
        Env { dir, body: Rc::new(RefCell::new(b"hello".to_vec())), fetches: Rc::new(Cell::new(0)) }
    }

    fn ctx(&self) -> Context {
        let (body, fetches) = (self.body.clone(), self.fetches.clone());
        Context::open(self.dir.path()).unwrap().with_fetcher(Box::new(move |_url, out| {
            fetches.set(fetches.get() + 1);
            std::fs::write(out, &*body.borrow())?;
            Ok(())
        }))
    }

    fn plan(&self, df: &str) -> boat_build::Result<Plan> {
        plan(&parse(df)?, &self.ctx(), &Options { project: "p".into(), ..Default::default() })
    }

    fn key(&self, df: &str, step: usize) -> String {
        self.plan(df).unwrap().steps[step].key.clone()
    }
}

fn plain_tar(name: &str) -> Vec<u8> {
    let mut b = tar::Builder::new(Vec::new());
    let mut h = tar::Header::new_ustar();
    h.set_size(2);
    h.set_mode(0o644);
    b.append_data(&mut h, name, &b"hi"[..]).unwrap();
    b.into_inner().unwrap()
}

#[test]
fn url_without_checksum_keys_on_the_downloaded_content() {
    let env = Env::new(&[]);
    let df = "FROM boat\nARG V=1\nADD https://example.com/v${V}/tool.sh /usr/local/bin/\nRUN true\n";
    let p = env.plan(df).unwrap();
    let Op::Copy { extras, .. } = &p.steps[2].op else { panic!() };
    assert_eq!(extras[0].dest, "/usr/local/bin/tool.sh");
    assert_eq!(extras[0].payload, Payload::Url { url: "https://example.com/v1/tool.sh".into(), checksum: None });
    assert_eq!(env.fetches.get(), 1, "planning downloads it once");
    let before = p.steps[2].key.clone();
    assert_eq!(env.key(df, 2), before, "same content, same key");
    *env.body.borrow_mut() = b"changed".to_vec();
    assert_ne!(env.key(df, 2), before, "new content invalidates the step");
}

#[test]
fn url_with_checksum_keys_on_it_and_verifies_at_build_time() {
    let env = Env::new(&[]);
    let df = format!("FROM boat\nADD --chmod=755 --checksum=sha256:{SUM} https://example.com/x?y=1 /opt/x\n");
    let ctx = env.ctx();
    let p = plan(&parse(&df).unwrap(), &ctx, &Options { project: "p".into(), ..Default::default() }).unwrap();
    assert_eq!(env.fetches.get(), 0, "a checksum makes the key without downloading");
    assert_ne!(p.steps[1].key, env.key(&df.replace(SUM, &"0".repeat(64)), 1));

    let out = env.dir.path().join("out.tar");
    copy_tar(&ctx, 1, &p.steps[1].op, &out).unwrap();
    assert_eq!(tar_contents(&out), vec![("opt/x".into(), 0o755, "root".into(), b"hello".to_vec())]);

    *env.body.borrow_mut() = b"tampered".to_vec();
    let e = copy_tar(&env.ctx(), 1, &p.steps[1].op, &out).unwrap_err().to_string();
    assert!(e.contains("checksum mismatch"), "{e}");
}

#[test]
fn url_files_are_0600_and_named_from_the_path() {
    let env = Env::new(&[("local.txt", b"x")]);
    let ctx = env.ctx();
    let df = "FROM boat\nADD local.txt https://example.com/dl/app.tgz?sig=1#frag /srv/\n";
    let p = plan(&parse(df).unwrap(), &ctx, &Options { project: "p".into(), ..Default::default() }).unwrap();
    let out = env.dir.path().join("out.tar");
    copy_tar(&ctx, 1, &p.steps[1].op, &out).unwrap();
    let entries: Vec<_> = tar_contents(&out).into_iter().map(|(p, m, _, _)| (p, m)).collect();
    assert_eq!(entries[0].0, "srv/local.txt");
    assert_eq!(entries[1], ("srv/app.tgz".into(), 0o600));
    assert_eq!(env.fetches.get(), 1, "the build reuses the download made for the key");
}

#[test]
fn url_errors() {
    let env = Env::new(&[("a", b"x")]);
    let err = |df: &str| env.plan(df).unwrap_err().to_string();
    assert!(err("FROM boat\nCOPY https://example.com/a /a").contains("use ADD"));
    assert!(err("FROM boat\nADD https://github.com/x/y.git /src").contains("git repository"));
    assert!(err("FROM boat\nADD ftp://example.com/a /a").contains("http(s)"));
    assert!(err("FROM boat\nADD https://example.com/ /d/").contains("can't name the file"));
    assert!(err("FROM boat\nADD a https://example.com/b /d").contains("ending in `/`"));
    assert!(err(&format!("FROM boat\nADD --checksum=sha256:{SUM} a /d")).contains("exactly one URL"));
}

#[test]
fn local_archives_unpack_only_for_add() {
    let tar = plain_tar("inner.txt");
    let env = Env::new(&[("vendor.tar", &tar), ("data.gz", b"\x1f\x8b\x08rest"), ("notes.txt", b"n")]);
    let p = env.plan("FROM boat\nADD vendor.tar data.gz notes.txt /opt/v/\nCOPY vendor.tar /c/\n").unwrap();
    let Op::Copy { srcs, archives, .. } = &p.steps[1].op else { panic!() };
    assert_eq!(srcs, &vec!["notes.txt".to_string()]);
    let a = |src: &str| Archive { src: src.into(), dir: "/opt/v".into(), file_dest: format!("/opt/v/{src}") };
    assert_eq!(archives, &vec![a("vendor.tar"), a("data.gz")]);
    let Op::Copy { archives, .. } = &p.steps[2].op else { panic!() };
    assert!(archives.is_empty(), "COPY never unpacks");

    let one = env.plan("FROM boat\nADD vendor.tar /opt/app\n").unwrap();
    let Op::Copy { archives, .. } = &one.steps[1].op else { panic!() };
    assert_eq!((archives[0].dir.as_str(), archives[0].file_dest.as_str()), ("/opt/app", "/opt/app"));

    let e = env.plan("FROM boat\nADD --chmod=600 vendor.tar /opt/\n").unwrap_err().to_string();
    assert!(e.contains("--chmod"), "{e}");
}

#[test]
fn archives_are_staged_and_unpacked_on_the_box() {
    let env = Env::new(&[("vendor.tar", &plain_tar("inner.txt"))]);
    let ctx = env.ctx();
    let p = plan(
        &parse("FROM boat\nADD --chown=app:staff vendor.tar /opt/v\n").unwrap(),
        &ctx,
        &Options { project: "p".into(), ..Default::default() },
    )
    .unwrap();
    let out = env.dir.path().join("out.tar");
    copy_tar(&ctx, 1, &p.steps[1].op, &out).unwrap();
    let paths: Vec<_> = tar_contents(&out).into_iter().map(|(p, _, o, _)| (p, o)).collect();
    assert_eq!(paths, vec![("tmp/boat-build/add-1/0".into(), "app".into())]);
    let cmd = copy_extract(1, &p.steps[1].op).unwrap();
    assert!(cmd.contains("if sudo tar -tf '/tmp/boat-build/add-1/0'"), "{cmd}");
    assert!(cmd.contains("sudo chown -R 'app':'staff' '/tmp/boat-build/add-1/0.d'"), "{cmd}");
    assert!(cmd.contains("sudo cp -a '/tmp/boat-build/add-1/0.d'/. '/opt/v'/"), "{cmd}");
    assert!(cmd.contains("else sudo mkdir -p '/opt' && sudo mv '/tmp/boat-build/add-1/0' '/opt/v'"), "{cmd}");
    assert!(cmd.ends_with("sudo rm -rf '/tmp/boat-build/add-1'"), "{cmd}");
}

#[test]
fn a_build_uploads_one_tar_then_unpacks() {
    let env = Env::new(&[("v.tar", &plain_tar("a.txt"))]);
    let ctx = env.ctx();
    let df = "FROM boat\nADD v.tar https://example.com/tool /opt/\n";
    let p = plan(&parse(df).unwrap(), &ctx, &Options { project: "p".into(), ..Default::default() }).unwrap();
    let boat = common::FakeBoat::default();
    boat_build::build::build(&p, &ctx, &boat, &common::opts(false), &mut |_| {}).unwrap();
    let entries: Vec<_> = boat.tar_entries.lock().unwrap().iter().map(|(p, _)| p.clone()).collect();
    assert_eq!(entries, vec!["tmp/boat-build/add-1/0".to_string(), "opt/tool".into()]);
    assert!(boat.commands.lock().unwrap().iter().any(|c| c.contains("tar -tf '/tmp/boat-build/add-1/0'")));
    assert_eq!(env.fetches.get(), 1);
}

#[test]
fn archive_content_feeds_the_key() {
    let a = Env::new(&[("v.tar", &plain_tar("a.txt"))]);
    let b = Env::new(&[("v.tar", &plain_tar("b.txt"))]);
    let df = "FROM boat\nADD v.tar /opt/\n";
    assert_ne!(a.key(df, 1), b.key(df, 1));
    assert_ne!(a.key(df, 1), a.key(&df.replace("ADD", "COPY"), 1), "unpacking is part of the key");
}
