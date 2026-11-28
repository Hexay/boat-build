use super::args::{Flags, cmd_form};
use super::heredoc::marker;
use super::instr::{CmdForm, Heredoc, Instr, SecretMount};
use super::words::split_raw;
use crate::{Error, Result};
use std::collections::BTreeMap;

pub fn parse_run(flags: &Flags, rest: &str, heredocs: Vec<Heredoc>, warn: &mut impl FnMut(String)) -> Result<Instr> {
    let mut secrets = Vec::new();
    for (name, value) in flags {
        match name.as_str() {
            "mount" => secrets.extend(parse_mount(value, warn)?),
            "network" | "security" => warn(format!("RUN --{name} is ignored")),
            _ => return Err(Error::new(format!("unsupported flag RUN --{name}"))),
        }
    }
    Ok(Instr::Run { cmd: run_cmd(rest, heredocs)?, secrets })
}

/// As in BuildKit: a lone heredoc is the script itself (run directly if it has a shebang); otherwise the line and
/// its heredocs go to the shell together, which feeds each body to its command.
fn run_cmd(rest: &str, heredocs: Vec<Heredoc>) -> Result<CmdForm> {
    if heredocs.is_empty() {
        return cmd_form(rest);
    }
    let words = split_raw(rest)?;
    if let ([only], [doc]) = (words.as_slice(), heredocs.as_slice())
        && marker(only).is_some()
    {
        let body = doc.body.clone();
        return Ok(if body.starts_with("#!") { CmdForm::Script(body) } else { CmdForm::Shell(body) });
    }
    let script = heredocs.iter().fold(format!("{rest}\n"), |acc, h| format!("{acc}{}{}\n", h.body, h.name));
    Ok(CmdForm::Shell(script))
}

fn parse_mount(spec: &str, warn: &mut impl FnMut(String)) -> Result<Option<SecretMount>> {
    let mut kv = BTreeMap::new();
    for part in spec.split(',') {
        let (k, v) = part.split_once('=').unwrap_or((part, "true"));
        kv.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
    }
    match kv.get("type").map(String::as_str).unwrap_or("bind") {
        "secret" => {
            let target = kv.get("target").or(kv.get("dst")).or(kv.get("destination")).cloned();
            let id = match (kv.get("id"), &target) {
                (Some(id), _) => id.clone(),
                (None, Some(t)) => t.rsplit('/').next().unwrap_or(t).to_string(),
                (None, None) => return Err(Error::new("secret mount needs `id` or `target`")),
            };
            let env = kv.get("env").cloned();
            // As in BuildKit, `env=` without `target=` gives only the variable, no file.
            let target = match (target, &env) {
                (Some(t), _) => t,
                (None, Some(_)) => String::new(),
                (None, None) => format!("/run/secrets/{id}"),
            };
            let required = kv.get("required").is_some_and(|v| v == "true");
            Ok(Some(SecretMount { id, target, env, required }))
        }
        "cache" => {
            let target = kv.get("target").or(kv.get("dst")).or(kv.get("destination"));
            let at = target.map(|t| format!(" to {t}")).unwrap_or_default();
            warn(format!(
                "RUN --mount=type=cache is ignored: the step writes{at} directly, so those files stay in the snapshot"
            ));
            Ok(None)
        }
        "tmpfs" => {
            warn("RUN --mount=type=tmpfs is ignored; the step runs without it".into());
            Ok(None)
        }
        t => Err(Error::new(format!("RUN --mount=type={t} is not supported"))),
    }
}
