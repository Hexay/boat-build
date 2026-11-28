use super::heredoc;
use super::instr::Heredoc;
use crate::{Error, Result};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    /// A logical instruction line: continuations joined, starting at physical line `line`.
    Instr { line: usize, text: String, heredocs: Vec<Heredoc> },
    /// A `# boat: checkpoint` comment.
    Checkpoint { line: usize },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lexed {
    /// From `# escape=`: `\` (default) or `` ` ``.
    pub escape: char,
    pub items: Vec<Item>,
}

pub fn is_checkpoint_comment(comment: &str) -> bool {
    let body = comment.trim_start_matches('#').trim();
    let Some((ns, rest)) = body.split_once(':') else { return false };
    ns.trim().eq_ignore_ascii_case("boat") && rest.trim().eq_ignore_ascii_case("checkpoint")
}

/// Splits a Dockerfile into logical lines. Comment and blank lines inside a continuation are dropped,
/// as Docker does; a trailing escape character joins the next line with the newline removed. Heredoc
/// bodies follow the line that opens them.
pub fn lex(src: &str) -> Result<Lexed> {
    let lines: Vec<&str> = src.lines().collect();
    let mut items = Vec::new();
    let mut escape = '\\';
    let mut in_directives = true;
    let mut i = 0;

    while i < lines.len() {
        let no = i + 1;
        let trimmed = lines[i].trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            i += 1;
            match directive(trimmed).filter(|_| in_directives) {
                Some((name, value)) if name == "escape" => escape = escape_char(&value, no)?,
                Some(_) => {}
                None => in_directives = false,
            }
            if is_checkpoint_comment(trimmed) {
                items.push(Item::Checkpoint { line: no });
            }
            continue;
        }
        in_directives = false;

        let mut text = String::new();
        loop {
            let raw = lines[i].trim_end();
            i += 1;
            let (body, continues) = raw.strip_suffix(escape).map_or((raw, false), |b| (b, true));
            text.push_str(if text.is_empty() { body.trim_start() } else { body });
            while continues && lines.get(i).is_some_and(|l| is_blank_or_comment(l)) {
                i += 1;
            }
            if !continues || i == lines.len() {
                break;
            }
        }
        let text = text.trim().to_string();
        let heredocs =
            heredoc::markers(&text).iter().map(|m| heredoc::read(&lines, &mut i, m, no)).collect::<Result<_>>()?;
        items.push(Item::Instr { line: no, text, heredocs });
    }
    Ok(Lexed { escape, items })
}

fn is_blank_or_comment(line: &str) -> bool {
    let t = line.trim();
    t.is_empty() || t.starts_with('#')
}

/// `# name=value` with a one-word name; Docker reads these only before the first other line.
fn directive(comment: &str) -> Option<(String, String)> {
    let (name, value) = comment.strip_prefix('#')?.split_once('=')?;
    let name = name.trim();
    let word = !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric());
    word.then(|| (name.to_ascii_lowercase(), value.trim().to_string()))
}

fn escape_char(value: &str, line: usize) -> Result<char> {
    match value {
        "\\" => Ok('\\'),
        "`" => Ok('`'),
        v => Err(Error::at(line, format!("the `escape` directive must be `\\` or `` ` ``, got `{v}`"))),
    }
}
