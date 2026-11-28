//! COPY and ADD: context files, `ADD` archives and URLs, and heredoc files, with their key fields.

use super::Op;
use super::state::{State, join};
use crate::context::{Context, Digest};
use crate::dockerfile::CopySpec;
use crate::key::KeyHasher;
use crate::{Error, Result};
use serde::Serialize;

/// A local `ADD` source that may be a tar: unpacked into `dir` if `tar` can read it, else copied to `file_dest`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Archive {
    pub src: String,
    pub dir: String,
    pub file_dest: String,
}

/// A COPY/ADD file that does not come from the context.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Extra {
    pub dest: String,
    /// Used unless `--chmod` is given.
    pub mode: u32,
    pub payload: Payload,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Payload {
    /// A heredoc body, variables already expanded unless its delimiter was quoted.
    Inline(String),
    Url {
        url: String,
        checksum: Option<String>,
    },
}

pub(super) type Planned = (Op, Option<Digest>, KeyHasher);

pub(super) fn plan_copy(spec: &CopySpec, st: &State, ctx: &Context, mut h: KeyHasher) -> Result<Planned> {
    let kw = if spec.add { "ADD" } else { "COPY" };
    let expanded = spec.srcs.iter().map(|s| st.word(s)).collect::<Result<Vec<_>>>()?;
    let mut paths = Vec::new();
    let mut urls = Vec::new();
    for src in expanded {
        match (url_kind(&src), spec.add) {
            (None, _) => paths.push(src),
            (Some(Url::Http), true) => urls.push(src),
            (Some(Url::Git), true) => {
                return Err(Error::new(format!("ADD from a git repository is not supported (`{src}`)")));
            }
            (Some(Url::Other), true) => return Err(Error::new(format!("ADD only downloads http(s) URLs (`{src}`)"))),
            (Some(_), false) => return Err(Error::new(format!("COPY does not download URLs (`{src}`); use ADD"))),
        }
    }
    let dest = join(&st.workdir, &st.word(&spec.dest)?);
    let chown = spec.chown.as_deref().map(|c| st.word(c)).transpose()?;
    let chmod = spec.chmod.clone();
    if paths.len() + urls.len() + spec.heredocs.len() > 1 && !dest.ends_with('/') {
        return Err(Error::new(format!("{kw} with several sources needs a destination ending in `/`")));
    }
    if spec.checksum.is_some() && urls.len() != 1 {
        return Err(Error::new("ADD --checksum needs exactly one URL source"));
    }

    let digest = ctx.digest(&paths)?;
    let files = ctx.resolve(&paths)?;
    let context = (!paths.is_empty()).then(|| digest.clone());
    h = h.field(kw).field(chown.as_deref().unwrap_or("")).field(chmod.as_deref().unwrap_or(""));
    h = h.field(paths.join("\0")).field(&dest).field(&digest.hex);

    let mut srcs = Vec::new();
    let mut archives = Vec::new();
    for p in paths {
        match ctx.archive(&p)?.filter(|_| spec.add) {
            Some(rel) => {
                let file_dest = into(&dest, rel.rsplit('/').next().unwrap_or(&rel));
                h = h.field("unpack").field(&rel);
                archives.push(Archive { src: rel, dir: dest.trim_end_matches('/').to_string(), file_dest });
            }
            None => srcs.push(p),
        }
    }
    if chmod.is_some() && !archives.is_empty() {
        return Err(Error::new("ADD --chmod is not applied to unpacked archives here; set modes with RUN chmod"));
    }

    let mut extras = Vec::new();
    for doc in &spec.heredocs {
        let content = if doc.quoted { doc.body.clone() } else { st.expand_text(&doc.body)? };
        let dest = into(&dest, &doc.name);
        h = h.field("heredoc").field(&dest).field(&content);
        extras.push(Extra { dest, mode: 0o644, payload: Payload::Inline(content) });
    }
    for url in urls {
        let dest = if dest.ends_with('/') { format!("{dest}{}", url_file_name(&url)?) } else { dest.clone() };
        let sha256 = match &spec.checksum {
            Some(c) => c.clone(),
            None => ctx.downloads().get(&url)?.sha256,
        };
        h = h.field("url").field(&url).field(&dest).field(&sha256);
        let checksum = spec.checksum.clone();
        extras.push(Extra { dest, mode: 0o600, payload: Payload::Url { url, checksum } });
    }
    Ok((Op::Copy { files, srcs, dest, chown, chmod, archives, extras }, context, h))
}

/// `dest/name` when `dest` is a directory (trailing `/`), else `dest` itself.
fn into(dest: &str, name: &str) -> String {
    if dest.ends_with('/') { format!("{dest}{name}") } else { dest.to_string() }
}

enum Url {
    Http,
    Git,
    Other,
}

fn url_kind(src: &str) -> Option<Url> {
    let lower = src.to_ascii_lowercase();
    let git = lower.starts_with("git@") || lower.starts_with("git://") || lower.ends_with(".git");
    match lower.split_once("://") {
        _ if git => Some(Url::Git),
        Some(("http" | "https", _)) => Some(Url::Http),
        Some(_) => Some(Url::Other),
        None => None,
    }
}

/// The last path segment, ignoring query and fragment, which is what Docker names the file.
fn url_file_name(url: &str) -> Result<String> {
    let after_scheme = url.split_once("://").map_or(url, |(_, r)| r);
    let path = after_scheme.split(['?', '#']).next().unwrap_or("");
    match path.split_once('/').map(|(_, p)| p.rsplit('/').next().unwrap_or("")) {
        Some(name) if !name.is_empty() => Ok(name.to_string()),
        _ => {
            Err(Error::new(format!("can't name the file from `{url}`; give a destination file path, not a directory")))
        }
    }
}
