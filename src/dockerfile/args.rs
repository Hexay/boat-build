//! Argument helpers shared by the instruction parsers.

use super::instr::CmdForm;
use crate::{Error, Result};

pub type Flags = Vec<(String, String)>;

/// Leading `--name=value` / `--name` tokens.
pub fn take_flags(mut rest: &str) -> (Flags, &str) {
    let mut flags = Vec::new();
    while let Some(after) = rest.strip_prefix("--") {
        let end = after.find(char::is_whitespace).unwrap_or(after.len());
        let (name, value) = after[..end].split_once('=').unwrap_or((&after[..end], ""));
        flags.push((name.to_ascii_lowercase(), value.to_string()));
        rest = after[end..].trim_start();
    }
    (flags, rest)
}

pub fn non_empty<'a>(kw: &str, rest: &'a str) -> Result<&'a str> {
    if rest.is_empty() { Err(Error::new(format!("{kw} needs an argument"))) } else { Ok(rest) }
}

/// JSON array → exec form; anything else (including invalid JSON) is shell form, as in Docker.
pub fn cmd_form(rest: &str) -> Result<CmdForm> {
    let t = rest.trim();
    if let Some(parts) = json_array(t) {
        return Ok(CmdForm::Exec(parts));
    }
    if t.is_empty() {
        return Err(Error::new("missing command"));
    }
    Ok(CmdForm::Shell(t.to_string()))
}

pub fn json_array(t: &str) -> Option<Vec<String>> {
    t.starts_with('[').then(|| serde_json::from_str::<Vec<String>>(t).ok()).flatten()
}
