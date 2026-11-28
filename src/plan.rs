use crate::context::{Context, Digest};
use crate::dockerfile::words::word;
use crate::dockerfile::{Base, CmdForm, Dockerfile, Instr, SecretMount};
use crate::key::KeyHasher;
use crate::{Error, Result};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

pub const KEY_VERSION: &str = "boat-build/v1";
const BASE_PATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";

#[derive(Debug, Clone, Default)]
pub struct Options {
    pub project: String,
    pub build_args: BTreeMap<String, String>,
    /// Ids given with `--secret`.
    pub secrets: BTreeSet<String>,
    /// For `FROM boat:<name>`: the saved snapshot's id, so replacing it invalidates the cache.
    pub snapshot_identity: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Checkpoint {
    None,
    IfSlow,
    Forced,
    Final,
}

/// What the executor does for a step, with variables already expanded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "op")]
pub enum Op {
    From { base: Base },
    Run { cmd: CmdForm, env: BTreeMap<String, String>, user: String, workdir: String, secrets: Vec<SecretMount> },
    Copy { files: Vec<String>, srcs: Vec<String>, dest: String, chown: Option<String>, chmod: Option<String> },
    Env { vars: Vec<(String, String)> },
    Workdir { path: String, user: String },
    User { user: String },
    Arg,
    Start,
}

#[derive(Debug, Clone, Serialize)]
pub struct PlanStep {
    pub index: usize,
    pub line: usize,
    pub source: String,
    pub key: String,
    pub snapshot: String,
    pub checkpoint: Checkpoint,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context: Option<Digest>,
    #[serde(flatten)]
    pub op: Op,
}

#[derive(Debug, Clone, Serialize)]
pub struct Start {
    pub command: CmdForm,
    pub user: String,
    pub workdir: String,
    pub env: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Plan {
    pub project: String,
    pub steps: Vec<PlanStep>,
    pub start: Option<Start>,
    pub warnings: Vec<String>,
}

impl Plan {
    pub fn final_snapshot(&self) -> &str {
        &self.steps.last().expect("a plan always has FROM").snapshot
    }
}

struct State {
    env: BTreeMap<String, String>,
    args: BTreeMap<String, Option<String>>,
    user: String,
    workdir: String,
    cmd: Option<CmdForm>,
    entrypoint: Option<CmdForm>,
}

impl State {
    /// ENV, then ARG, then the base image's PATH, so `ENV PATH=/x:$PATH` works as in Docker.
    fn lookup(&self, name: &str) -> Option<String> {
        self.env
            .get(name)
            .cloned()
            .or_else(|| self.args.get(name).cloned().flatten())
            .or_else(|| (name == "PATH").then(|| BASE_PATH.to_string()))
    }
    fn word(&self, raw: &str) -> Result<String> {
        word(raw, Some(&|n: &str| self.lookup(n)))
    }
}

pub fn snapshot_name(project: &str, key: &str) -> String {
    format!("bb-{project}-{}", &key[..16])
}

/// Lowercase `[a-z0-9-]`, at most 40 chars, so `bb-<project>-<key16>` stays well under boat's 120.
pub fn project_slug(name: &str) -> String {
    let mut s = String::new();
    for ch in name.chars().flat_map(char::to_lowercase) {
        if ch.is_ascii_alphanumeric() {
            s.push(ch);
        } else if !s.ends_with('-') {
            s.push('-');
        }
    }
    let s: String = s.trim_matches('-').chars().take(40).collect();
    let s = s.trim_end_matches('-').to_string();
    if s.is_empty() { "app".into() } else { s }
}

pub fn plan(df: &Dockerfile, ctx: &Context, opts: &Options) -> Result<Plan> {
    let mut warnings = df.warnings.clone();
    let pre_from: BTreeMap<_, _> = df.pre_from_args.iter().cloned().collect();
    let mut declared: BTreeSet<&str> = pre_from.keys().map(String::as_str).collect();
    let mut st = State {
        env: BTreeMap::new(),
        args: BTreeMap::new(),
        user: "root".into(),
        workdir: "/".into(),
        cmd: None,
        entrypoint: None,
    };
    let mut steps: Vec<PlanStep> = Vec::new();
    let mut prev = String::new();

    for (index, step) in df.steps.iter().enumerate() {
        let at = |e: Error| e.with_line(step.line);
        let mut h = KeyHasher::new(KEY_VERSION).field(&prev);
        let mut context = None;
        let mut checkpoint = if step.checkpoint { Checkpoint::Forced } else { Checkpoint::None };
        let op = match &step.instr {
            Instr::From(base) => {
                let identity = match (base, &opts.snapshot_identity) {
                    (Base::Boat, _) => "boat".to_string(),
                    (Base::Snapshot(n), Some(id)) => format!("snap:{n}@{id}"),
                    (Base::Snapshot(n), None) => format!("snap:{n}"),
                };
                h = h.field("FROM").field(identity);
                Op::From { base: base.clone() }
            }
            Instr::Arg(args) => {
                h = h.field("ARG");
                for (name, default) in args {
                    declared.insert(name);
                    let value = match opts.build_args.get(name) {
                        Some(v) => Some(v.clone()),
                        None => match default {
                            Some(d) => Some(st.word(d).map_err(at)?),
                            None => pre_from.get(name).cloned().flatten(),
                        },
                    };
                    h = h.field(name).field(value.as_deref().unwrap_or("\0unset"));
                    st.args.insert(name.clone(), value);
                }
                Op::Arg
            }
            Instr::Env(pairs) => {
                let vars =
                    pairs.iter().map(|(k, v)| Ok((k.clone(), st.word(v)?))).collect::<Result<Vec<_>>>().map_err(at)?;
                h = h.field("ENV");
                for (k, v) in &vars {
                    h = h.field(k).field(v);
                    st.env.insert(k.clone(), v.clone());
                }
                Op::Env { vars }
            }
            Instr::Workdir(raw) => {
                st.workdir = join(&st.workdir, &st.word(raw).map_err(at)?);
                h = h.field("WORKDIR").field(&st.workdir);
                Op::Workdir { path: st.workdir.clone(), user: st.user.clone() }
            }
            Instr::User(raw) => {
                st.user = st.word(raw).map_err(at)?;
                h = h.field("USER").field(&st.user);
                Op::User { user: st.user.clone() }
            }
            Instr::Run { cmd, secrets } => {
                for s in secrets {
                    if !opts.secrets.contains(&s.id) {
                        if s.required {
                            return Err(Error::at(
                                step.line,
                                format!("secret `{}` is required; pass --secret id={},…", s.id, s.id),
                            ));
                        }
                        warnings
                            .push(format!("line {}: secret `{}` not given; the step runs without it", step.line, s.id));
                    }
                }
                h = h.field("RUN").field(&step.source);
                if checkpoint == Checkpoint::None {
                    checkpoint = Checkpoint::IfSlow;
                }
                let mut env: BTreeMap<_, _> =
                    st.args.iter().filter_map(|(k, v)| v.clone().map(|v| (k.clone(), v))).collect();
                env.extend(st.env.clone());
                Op::Run {
                    cmd: cmd.clone(),
                    env,
                    user: st.user.clone(),
                    workdir: st.workdir.clone(),
                    secrets: secrets.clone(),
                }
            }
            Instr::Copy { srcs, dest, chown, chmod, add } => {
                let srcs = srcs.iter().map(|s| st.word(s)).collect::<Result<Vec<_>>>().map_err(at)?;
                let dest = join(&st.workdir, &st.word(dest).map_err(at)?);
                let chown = chown.as_deref().map(|c| st.word(c)).transpose().map_err(at)?;
                let chmod = chmod.clone();
                let digest = ctx.digest(&srcs).map_err(at)?;
                let files = ctx.resolve(&srcs).map_err(at)?;
                h = h.field(if *add { "ADD" } else { "COPY" }).field(chown.as_deref().unwrap_or(""));
                h = h.field(chmod.as_deref().unwrap_or("")).field(srcs.join("\0")).field(&dest).field(&digest.hex);
                context = Some(digest);
                if checkpoint == Checkpoint::None {
                    checkpoint = Checkpoint::IfSlow;
                }
                Op::Copy { files, srcs, dest, chown, chmod }
            }
            Instr::Cmd(c) => {
                st.cmd = Some(c.clone());
                h = h.field("CMD").field(&step.source);
                Op::Start
            }
            Instr::Entrypoint(e) => {
                st.entrypoint = Some(e.clone());
                h = h.field("ENTRYPOINT").field(&step.source);
                Op::Start
            }
        };
        prev = h.finish();
        let snapshot = snapshot_name(&opts.project, &prev);
        steps.push(PlanStep {
            index,
            line: step.line,
            source: step.source.clone(),
            key: prev.clone(),
            snapshot,
            checkpoint,
            context,
            op,
        });
    }

    if let Some(last) = steps.last_mut() {
        last.checkpoint = Checkpoint::Final;
    }
    for name in opts.build_args.keys().filter(|k| !declared.contains(k.as_str())) {
        warnings.push(format!("--build-arg {name} is not declared with ARG and has no effect"));
    }
    for id in &opts.secrets {
        let used = df
            .steps
            .iter()
            .any(|s| matches!(&s.instr, Instr::Run { secrets, .. } if secrets.iter().any(|m| &m.id == id)));
        if !used {
            warnings.push(format!("--secret {id} is not used by any RUN --mount=type=secret"));
        }
    }
    let start = start_command(st.entrypoint.as_ref(), st.cmd.as_ref()).map(|command| Start {
        command,
        user: st.user.clone(),
        workdir: st.workdir.clone(),
        env: st.env.clone(),
    });
    Ok(Plan { project: opts.project.clone(), steps, start, warnings })
}

/// Docker's ENTRYPOINT/CMD combination rules.
fn start_command(entrypoint: Option<&CmdForm>, cmd: Option<&CmdForm>) -> Option<CmdForm> {
    match (entrypoint, cmd) {
        (Some(CmdForm::Shell(s)), _) => Some(CmdForm::Shell(s.clone())),
        (Some(CmdForm::Exec(e)), Some(CmdForm::Exec(c))) => Some(CmdForm::Exec([e.clone(), c.clone()].concat())),
        (Some(CmdForm::Exec(e)), Some(CmdForm::Shell(s))) => {
            Some(CmdForm::Exec([e.clone(), vec!["/bin/sh".into(), "-c".into(), s.clone()]].concat()))
        }
        (Some(e), None) => Some(e.clone()),
        (None, c) => c.cloned(),
    }
}

/// Resolves `path` against `base`, keeping a trailing `/` (COPY's "into this directory").
fn join(base: &str, path: &str) -> String {
    let joined =
        if path.starts_with('/') { path.to_string() } else { format!("{}/{path}", base.trim_end_matches('/')) };
    let trailing = joined.ends_with('/') && joined.len() > 1;
    let mut parts: Vec<&str> = Vec::new();
    for p in joined.split('/') {
        match p {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            p => parts.push(p),
        }
    }
    let mut out = format!("/{}", parts.join("/"));
    if trailing && out != "/" {
        out.push('/');
    }
    out
}
