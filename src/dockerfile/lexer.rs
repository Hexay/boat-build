use crate::{Error, Result};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    /// A logical instruction line: continuations joined, starting at physical line `line`.
    Instr { line: usize, text: String },
    /// A `# boat: checkpoint` comment.
    Checkpoint { line: usize },
}

pub fn is_checkpoint_comment(comment: &str) -> bool {
    let body = comment.trim_start_matches('#').trim();
    let Some((ns, rest)) = body.split_once(':') else { return false };
    ns.trim().eq_ignore_ascii_case("boat") && rest.trim().eq_ignore_ascii_case("checkpoint")
}

/// Splits a Dockerfile into logical lines. Comment and blank lines inside a continuation are dropped,
/// as Docker does; a trailing `\` joins the next line with the newline removed.
pub fn lex(src: &str) -> Result<Vec<Item>> {
    let mut items = Vec::new();
    let mut pending: Option<(usize, String)> = None;
    let mut in_directives = true;

    for (i, raw) in src.lines().enumerate() {
        let no = i + 1;
        let trimmed = raw.trim();

        if pending.is_none() {
            if trimmed.is_empty() {
                continue;
            }
            if trimmed.starts_with('#') {
                if in_directives {
                    check_directive(trimmed, no)?;
                }
                if is_checkpoint_comment(trimmed) {
                    items.push(Item::Checkpoint { line: no });
                }
                continue;
            }
        } else if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        in_directives = false;

        let (body, continues) = match raw.trim_end().strip_suffix('\\') {
            Some(b) => (b, true),
            None => (raw.trim_end(), false),
        };
        match &mut pending {
            Some((_, text)) => text.push_str(body),
            None => pending = Some((no, body.trim_start().to_string())),
        }
        if !continues {
            let (line, text) = pending.take().expect("pending set above");
            items.push(Item::Instr { line, text: text.trim().to_string() });
        }
    }
    if let Some((line, text)) = pending {
        items.push(Item::Instr { line, text: text.trim().to_string() });
    }
    Ok(items)
}

fn check_directive(comment: &str, line: usize) -> Result<()> {
    let body = comment.trim_start_matches('#').trim();
    let Some((name, value)) = body.split_once('=') else { return Ok(()) };
    if name.trim().eq_ignore_ascii_case("escape") && value.trim() != "\\" {
        return Err(Error::at(line, "the `escape` parser directive is not supported; boat-build only uses `\\`"));
    }
    Ok(())
}
