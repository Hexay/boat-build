//! BuildKit heredocs (`<<EOF`, `<<-EOF`, `<<'EOF'`) for RUN, COPY and ADD.

use super::instr::Heredoc;
use super::words::{split_raw, word};
use crate::{Error, Result};

const TAKES_HEREDOCS: &[&str] = &["RUN", "COPY", "ADD"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Marker {
    pub name: String,
    pub quoted: bool,
    pub strip_tabs: bool,
}

/// A raw word (quotes kept) that opens a heredoc: optional fd digits, `<<`, optional `-`, then the delimiter.
pub fn marker(raw: &str) -> Option<Marker> {
    let s = raw.trim_start_matches(|c: char| c.is_ascii_digit()).strip_prefix("<<")?;
    let (strip_tabs, s) = s.strip_prefix('-').map_or((false, s), |r| (true, r));
    if s.is_empty() || s.contains('<') {
        return None;
    }
    let name = word(s, None).ok().filter(|n| !n.is_empty())?;
    Some(Marker { name, quoted: s.contains(['\'', '"', '\\']), strip_tabs })
}

/// The heredocs an instruction line opens, in order; none for instructions that take no heredocs.
pub fn markers(text: &str) -> Vec<Marker> {
    let Ok(words) = split_raw(text) else { return Vec::new() };
    match words.split_first() {
        Some((kw, rest)) if TAKES_HEREDOCS.contains(&kw.to_ascii_uppercase().as_str()) => {
            rest.iter().filter_map(|w| marker(w)).collect()
        }
        _ => Vec::new(),
    }
}

/// Consumes body lines from `lines[*i..]` up to and including the delimiter line.
pub fn read(lines: &[&str], i: &mut usize, m: &Marker, line: usize) -> Result<Heredoc> {
    let mut body = String::new();
    while let Some(raw) = lines.get(*i) {
        *i += 1;
        let l = if m.strip_tabs { raw.trim_start_matches('\t') } else { raw };
        if l.trim_end() == m.name {
            return Ok(Heredoc { name: m.name.clone(), quoted: m.quoted, body });
        }
        body.push_str(l);
        body.push('\n');
    }
    Err(Error::at(line, format!("heredoc `<<{}` has no closing `{}` line", m.name, m.name)))
}

/// The step source with its heredocs appended as written, so an edit to a body changes the key.
pub fn source(text: &str, heredocs: &[Heredoc]) -> String {
    heredocs.iter().fold(text.to_string(), |acc, h| format!("{acc}\n{}{}", h.body, h.name))
}
