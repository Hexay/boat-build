mod copy;
mod state;

use crate::context::{Context, Digest};
use crate::dockerfile::{Base, CmdForm, Dockerfile, Instr, SecretMount};
use crate::key::KeyHasher;
use crate::{Error, Result};
pub use copy::{Archive, Extra, Payload};
use serde::Serialize;
use state::{State, join, start_command};
use std::collections::{BTreeMap, BTreeSet};

pub const KEY_VERSION: &str = "boat-build/v1";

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
    From {
        base: Base,
    },
    Run {
        cmd: CmdForm,
        env: BTreeMap<String, String>,
        user: String,
        workdir: String,
        secrets: Vec<SecretMount>,
    },
    Copy {
        files: Vec<String>,
        /// Context sources copied as they are; `archives` and `extras` are the rest.
        srcs: Vec<String>,
        dest: String,
        chown: Option<String>,
        chmod: Option<String>,
        archives: Vec<Archive>,
        extras: Vec<Extra>,
    },
    Env {
        vars: Vec<(String, String)>,
    },
    Workdir {
        path: String,
        user: String,
    },
    User {
        user: String,
    },
    Shell {
        argv: Vec<String>,
    },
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
    let mut st = State::new();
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
            Instr::Shell(argv) => {
                h = argv.iter().fold(h.field("SHELL"), |h, a| h.field(a));
                st.shell = Some(argv.clone());
                Op::Shell { argv: argv.clone() }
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
                Op::Run {
                    cmd: st.shell_form(cmd),
                    env: st.run_env(),
                    user: st.user.clone(),
                    workdir: st.workdir.clone(),
                    secrets: secrets.clone(),
                }
            }
            Instr::Copy(spec) => {
                let (op, digest, hashed) = copy::plan_copy(spec, &st, ctx, h).map_err(at)?;
                h = hashed;
                context = digest;
                if checkpoint == Checkpoint::None {
                    checkpoint = Checkpoint::IfSlow;
                }
                op
            }
            Instr::Cmd(c) => {
                st.cmd = Some(st.shell_form(c));
                h = h.field("CMD").field(&step.source);
                Op::Start
            }
            Instr::Entrypoint(e) => {
                st.entrypoint = Some(st.shell_form(e));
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
