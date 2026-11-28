//! Build state while planning: variable scope, USER, WORKDIR, SHELL, CMD and ENTRYPOINT.

use crate::Result;
use crate::dockerfile::CmdForm;
use crate::dockerfile::words::{expand_vars, word};
use std::collections::BTreeMap;

const BASE_PATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";

pub(super) struct State {
    pub env: BTreeMap<String, String>,
    pub args: BTreeMap<String, Option<String>>,
    pub user: String,
    pub workdir: String,
    /// From `SHELL`; `None` is Docker's default `/bin/sh -c`.
    pub shell: Option<Vec<String>>,
    pub cmd: Option<CmdForm>,
    pub entrypoint: Option<CmdForm>,
}

impl State {
    pub fn new() -> Self {
        State {
            env: BTreeMap::new(),
            args: BTreeMap::new(),
            user: "root".into(),
            workdir: "/".into(),
            shell: None,
            cmd: None,
            entrypoint: None,
        }
    }

    /// ENV, then ARG, then the base image's PATH, so `ENV PATH=/x:$PATH` works as in Docker.
    fn lookup(&self, name: &str) -> Option<String> {
        self.env
            .get(name)
            .cloned()
            .or_else(|| self.args.get(name).cloned().flatten())
            .or_else(|| (name == "PATH").then(|| BASE_PATH.to_string()))
    }

    pub fn word(&self, raw: &str) -> Result<String> {
        word(raw, Some(&|n: &str| self.lookup(n)))
    }

    pub fn expand_text(&self, text: &str) -> Result<String> {
        expand_vars(text, &|n: &str| self.lookup(n))
    }

    /// A shell-form command under a custom `SHELL` becomes `SHELL… <command>`, as in Docker.
    pub fn shell_form(&self, cmd: &CmdForm) -> CmdForm {
        match (cmd, &self.shell) {
            (CmdForm::Shell(s), Some(shell)) => CmdForm::Exec([shell.clone(), vec![s.clone()]].concat()),
            _ => cmd.clone(),
        }
    }

    /// Variables a RUN step sees: set ARGs, overridden by ENV.
    pub fn run_env(&self) -> BTreeMap<String, String> {
        let mut env: BTreeMap<_, _> = self.args.iter().filter_map(|(k, v)| v.clone().map(|v| (k.clone(), v))).collect();
        env.extend(self.env.clone());
        env
    }
}

/// Docker's ENTRYPOINT/CMD combination rules.
pub(super) fn start_command(entrypoint: Option<&CmdForm>, cmd: Option<&CmdForm>) -> Option<CmdForm> {
    match (entrypoint, cmd) {
        (Some(CmdForm::Exec(e)), Some(CmdForm::Exec(c))) => Some(CmdForm::Exec([e.clone(), c.clone()].concat())),
        (Some(CmdForm::Exec(e)), Some(CmdForm::Shell(s))) => {
            Some(CmdForm::Exec([e.clone(), vec!["/bin/sh".into(), "-c".into(), s.clone()]].concat()))
        }
        (Some(e), _) => Some(e.clone()),
        (None, c) => c.cloned(),
    }
}

/// Resolves `path` against `base`, keeping a trailing `/` (COPY's "into this directory").
pub(super) fn join(base: &str, path: &str) -> String {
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
