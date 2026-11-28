use super::instr::{Base, CmdForm, Dockerfile, Instr, SecretMount, Step};
use super::lexer::{Item, lex};
use super::words::{escape_literal, split_raw, words};
use crate::{Error, Result};

const SKIPPED: &[&str] = &["EXPOSE", "VOLUME", "LABEL", "HEALTHCHECK", "STOPSIGNAL", "SHELL", "MAINTAINER", "ONBUILD"];
const ARCHIVE_EXTS: &[&str] = &[".tar", ".tar.gz", ".tgz", ".tar.bz2", ".tbz2", ".tar.xz", ".txz", ".tar.zst"];

pub fn parse(src: &str) -> Result<Dockerfile> {
    let mut df = Dockerfile::default();
    let mut seen_from = false;
    for item in lex(src)? {
        let (line, text) = match item {
            Item::Checkpoint { line } => {
                match df.steps.last_mut() {
                    Some(step) => step.checkpoint = true,
                    None => df.warnings.push(format!("line {line}: `# boat: checkpoint` before any step is ignored")),
                }
                continue;
            }
            Item::Instr { line, text } => (line, text),
        };
        let (kw, rest) = text.split_once(char::is_whitespace).unwrap_or((&text, ""));
        let kw = kw.to_ascii_uppercase();
        let Some(instr) = parse_instr(&kw, rest.trim(), &mut df.warnings, line).map_err(|e| e.with_line(line))? else {
            continue;
        };
        match (&instr, seen_from) {
            (Instr::Arg(args), false) => {
                df.pre_from_args.extend(args.iter().cloned());
                continue;
            }
            (Instr::From(_), false) => seen_from = true,
            (Instr::From(_), true) => {
                return Err(Error::at(line, "multi-stage builds are not supported (second FROM)"));
            }
            (_, false) => return Err(Error::at(line, format!("{kw} before FROM; the first step must be FROM"))),
            _ => {}
        }
        df.steps.push(Step { line, source: text.clone(), instr, checkpoint: false });
    }
    if !seen_from {
        return Err(Error::new("no FROM instruction"));
    }
    Ok(df)
}

fn parse_instr(kw: &str, rest: &str, warnings: &mut Vec<String>, line: usize) -> Result<Option<Instr>> {
    if SKIPPED.contains(&kw) {
        warnings.push(format!("line {line}: {kw} has no effect on a boat VM and is skipped"));
        return Ok(None);
    }
    let (flags, rest) = take_flags(rest);
    let mut warn = |msg: String| warnings.push(format!("line {line}: {msg}"));
    let instr = match kw {
        "FROM" => {
            for (name, _) in &flags {
                warn(format!("FROM --{name} is ignored"));
            }
            Instr::From(parse_from(rest)?)
        }
        "RUN" => {
            let mut secrets = Vec::new();
            for (name, value) in &flags {
                match name.as_str() {
                    "mount" => secrets.extend(parse_mount(value, &mut warn)?),
                    "network" | "security" => warn(format!("RUN --{name} is ignored")),
                    _ => return Err(Error::new(format!("unsupported flag RUN --{name}"))),
                }
            }
            let cmd = cmd_form(rest)?;
            if let CmdForm::Shell(s) = &cmd {
                reject_heredoc(s)?;
            }
            Instr::Run { cmd, secrets }
        }
        "COPY" | "ADD" => parse_copy(kw, &flags, rest, &mut warn)?,
        "ENV" => Instr::Env(parse_env(rest)?),
        "ARG" => Instr::Arg(parse_arg(rest)?),
        "WORKDIR" => Instr::Workdir(non_empty(kw, rest)?.to_string()),
        "USER" => Instr::User(non_empty(kw, rest)?.to_string()),
        "CMD" => Instr::Cmd(cmd_form(non_empty(kw, rest)?)?),
        "ENTRYPOINT" => Instr::Entrypoint(cmd_form(non_empty(kw, rest)?)?),
        _ => return Err(Error::new(format!("unknown instruction `{kw}`"))),
    };
    if !flags.is_empty() && matches!(instr, Instr::Env(_) | Instr::Arg(_) | Instr::Workdir(_) | Instr::User(_)) {
        return Err(Error::new(format!("{kw} takes no flags")));
    }
    Ok(Some(instr))
}

/// Leading `--name=value` / `--name` tokens.
fn take_flags(mut rest: &str) -> (Vec<(String, String)>, &str) {
    let mut flags = Vec::new();
    while let Some(after) = rest.strip_prefix("--") {
        let end = after.find(char::is_whitespace).unwrap_or(after.len());
        let (name, value) = after[..end].split_once('=').unwrap_or((&after[..end], ""));
        flags.push((name.to_ascii_lowercase(), value.to_string()));
        rest = after[end..].trim_start();
    }
    (flags, rest)
}

fn non_empty<'a>(kw: &str, rest: &'a str) -> Result<&'a str> {
    if rest.is_empty() { Err(Error::new(format!("{kw} needs an argument"))) } else { Ok(rest) }
}

