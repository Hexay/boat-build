use boat_build::context::Context;
use boat_build::dockerfile::{CmdForm, parse};
use boat_build::plan::{Checkpoint, Op, Options, Plan, plan, project_slug};
use std::fs;

const DF: &str = "\
FROM boat
ARG NODE=22
ENV APP=/srv/app
WORKDIR $APP
RUN apt-get update && apt-get install -y nodejs
# boat: checkpoint
COPY package.json ./
RUN npm ci
USER user
CMD [\"npm\", \"start\"]
";

fn build(df: &str, files: &[(&str, &str)], opts: Options) -> Plan {
    let dir = tempfile::tempdir().unwrap();
    for (p, body) in files {
        fs::write(dir.path().join(p), body).unwrap();
    }
    plan(&parse(df).unwrap(), &Context::open(dir.path()).unwrap(), &opts).unwrap()
}

fn opts() -> Options {
    Options { project: "web".into(), ..Default::default() }
}

fn keys(p: &Plan) -> Vec<String> {
    p.steps.iter().map(|s| s.key.clone()).collect()
}

/// Index of the first differing key, if any.
fn first_diff(a: &Plan, b: &Plan) -> Option<usize> {
    keys(a).iter().zip(keys(b)).position(|(x, y)| *x != y)
}

#[test]
fn resolves_scope_paths_and_checkpoints() {
    let p = build(DF, &[("package.json", "{}")], opts());
    let Op::Run { workdir, env, user, .. } = &p.steps[4].op else { panic!() };
    assert_eq!((workdir.as_str(), user.as_str()), ("/srv/app", "root"));
    assert_eq!(env.get("NODE").map(String::as_str), Some("22"));
    let Op::Copy { dest, files, .. } = &p.steps[5].op else { panic!() };
    assert_eq!((dest.as_str(), files.as_slice()), ("/srv/app/", &["package.json".to_string()][..]));
    let cps: Vec<_> = p.steps.iter().map(|s| s.checkpoint).collect();
    use Checkpoint::*;
    assert_eq!(cps, vec![None, None, None, None, Forced, IfSlow, IfSlow, None, Final]);
    let start = p.start.as_ref().unwrap();
    assert_eq!(start.command, CmdForm::Exec(vec!["npm".into(), "start".into()]));
    assert_eq!((start.user.as_str(), start.workdir.as_str()), ("user", "/srv/app"));
    assert!(p.final_snapshot().starts_with("bb-web-") && p.final_snapshot().len() == "bb-web-".len() + 16);
}

#[test]
fn keys_are_stable_and_change_from_the_edited_step_on() {
    let files = [("package.json", "{}")];
    let base = build(DF, &files, opts());
    assert_eq!(keys(&base), keys(&build(DF, &files, opts())));

    let changed_file = build(DF, &[("package.json", "{\"a\":1}")], opts());
    assert_eq!(first_diff(&base, &changed_file), Some(5), "COPY step and after");

    let edited_run = build(&DF.replace("npm ci", "npm ci --omit=dev"), &files, opts());
    assert_eq!(first_diff(&base, &edited_run), Some(6));

    let mut o = opts();
    o.build_args.insert("NODE".into(), "20".into());
    assert_eq!(first_diff(&base, &build(DF, &files, o)), Some(1), "ARG value");

    let mut o = opts();
    o.project = "other".into();
    let other = build(DF, &files, o);
    assert_eq!(keys(&base), keys(&other), "project changes names, not keys");
    assert_ne!(base.final_snapshot(), other.final_snapshot());
}

#[test]
fn snapshot_base_identity_feeds_the_first_key() {
    let df = "FROM boat:base\nRUN true\n";
    let mut a = opts();
    a.snapshot_identity = Some("snap_1".into());
    let mut b = opts();
    b.snapshot_identity = Some("snap_2".into());
    assert_eq!(first_diff(&build(df, &[], a), &build(df, &[], b)), Some(0));
}

#[test]
fn entrypoint_and_cmd_combine_like_docker() {
    let p = build("FROM boat\nENTRYPOINT [\"node\"]\nCMD [\"server.js\"]\n", &[], opts());
    assert_eq!(p.start.unwrap().command, CmdForm::Exec(vec!["node".into(), "server.js".into()]));
    let p = build("FROM boat\nENTRYPOINT node app.js\nCMD [\"ignored\"]\n", &[], opts());
    assert_eq!(p.start.unwrap().command, CmdForm::Shell("node app.js".into()));
}

#[test]
fn warnings_for_unused_inputs_and_required_secrets() {
    let mut o = opts();
    o.build_args.insert("NOPE".into(), "1".into());
    o.secrets.insert("unused".into());
    let p = build("FROM boat\nRUN --mount=type=secret,id=npm npm ci\n", &[], o);
    let w = p.warnings.join("\n");
    assert!(w.contains("--build-arg NOPE") && w.contains("--secret unused") && w.contains("secret `npm` not given"));

    let dir = tempfile::tempdir().unwrap();
    let df = parse("FROM boat\nRUN --mount=type=secret,id=npm,required=true npm ci\n").unwrap();
    let e = plan(&df, &Context::open(dir.path()).unwrap(), &opts()).unwrap_err();
    assert!(e.to_string().contains("required"));
}

#[test]
fn relative_workdirs_and_slugs() {
    let p = build("FROM boat\nWORKDIR /a\nWORKDIR b/../c\nENV D=x\nWORKDIR ${D}\n", &[], opts());
    let Op::Workdir { path, .. } = &p.steps[4].op else { panic!() };
    assert_eq!(path, "/a/c/x");
    assert_eq!(project_slug("My App_v2!!"), "my-app-v2");
    assert_eq!(project_slug("***"), "app");
    assert_eq!(project_slug(&"x".repeat(80)).len(), 40);
}

#[test]
fn shell_wraps_later_shell_form_commands_and_feeds_keys() {
    let df = "FROM boat\nRUN echo a\nSHELL [\"/bin/bash\", \"-o\", \"pipefail\", \"-c\"]\nRUN echo b | cat\n\
        RUN [\"true\"]\nCMD node app.js\n";
    let p = build(df, &[], opts());
    let run = |i: usize| match &p.steps[i].op {
        Op::Run { cmd, .. } => cmd.clone(),
        other => panic!("{other:?}"),
    };
    let bash = |c: &str| CmdForm::Exec(["/bin/bash", "-o", "pipefail", "-c", c].map(String::from).to_vec());
    assert_eq!(run(1), CmdForm::Shell("echo a".into()));
    assert_eq!(run(3), bash("echo b | cat"));
    assert_eq!(run(4), CmdForm::Exec(vec!["true".into()]));
    assert_eq!(p.start.as_ref().unwrap().command, bash("node app.js"));
    assert_eq!(first_diff(&p, &build(&df.replace("pipefail", "errexit"), &[], opts())), Some(2));
}

#[test]
fn escape_directive_words() {
    let df = "# escape=`\nFROM boat\nENV P=C:\\app Q=a` b\nCOPY my` file.txt /d/\n";
    let p = build(df, &[("my file.txt", "x")], opts());
    let Op::Env { vars } = &p.steps[1].op else { panic!() };
    assert_eq!(vars, &vec![("P".to_string(), "C:\\app".to_string()), ("Q".into(), "a b".into())]);
    let Op::Copy { files, .. } = &p.steps[2].op else { panic!() };
    assert_eq!(files, &vec!["my file.txt".to_string()]);
}
