use boat_build::dockerfile::lexer::{Item, lex};
use boat_build::dockerfile::{Base, CmdForm, CopySpec, Instr, parse};

fn instrs(src: &str) -> Vec<Instr> {
    parse(src).unwrap().steps.into_iter().map(|s| s.instr).collect()
}

fn err(src: &str) -> String {
    parse(src).unwrap_err().to_string()
}

#[test]
fn continuations_join_and_drop_inner_comments() {
    let items =
        lex("FROM boat\nRUN apt-get update && \\\n  # inner comment\n\n  apt-get install -y curl\n").unwrap().items;
    assert_eq!(
        items,
        vec![
            Item::Instr { line: 1, text: "FROM boat".into(), heredocs: vec![] },
            Item::Instr { line: 2, text: "RUN apt-get update &&   apt-get install -y curl".into(), heredocs: vec![] },
        ]
    );
}

#[test]
fn checkpoint_comment_marks_previous_step() {
    let df = parse("FROM boat\nRUN a\n# boat: checkpoint\nRUN b\n").unwrap();
    assert!(!df.steps[0].checkpoint);
    assert!(df.steps[1].checkpoint);
    assert!(!df.steps[2].checkpoint);
}

#[test]
fn from_accepts_boat_and_saved_snapshots_only() {
    assert_eq!(instrs("FROM boat")[0], Instr::From(Base::Boat));
    assert_eq!(instrs("from boat:web-v3 AS base")[0], Instr::From(Base::Snapshot("web-v3".into())));
    assert!(err("FROM ubuntu:24.04").contains("FROM must be `boat`"));
    assert!(err("FROM boat\nFROM boat").contains("multi-stage"));
    assert!(err("RUN true").contains("first step must be FROM"));
    assert!(err("# just a comment").contains("no FROM"));
}

#[test]
fn args_before_from_are_kept_apart() {
    let df = parse("ARG V=1\nFROM boat\nARG V\n").unwrap();
    assert_eq!(df.pre_from_args, vec![("V".into(), Some("1".into()))]);
    assert_eq!(df.steps.len(), 2);
}

#[test]
fn run_forms_and_secret_mounts() {
    let i = instrs("FROM boat\nRUN [\"npm\", \"ci\"]\nRUN --mount=type=secret,id=npm,target=/root/.npmrc npm ci\n");
    assert_eq!(i[1], Instr::Run { cmd: CmdForm::Exec(vec!["npm".into(), "ci".into()]), secrets: vec![] });
    let Instr::Run { cmd, secrets } = &i[2] else { panic!() };
    assert_eq!(cmd, &CmdForm::Shell("npm ci".into()));
    assert_eq!(secrets[0].id, "npm");
    assert_eq!(secrets[0].target, "/root/.npmrc");
    let Instr::Run { secrets, .. } = &instrs("FROM boat\nRUN --mount=type=secret,target=/run/secrets/tok cat x")[1]
    else {
        panic!()
    };
    assert_eq!((secrets[0].id.as_str(), secrets[0].required), ("tok", false));
}

#[test]
fn cache_mounts_warn_bind_mounts_fail() {
    let df = parse("FROM boat\nRUN --mount=type=cache,target=/root/.npm npm ci\n").unwrap();
    assert!(df.warnings[0].contains("type=cache is ignored") && df.warnings[0].contains("/root/.npm"));
    assert!(err("FROM boat\nRUN --mount=type=bind,source=x,target=/x true").contains("not supported"));
}

#[test]
fn copy_and_add() {
    let i = instrs("FROM boat\nCOPY --chown=user:user src/ \"my dir\" /app/\n");
    assert_eq!(
        i[1],
        Instr::Copy(CopySpec {
            srcs: vec!["src/".into(), "\"my dir\"".into()],
            heredocs: vec![],
            dest: "/app/".into(),
            chown: Some("user:user".into()),
            chmod: None,
            checksum: None,
            add: false
        })
    );
    let sum = "A".repeat(64);
    let Instr::Copy(spec) = &instrs(&format!("FROM boat\nADD --checksum=sha256:{sum} https://x.dev/a.sh /a"))[1] else {
        panic!()
    };
    assert_eq!((spec.checksum.clone(), spec.srcs.clone()), (Some("a".repeat(64)), vec!["https://x.dev/a.sh".into()]));
    assert!(err("FROM boat\nADD --checksum=md5:abc https://x.dev/a /a").contains("sha256:<64 hex digits>"));
    assert!(err("FROM boat\nCOPY --checksum=sha256:x a /a").contains("unsupported flag COPY --checksum"));
    assert!(err("FROM boat\nCOPY --from=builder /a /a").contains("multi-stage"));
    assert!(err("FROM boat\nCOPY onlyone").contains("source and a destination"));
}

#[test]
fn env_both_forms() {
    let i = instrs("FROM boat\nENV A=1 B=\"two words\"\nENV LEGACY some value\n");
    assert_eq!(i[1], Instr::Env(vec![("A".into(), "1".into()), ("B".into(), "\"two words\"".into())]));
    assert_eq!(i[2], Instr::Env(vec![("LEGACY".into(), "some value".into())]));
}

#[test]
fn skipped_and_unknown_instructions() {
    let df = parse("FROM boat\nEXPOSE 3000\nLABEL a=b\n").unwrap();
    assert_eq!(df.steps.len(), 1);
    assert_eq!(df.warnings.len(), 2);
    assert!(err("FROM boat\nFROBNICATE x").contains("unknown instruction"));
}

#[test]
fn shell_takes_a_json_array() {
    let i = instrs("FROM boat\nSHELL [\"/bin/bash\", \"-o\", \"pipefail\", \"-c\"]\n");
    assert_eq!(i[1], Instr::Shell(vec!["/bin/bash".into(), "-o".into(), "pipefail".into(), "-c".into()]));
    assert!(err("FROM boat\nSHELL /bin/bash -c").contains("JSON array"));
    assert!(err("FROM boat\nSHELL []").contains("JSON array"));
}

#[test]
fn escape_directive() {
    let df = "# syntax=docker/dockerfile:1\n# escape=`\nFROM boat\nRUN echo C:\\ `\n  && echo next\n\
        ENV P=C:\\app Q=a` b\nWORKDIR C:\\work\n";
    let i = instrs(df);
    assert_eq!(i[1], Instr::Run { cmd: CmdForm::Shell("echo C:\\   && echo next".into()), secrets: vec![] });
    assert_eq!(i[2], Instr::Env(vec![("P".into(), "C:\\\\app".into()), ("Q".into(), "a\\ b".into())]));
    assert_eq!(lex(df).unwrap().escape, '`');
    assert!(err("# escape=x\nFROM boat").contains("must be"));
    assert_eq!(lex("# a comment\n# escape=`\nFROM boat").unwrap().escape, '\\', "directives only come first");
    assert_eq!(lex("\n# escape=`\nFROM boat").unwrap().escape, '\\', "a blank line ends directives");
}
