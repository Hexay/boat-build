mod common;

use boat_build::context::Context;
use boat_build::dockerfile::lexer::{Item, lex};
use boat_build::dockerfile::{CmdForm, Heredoc, Instr, parse};
use boat_build::plan::{Op, Payload};
use boat_build::step::copy_tar;
use common::*;

fn cmd(src: &str) -> CmdForm {
    match parse(src).unwrap().steps.pop().unwrap().instr {
        Instr::Run { cmd, .. } => cmd,
        other => panic!("{other:?}"),
    }
}

fn doc(name: &str, quoted: bool, body: &str) -> Heredoc {
    Heredoc { name: name.into(), quoted, body: body.into() }
}

#[test]
fn bodies_are_read_raw_up_to_the_delimiter() {
    let items = lex("FROM boat\nRUN <<EOF\necho hi\n# kept\n\n  EOF  \nEOF\nRUN true\n").unwrap().items;
    assert_eq!(
        items[1],
        Item::Instr {
            line: 2,
            text: "RUN <<EOF".into(),
            heredocs: vec![doc("EOF", false, "echo hi\n# kept\n\n  EOF  \n")]
        }
    );
    assert_eq!(items[2], Item::Instr { line: 8, text: "RUN true".into(), heredocs: vec![] });
    let e = parse("FROM boat\nRUN <<EOF\necho hi\n").unwrap_err().to_string();
    assert!(e.contains("line 2") && e.contains("no closing `EOF`"), "{e}");
}

#[test]
fn lone_heredoc_is_the_script() {
    assert_eq!(
        cmd("FROM boat\nRUN <<EOF\nset -e\napt-get update\nEOF\n"),
        CmdForm::Shell("set -e\napt-get update\n".into())
    );
    let py = "#!/usr/bin/env python3\nprint('hi')\n";
    assert_eq!(cmd(&format!("FROM boat\nRUN <<'EOF'\n{py}EOF\n")), CmdForm::Script(py.into()));
}

#[test]
fn heredocs_as_stdin_go_to_the_shell_with_the_line() {
    assert_eq!(
        cmd("FROM boat\nRUN python3 <<EOF\nprint(1)\nEOF\n"),
        CmdForm::Shell("python3 <<EOF\nprint(1)\nEOF\n".into())
    );
    let two = cmd("FROM boat\nRUN cat <<A > /a && cat <<-\"B\" > /b\none\nA\n\t\ttwo\n\tB\n");
    assert_eq!(two, CmdForm::Shell("cat <<A > /a && cat <<-\"B\" > /b\none\nA\ntwo\nB\n".into()));
    assert_eq!(cmd("FROM boat\nRUN echo a << b"), CmdForm::Shell("echo a << b".into()), "not a heredoc");
    assert_eq!(
        cmd("FROM boat\nRUN [\"sh\", \"-c\", \"<<EOF\"]"),
        CmdForm::Exec(vec!["sh".into(), "-c".into(), "<<EOF".into()])
    );
}

#[test]
fn copy_heredocs_become_inline_files() {
    let df = parse("FROM boat\nCOPY <<a.txt <<'b.txt' /etc/x/\nA $HOME\na.txt\nB $HOME\nb.txt\n").unwrap();
    let Instr::Copy(spec) = &df.steps[1].instr else { panic!() };
    assert!(spec.srcs.is_empty());
    assert_eq!(spec.heredocs, vec![doc("a.txt", false, "A $HOME\n"), doc("b.txt", true, "B $HOME\n")]);
}

const COPY_DF: &str = "FROM boat\nENV WHO=world\nCOPY <<EOF /etc/hello\nhello $WHO\nEOF\nCOPY <<'EOF' /etc/raw\nhello $WHO\nEOF\nRUN <<EOF\necho one\nEOF\n";

#[test]
fn copy_heredocs_expand_unless_quoted() {
    let (_d, p) = fixture(COPY_DF);
    let payload = |i: usize| match &p.steps[i].op {
        Op::Copy { extras, dest, .. } => (dest.clone(), extras[0].dest.clone(), extras[0].payload.clone()),
        other => panic!("{other:?}"),
    };
    assert_eq!(payload(2), ("/etc/hello".into(), "/etc/hello".into(), Payload::Inline("hello world\n".into())));
    assert_eq!(payload(3).2, Payload::Inline("hello $WHO\n".into()));
    assert!(p.steps[2].context.is_none(), "no context files");
}

#[test]
fn heredoc_bodies_feed_the_keys() {
    let base = names(COPY_DF);
    let changed = names(&COPY_DF.replacen("hello $WHO", "bye $WHO", 1));
    assert_eq!((base[1] == changed[1], base[2] == changed[2]), (true, false));
    let run_edit = names(&COPY_DF.replace("echo one", "echo two"));
    assert_eq!((base[3] == run_edit[3], base[4] == run_edit[4]), (true, false));
    let env = names(&COPY_DF.replace("WHO=world", "WHO=moon"));
    assert_ne!(base[2], env[2]);
}

#[test]
fn copy_heredoc_files_land_in_the_tar() {
    let (dir, p) = fixture("FROM boat\nCOPY --chown=user <<EOF /etc/greeting\nhi\nEOF\n");
    let out = dir.path().join("out.tar");
    assert_eq!(copy_tar(&Context::open(dir.path()).unwrap(), 1, &p.steps[1].op, &out).unwrap(), 1);
    let entries = tar_contents(&out);
    assert_eq!(entries, vec![("etc/greeting".into(), 0o644, "user".into(), b"hi\n".to_vec())]);
}

#[test]
fn shebang_scripts_run_as_a_file() {
    let boat = FakeBoat::default();
    run(&boat, "FROM boat\nRUN <<EOF\n#!/usr/bin/env python3\nprint(1)\nEOF\n", &opts(false)).unwrap();
    let cmds = boat.commands.lock().unwrap();
    let script = cmds.iter().flat_map(|c| scripts_in(c)).find(|s| s.contains("mktemp")).unwrap();
    assert!(script.contains("\"$f\"; rc=$?") && !script.contains("/bin/sh -c"), "{script}");
    let inner = scripts_in(&script).pop().unwrap();
    assert_eq!(inner, "#!/usr/bin/env python3\nprint(1)\n");
}