fn parse_from(rest: &str) -> Result<Base> {
    if rest.contains('$') {
        return Err(Error::new("variables in FROM are not supported"));
    }
    let parts = words(rest, None)?;
    let image = match parts.as_slice() {
        [image] => image,
        [image, as_kw, _] if as_kw.eq_ignore_ascii_case("as") => image,
        _ => return Err(Error::new("FROM takes one image, optionally `AS <name>`")),
    };
    match image.split_once(':') {
        None if image == "boat" => Ok(Base::Boat),
        Some(("boat", name)) if !name.is_empty() => Ok(Base::Snapshot(name.to_string())),
        _ => Err(Error::new(format!(
            "FROM must be `boat` or `boat:<saved-snapshot>` (got `{image}`); boat-build builds on boat's VM image"
        ))),
    }
}

fn parse_mount(spec: &str, warn: &mut impl FnMut(String)) -> Result<Option<SecretMount>> {
    let mut kv = std::collections::BTreeMap::new();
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
        t @ ("cache" | "tmpfs") => {
            warn(format!("RUN --mount=type={t} is ignored; the step runs without it"));
            Ok(None)
        }
        t => Err(Error::new(format!("RUN --mount=type={t} is not supported"))),
    }
}

fn parse_copy(kw: &str, flags: &[(String, String)], rest: &str, warn: &mut impl FnMut(String)) -> Result<Instr> {
    let (mut chown, mut chmod) = (None, None);
    for (name, value) in flags {
        match name.as_str() {
            "chown" => chown = Some(value.clone()),
            "chmod" => chmod = Some(value.clone()),
            "from" => return Err(Error::new(format!("{kw} --from needs multi-stage builds, which are not supported"))),
            "link" => warn(format!("{kw} --link is ignored")),
            _ => return Err(Error::new(format!("unsupported flag {kw} --{name}"))),
        }
    }
    let mut args = match cmd_form(rest)? {
        CmdForm::Exec(parts) => parts.iter().map(|p| escape_literal(p)).collect(),
        CmdForm::Shell(s) => split_raw(&s)?,
    };
    if args.len() < 2 {
        return Err(Error::new(format!("{kw} needs at least one source and a destination")));
    }
    reject_heredoc(rest)?;
    let dest = args.pop().unwrap();
    let add = kw == "ADD";
    if add {
        for src in &args {
            let lower = src.to_ascii_lowercase();
            if lower.contains("://") || lower.starts_with("git@") {
                return Err(Error::new(format!("ADD from a URL is not supported (`{src}`); use RUN curl")));
            }
            if ARCHIVE_EXTS.iter().any(|ext| lower.ends_with(ext)) {
                return Err(Error::new(format!("ADD does not unpack archives here (`{src}`); COPY it, then RUN tar")));
            }
        }
    }
    Ok(Instr::Copy { srcs: args, dest, chown, chmod, add })
}

fn parse_env(rest: &str) -> Result<Vec<(String, String)>> {
    let tokens = split_raw(non_empty("ENV", rest)?)?;
    if !tokens[0].contains('=') {
        let value = rest[rest.find(char::is_whitespace).unwrap_or(rest.len())..].trim();
        return Ok(vec![(tokens[0].clone(), value.to_string())]);
    }
    tokens
        .iter()
        .map(|t| match t.split_once('=') {
            Some((k, v)) if !k.is_empty() => Ok((k.to_string(), v.to_string())),
            _ => Err(Error::new(format!("ENV expects KEY=VALUE pairs, got `{t}`"))),
        })
        .collect()
}

fn parse_arg(rest: &str) -> Result<Vec<(String, Option<String>)>> {
    Ok(split_raw(non_empty("ARG", rest)?)?
        .into_iter()
        .map(|t| match t.split_once('=') {
            Some((k, v)) => (k.to_string(), Some(v.to_string())),
            None => (t, None),
        })
        .collect())
}

/// JSON array → exec form; anything else (including invalid JSON) is shell form, as in Docker.
fn cmd_form(rest: &str) -> Result<CmdForm> {
    let t = rest.trim();
    if t.starts_with('[')
        && let Ok(parts) = serde_json::from_str::<Vec<String>>(t)
    {
        return Ok(CmdForm::Exec(parts));
    }
    if t.is_empty() {
        return Err(Error::new("missing command"));
    }
    Ok(CmdForm::Shell(t.to_string()))
}

fn reject_heredoc(s: &str) -> Result<()> {
    let last = s.split_whitespace().last().unwrap_or("");
    let is_marker = |w: &str| {
        w.strip_prefix("<<")
            .map(|m| {
                m.trim_start_matches('-').trim_matches(['"', '\'']).chars().all(|c| c.is_alphanumeric() || c == '_')
            })
            .is_some_and(|ok| ok && w.len() > 2)
    };
    if s.trim_start().starts_with("<<") || is_marker(last) {
        return Err(Error::new("heredocs (`<<EOF`) are not supported yet"));
    }
    Ok(())
}
