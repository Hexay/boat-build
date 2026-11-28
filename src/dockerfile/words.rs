use crate::{Error, Result};

pub type Vars<'a> = &'a dyn Fn(&str) -> Option<String>;

/// Splits on unquoted whitespace, removing quotes and escapes and expanding variables when `vars` is set.
pub fn words(input: &str, vars: Option<Vars>) -> Result<Vec<String>> {
    process(input, vars, true)
}

/// One word, with whitespace kept (WORKDIR, USER, ENV legacy form).
pub fn word(input: &str, vars: Option<Vars>) -> Result<String> {
    Ok(process(input, vars, false)?.pop().unwrap_or_default())
}

/// Splits on unquoted whitespace but keeps quotes and escapes, so `word()` can expand each part later.
pub fn split_raw(input: &str) -> Result<Vec<String>> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut chars = input.chars();
    while let Some(ch) = chars.next() {
        match (quote, ch) {
            (_, '\\') if quote != Some('\'') => {
                cur.push(ch);
                if let Some(n) = chars.next() {
                    cur.push(n);
                }
            }
            (None, '\'' | '"') => {
                quote = Some(ch);
                cur.push(ch);
            }
            (Some(q), _) if ch == q => {
                quote = None;
                cur.push(ch);
            }
            (None, _) if ch.is_whitespace() => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            _ => cur.push(ch),
        }
    }
    if quote.is_some() {
        return Err(Error::new("unterminated quote"));
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    Ok(out)
}

/// Escapes a JSON-array element so `word()` returns it literally apart from `$` expansion.
pub fn escape_literal(s: &str) -> String {
    s.chars()
        .flat_map(|ch| match ch {
            '\\' | '\'' | '"' => vec!['\\', ch],
            _ if ch.is_whitespace() => vec!['\\', ch],
            _ => vec![ch],
        })
        .collect()
}

/// Rewrites text written under `# escape=`` ` so `\` word processing reads it the same: `` `x `` → `\x`, `\` → `\\`.
pub fn normalize_escape(input: &str, escape: char) -> String {
    if escape == '\\' {
        return input.to_string();
    }
    let mut out = String::new();
    let mut quote: Option<char> = None;
    let mut chars = input.chars();
    while let Some(ch) = chars.next() {
        match (quote, ch) {
            (Some('\''), '\'') | (Some('"'), '"') => quote = None,
            (Some('\''), _) => {}
            (None, '\'' | '"') => quote = Some(ch),
            (_, '\\') => out.push('\\'),
            (_, _) if ch == escape => {
                out.push('\\');
                out.push(chars.next().unwrap_or(escape));
                continue;
            }
            _ => {}
        }
        out.push(ch);
    }
    out
}

/// Expands `$VAR` and `${…}` in heredoc text, leaving quotes alone; `\$` is a literal `$`.
pub fn expand_vars(input: &str, vars: Vars) -> Result<String> {
    let c: Vec<char> = input.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < c.len() {
        match (c[i], c.get(i + 1)) {
            ('\\', Some('$')) => {
                out.push('$');
                i += 2;
            }
            ('$', _) => i = expand(&c, i, vars, &mut out)?,
            (ch, _) => {
                out.push(ch);
                i += 1;
            }
        }
    }
    Ok(out)
}

/// Docker's word processing: `'…'` is literal, `"…"` honours `\"`, `\\` and `\$` and expands variables,
/// an unquoted `\` escapes the next character. Expansions are not re-split, unlike a POSIX shell.
fn process(input: &str, vars: Option<Vars>, split: bool) -> Result<Vec<String>> {
    let c: Vec<char> = input.chars().collect();
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut started = false;
    let mut i = 0;
    while i < c.len() {
        match c[i] {
            '\'' => {
                started = true;
                i += 1;
                while i < c.len() && c[i] != '\'' {
                    cur.push(c[i]);
                    i += 1;
                }
                if i == c.len() {
                    return Err(Error::new("unterminated single quote"));
                }
                i += 1;
            }
            '"' => {
                started = true;
                i += 1;
                loop {
                    match c.get(i) {
                        None => return Err(Error::new("unterminated double quote")),
                        Some('"') => break,
                        Some('\\') if matches!(c.get(i + 1), Some('"' | '\\' | '$')) => {
                            cur.push(c[i + 1]);
                            i += 2;
                        }
                        Some('$') if vars.is_some() => i = expand(&c, i, vars.unwrap(), &mut cur)?,
                        Some(&ch) => {
                            cur.push(ch);
                            i += 1;
                        }
                    }
                }
                i += 1;
            }
            '\\' => {
                started = true;
                cur.push(*c.get(i + 1).unwrap_or(&'\\'));
                i += 2;
            }
            '$' if vars.is_some() => {
                started = true;
                i = expand(&c, i, vars.unwrap(), &mut cur)?;
            }
            ch if split && ch.is_whitespace() => {
                if started {
                    out.push(std::mem::take(&mut cur));
                    started = false;
                }
                i += 1;
            }
            ch => {
                started = true;
                cur.push(ch);
                i += 1;
            }
        }
    }
    if started {
        out.push(cur);
    }
    Ok(out)
}

fn is_name_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_'
}

/// Expands the variable at `c[i] == '$'` into `out`; returns the index after it.
fn expand(c: &[char], i: usize, vars: Vars, out: &mut String) -> Result<usize> {
    match c.get(i + 1) {
        Some('{') => {
            let start = i + 2;
            let mut depth = 1;
            let mut j = start;
            while j < c.len() {
                match c[j] {
                    '{' => depth += 1,
                    '}' => {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    _ => {}
                }
                j += 1;
            }
            if j == c.len() {
                return Err(Error::new("unterminated `${`"));
            }
            let body: String = c[start..j].iter().collect();
            out.push_str(&braced(&body, vars)?);
            Ok(j + 1)
        }
        Some(&ch) if ch.is_ascii_alphabetic() || ch == '_' => {
            let mut j = i + 1;
            while j < c.len() && is_name_char(c[j]) {
                j += 1;
            }
            let name: String = c[i + 1..j].iter().collect();
            out.push_str(&vars(&name).unwrap_or_default());
            Ok(j)
        }
        _ => {
            out.push('$');
            Ok(i + 1)
        }
    }
}

fn braced(body: &str, vars: Vars) -> Result<String> {
    let name_len = body.find(|ch: char| !is_name_char(ch)).unwrap_or(body.len());
    let (name, rest) = body.split_at(name_len);
    if name.is_empty() {
        return Err(Error::new(format!("bad substitution `${{{body}}}`")));
    }
    let val = vars(name);
    let alt = |w: &str| word(w, Some(vars));
    let set = val.is_some();
    let non_empty = val.as_deref().is_some_and(|v| !v.is_empty());
    Ok(match rest {
        "" => val.unwrap_or_default(),
        _ if rest.starts_with(":-") => {
            if non_empty {
                val.unwrap()
            } else {
                alt(&rest[2..])?
            }
        }
        _ if rest.starts_with(":+") => {
            if non_empty {
                alt(&rest[2..])?
            } else {
                String::new()
            }
        }
        _ if rest.starts_with('-') => {
            if set {
                val.unwrap()
            } else {
                alt(&rest[1..])?
            }
        }
        _ if rest.starts_with('+') => {
            if set {
                alt(&rest[1..])?
            } else {
                String::new()
            }
        }
        _ => return Err(Error::new(format!("unsupported substitution `${{{body}}}`"))),
    })
}
