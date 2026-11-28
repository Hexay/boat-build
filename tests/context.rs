use boat_build::context::Context;
use std::fs;
use std::path::Path;

fn tree(files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for (path, body) in files {
        let p = dir.path().join(path);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, body).unwrap();
    }
    dir
}

fn srcs(s: &[&str]) -> Vec<String> {
    s.iter().map(|x| x.to_string()).collect()
}

#[test]
fn dockerignore_last_match_wins() {
    let dir = tree(&[
        (".dockerignore", "node_modules\n*.log\n!keep.log\nbuild/\n"),
        ("src/a.rs", "a"),
        ("node_modules/x/i.js", "x"),
        ("debug.log", "d"),
        ("keep.log", "k"),
        ("build/out", "o"),
        ("src/deep.log", "nested logs are not matched by *.log"),
    ]);
    let ctx = Context::open(dir.path()).unwrap();
    assert_eq!(ctx.resolve(&srcs(&["."])).unwrap(), vec![".dockerignore", "keep.log", "src/a.rs", "src/deep.log"]);
}

#[test]
fn sources_dirs_globs_and_errors() {
    let dir = tree(&[("pkg/package.json", "{}"), ("pkg/lib/x.js", "x"), ("a.txt", "a"), ("b.txt", "b")]);
    let ctx = Context::open(dir.path()).unwrap();
    assert_eq!(ctx.resolve(&srcs(&["./pkg/"])).unwrap(), vec!["pkg/lib/x.js", "pkg/package.json"]);
    assert_eq!(ctx.resolve(&srcs(&["*.txt"])).unwrap(), vec!["a.txt", "b.txt"]);
    assert_eq!(ctx.resolve(&srcs(&["pkg/*.json"])).unwrap(), vec!["pkg/package.json"]);
    assert!(ctx.resolve(&srcs(&["missing"])).unwrap_err().to_string().contains("matches no files"));
    assert!(ctx.resolve(&srcs(&["../etc"])).unwrap_err().to_string().contains("outside"));
}

#[test]
fn digest_tracks_content_mode_and_path() {
    let dir = tree(&[("a/x", "1"), ("a/y", "2")]);
    let ctx = || Context::open(dir.path()).unwrap();
    let d0 = ctx().digest(&srcs(&["a"])).unwrap();
    assert_eq!((d0.files, d0.bytes), (2, 2));
    assert_eq!(ctx().digest(&srcs(&["a"])).unwrap(), d0, "stable across runs");

    fs::write(dir.path().join("a/y"), "3").unwrap();
    let d1 = ctx().digest(&srcs(&["a"])).unwrap();
    assert_ne!(d1.hex, d0.hex, "content change");

    let mut perms = fs::metadata(dir.path().join("a/y")).unwrap().permissions();
    perms.set_readonly(true);
    fs::set_permissions(dir.path().join("a/y"), perms).unwrap();
    assert_ne!(ctx().digest(&srcs(&["a"])).unwrap().hex, d1.hex, "mode change");

    fs::rename(dir.path().join("a/x"), dir.path().join("a/z")).unwrap();
    let d3 = ctx().digest(&srcs(&["a"])).unwrap();
    assert!(Path::new(&dir.path().join("a/z")).exists());
    assert_ne!(d3.hex, d1.hex, "rename");
}

#[cfg(unix)]
#[test]
fn symlinks_hash_their_target_not_the_file() {
    let dir = tree(&[("real", "content")]);
    std::os::unix::fs::symlink("real", dir.path().join("link")).unwrap();
    let ctx = Context::open(dir.path()).unwrap();
    assert_eq!(ctx.digest(&srcs(&["link"])).unwrap().bytes, 0);
}
