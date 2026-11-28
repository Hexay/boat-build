use super::args::{cmd_form, json_array, non_empty, take_flags};
use super::copy::parse_copy;
use super::heredoc;
use super::instr::{Base, Dockerfile, Heredoc, Instr, Step};
use super::lexer::{Item, lex};
use super::run::parse_run;
use super::words::{normalize_escape, split_raw, words};
use crate::{Error, Result};

const SKIPPED: &[&str] = &["EXPOSE", "VOLUME", "LABEL", "HEALTHCHECK", "STOPSIGNAL", "MAINTAINER", "ONBUILD"];

pub fn parse(src: &str) -> Result<Dockerfile> {
    let mut df = Dockerfile::default();
    let mut seen_from = false;
    let lexed = lex(src)?;
    for item in lexed.items {
        let (line, text, heredocs) = match item {
            Item::Checkpoint { line } => {
                match df.steps.last_mut() {
                    Some(step) => step.checkpoint = true,
                    None => df.warnings.push(format!("line {line}: `# boat: checkpoint` before any step is ignored")),
                }
                continue;
            }
            Item::Instr { line, text, heredocs } => (line, text, heredocs),
        };
        let (kw, rest) = text.split_once(char::is_whitespace).unwrap_or((&text, ""));
        let kw = kw.to_ascii_uppercase();
        let source = heredoc::source(&text, &heredocs);
        let parsed = parse_instr(&kw, rest.trim(), heredocs, lexed.escape, &mut df.warnings, line);
        let Some(instr) = parsed.map_err(|e| e.with_line(line))? else { continue };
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
        df.steps.push(Step { line, source, instr, checkpoint: false });
    }
    if !seen_from {
        return Err(Error::new("no FROM instruction"));
    }
    Ok(df)
}

/// `escape` only matters for word-processed arguments; RUN/CMD/ENTRYPOINT text goes to the shell as written.
fn parse_instr(
    kw: &str,
    rest: &str,
    heredocs: Vec<Heredoc>,
    escape: char,
    warnings: &mut Vec<String>,
    line: usize,
) -> Result<Option<Instr>> {
    if SKIPPED.contains(&kw) {
        warnings.push(format!("line {line}: {kw} has no effect on a boat VM and is skipped"));
        return Ok(None);
    }
    let (flags, rest) = take_flags(rest);
    let mut warn = |msg: String| warnings.push(format!("line {line}: {msg}"));
    let words_rest = normalize_escape(rest, escape);
    let instr = match kw {
        "FROM" => {
            for (name, _) in &flags {
                warn(format!("FROM --{name} is ignored"));
            }
            Instr::From(parse_from(&words_rest)?)
        }
        "RUN" => parse_run(&flags, rest, heredocs, &mut warn)?,
        "COPY" | "ADD" => parse_copy(kw, &flags, rest, heredocs, escape, &mut warn)?,
        "ENV" => Instr::Env(parse_env(&words_rest)?),
        "ARG" => Instr::Arg(parse_arg(&words_rest)?),
        "WORKDIR" => Instr::Workdir(non_empty(kw, &words_rest)?.to_string()),
        "USER" => Instr::User(non_empty(kw, &words_rest)?.to_string()),
        "SHELL" => Instr::Shell(parse_shell(rest)?),
        "CMD" => Instr::Cmd(cmd_form(non_empty(kw, rest)?)?),
        "ENTRYPOINT" => Instr::Entrypoint(cmd_form(non_empty(kw, rest)?)?),
        _ => return Err(Error::new(format!("unknown instruction `{kw}`"))),
    };
    let flagless =
        matches!(instr, Instr::Env(_) | Instr::Arg(_) | Instr::Workdir(_) | Instr::User(_) | Instr::Shell(_));
    if !flags.is_empty() && flagless {
        return Err(Error::new(format!("{kw} takes no flags")));
    }
    Ok(Some(instr))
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

fn parse_shell(rest: &str) -> Result<Vec<String>> {
    match json_array(rest) {
        Some(argv) if !argv.is_empty() => Ok(argv),
        _ => Err(Error::new("SHELL needs a JSON array, like `SHELL [\"/bin/bash\", \"-c\"]`")),
    }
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
