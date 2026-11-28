use super::args::{Flags, json_array};
use super::heredoc::marker;
use super::instr::{CopySpec, Heredoc, Instr};
use super::words::{escape_literal, normalize_escape, split_raw};
use crate::{Error, Result};

pub fn parse_copy(
    kw: &str,
    flags: &Flags,
    rest: &str,
    heredocs: Vec<Heredoc>,
    escape: char,
    warn: &mut impl FnMut(String),
) -> Result<Instr> {
    let add = kw == "ADD";
    let (mut chown, mut chmod, mut checksum) = (None, None, None);
    for (name, value) in flags {
        match name.as_str() {
            "chown" => chown = Some(normalize_escape(value, escape)),
            "chmod" => chmod = Some(value.clone()),
            "checksum" if add => checksum = Some(parse_checksum(value)?),
            "from" => return Err(Error::new(format!("{kw} --from needs multi-stage builds, which are not supported"))),
            "link" => warn(format!("{kw} --link is ignored")),
            _ => return Err(Error::new(format!("unsupported flag {kw} --{name}"))),
        }
    }
    let mut args = match json_array(rest.trim()) {
        Some(parts) => parts.iter().map(|p| escape_literal(p)).collect(),
        None => split_raw(&normalize_escape(rest, escape))?,
    };
    if args.len() < 2 {
        return Err(Error::new(format!("{kw} needs at least one source and a destination")));
    }
    let dest = args.pop().unwrap();
    let mut docs = heredocs.into_iter();
    let (mut srcs, mut inline) = (Vec::new(), Vec::new());
    for arg in args {
        match marker(&arg).and(docs.next()) {
            Some(doc) => inline.push(doc),
            None => srcs.push(arg),
        }
    }
    Ok(Instr::Copy(CopySpec { srcs, heredocs: inline, dest, chown, chmod, checksum, add }))
}

fn parse_checksum(value: &str) -> Result<String> {
    match value.split_once(':') {
        Some((algo, hex))
            if algo.eq_ignore_ascii_case("sha256") && hex.len() == 64 && hex.chars().all(|c| c.is_ascii_hexdigit()) =>
        {
            Ok(hex.to_ascii_lowercase())
        }
        _ => Err(Error::new(format!("ADD --checksum must be `sha256:<64 hex digits>`, got `{value}`"))),
    }
}
