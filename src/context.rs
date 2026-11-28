use crate::fetch::{Downloads, Fetcher};
use crate::key::{KeyHasher, sha256_hex_reader};
use crate::{Error, Result};
use globset::{GlobBuilder, GlobMatcher};
use serde::Serialize;
use std::cell::OnceCell;
use std::io::Read;
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

#[cfg(unix)]
fn mode(meta: &std::fs::Metadata) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    meta.permissions().mode() & 0o7777
}

/// Windows has no permission bits: files hash as 0644 (0444 if read-only), so keys differ from a Unix checkout of
/// the same tree, and COPY drops the executable bit (use `--chmod`).
#[cfg(not(unix))]
fn mode(meta: &std::fs::Metadata) -> u32 {
    if meta.permissions().readonly() { 0o444 } else { 0o644 }
}

/// The build context directory, filtered by `.dockerignore` (Docker semantics: last match wins, `!` re-includes).
pub struct Context {
    root: PathBuf,
    rules: Vec<Rule>,
    files: OnceCell<Vec<String>>,
    downloads: Downloads,
}

struct Rule {
    path: GlobMatcher,
    below: GlobMatcher,
    exclude: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Digest {
    pub hex: String,
    pub files: usize,
    pub bytes: u64,
}

impl Context {
    pub fn open(root: &Path) -> Result<Context> {
        let root = root.canonicalize().map_err(|e| Error::new(format!("context {}: {e}", root.display())))?;
        let ignore = match std::fs::read_to_string(root.join(".dockerignore")) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(e.into()),
        };
        Ok(Context { root, rules: parse_ignore(&ignore)?, files: OnceCell::new(), downloads: Downloads::http() })
    }

    /// Replaces how `ADD <url>` downloads (tests use a fake).
    pub fn with_fetcher(mut self, fetcher: Fetcher) -> Self {
        self.downloads = Downloads::new(fetcher);
        self
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn downloads(&self) -> &Downloads {
        &self.downloads
    }

    /// The context path of `src` if it names one file that starts like a tar: plain (`ustar`), or gzip, bzip2 or xz,
    /// Docker's ADD formats. A compressed file is only a candidate; the box unpacks it only if `tar` can list it.
    pub fn archive(&self, src: &str) -> Result<Option<String>> {
        let src = clean_src(src)?;
        let path = self.root.join(&src);
        if src.contains(['*', '?', '['])
            || !self.files()?.contains(&src)
            || !std::fs::symlink_metadata(&path)?.is_file()
        {
            return Ok(None);
        }
        let mut head = Vec::with_capacity(262);
        std::fs::File::open(&path)?.take(262).read_to_end(&mut head)?;
        let compressed = [&b"\x1f\x8b"[..], b"BZh", b"\xfd7zXZ\x00"].iter().any(|m| head.starts_with(m));
        Ok((compressed || head.get(257..262) == Some(&b"ustar"[..])).then_some(src))
    }

    pub fn is_ignored(&self, rel: &str) -> bool {
        self.rules.iter().fold(
            false,
            |ignored, r| {
                if r.path.is_match(rel) || r.below.is_match(rel) { r.exclude } else { ignored }
            },
        )
    }

    /// Context-relative file paths matched by COPY sources, sorted and deduplicated.
    pub fn resolve(&self, srcs: &[String]) -> Result<Vec<String>> {
        let all = self.files()?;
        let mut out = Vec::new();
        for src in srcs {
            let src = clean_src(src)?;
            let before = out.len();
            if src.is_empty() {
                out.extend(all.iter().cloned());
            } else if src.contains(['*', '?', '[']) {
                let m = glob(&src)?;
                out.extend(all.iter().filter(|f| ancestors(f).any(|a| m.is_match(a))).cloned());
            } else {
                let prefix = format!("{src}/");
                out.extend(all.iter().filter(|f| **f == src || f.starts_with(&prefix)).cloned());
            }
            if out.len() == before {
                return Err(Error::new(format!("COPY source `{src}` matches no files (after .dockerignore)")));
            }
        }
        out.sort();
        out.dedup();
        Ok(out)
    }

    /// (context path, absolute destination) per file, with Docker's COPY rules: a directory source copies its
    /// contents; a lone file source with a destination not ending in `/` is renamed to the destination.
    pub fn copy_map(&self, srcs: &[String], dest: &str) -> Result<Vec<(String, String)>> {
        let into_dir = dest.ends_with('/');
        let dir = dest.trim_end_matches('/');
        let all = self.files()?;
        let mut out = Vec::new();
        for raw in srcs {
            let src = clean_src(raw)?;
            let matcher = if src.contains(['*', '?', '[']) { Some(glob(&src)?) } else { None };
            let prefix = format!("{src}/");
            let mut mapped: Vec<(String, String)> = Vec::new();
            for f in all {
                let anchor = if src.is_empty() {
                    Some("")
                } else if let Some(m) = &matcher {
                    ancestors(f).filter(|a| m.is_match(a)).last()
                } else if *f == src || f.starts_with(&prefix) {
                    Some(src.as_str())
                } else {
                    None
                };
                let Some(anchor) = anchor else { continue };
                let rel =
                    if anchor == f { f.rsplit('/').next().unwrap() } else { f[anchor.len()..].trim_start_matches('/') };
                mapped.push((f.clone(), format!("{dir}/{rel}")));
            }
            if mapped.is_empty() {
                return Err(Error::new(format!("COPY source `{src}` matches no files (after .dockerignore)")));
            }
            let single_file = mapped.len() == 1 && mapped[0].0 == src;
            if single_file && srcs.len() == 1 && !into_dir {
                mapped[0].1 = dir.to_string();
            } else if !into_dir && (srcs.len() > 1 || src.contains(['*', '?', '['])) {
                return Err(Error::new("COPY with several sources or a glob needs a destination ending in `/`"));
            }
            out.extend(mapped);
        }
        Ok(out)
    }

    pub fn digest(&self, srcs: &[String]) -> Result<Digest> {
        let files = self.resolve(srcs)?;
        let mut h = KeyHasher::new("boat-build/context/v1");
        let mut bytes = 0;
        let mut buf = vec![0u8; 64 * 1024];
        for rel in &files {
            let path = self.root.join(rel);
            let meta = std::fs::symlink_metadata(&path)?;
            h = h.field(rel).field(format!("{:o}", mode(&meta)));
            h = if meta.file_type().is_symlink() {
                h.field("link").field(std::fs::read_link(&path)?.as_os_str().as_encoded_bytes())
            } else {
                bytes += meta.len();
                h.field("file").field(sha256_hex_reader(std::fs::File::open(&path)?, &mut buf)?)
            };
        }
        Ok(Digest { hex: h.finish(), files: files.len(), bytes })
    }

    fn files(&self) -> Result<&Vec<String>> {
        if let Some(f) = self.files.get() {
            return Ok(f);
        }
        let can_prune = self.rules.iter().all(|r| r.exclude);
        let mut files = Vec::new();
        let mut walk = WalkDir::new(&self.root).follow_links(false).sort_by_file_name().into_iter();
        while let Some(entry) = walk.next() {
            let entry = entry.map_err(|e| Error::new(format!("reading context: {e}")))?;
            let rel = entry.path().strip_prefix(&self.root).expect("walk stays under root");
            // Joined with `/` on every OS: matching, keys and tar paths all use Docker's separator.
            let parts: Option<Vec<&str>> = rel.components().map(|c| c.as_os_str().to_str()).collect();
            let Some(rel) = parts.map(|p| p.join("/")) else {
                return Err(Error::new(format!("non-UTF-8 path in context: {}", rel.display())));
            };
            if rel.is_empty() {
                continue;
            }
            let ignored = self.is_ignored(&rel);
            if entry.file_type().is_dir() {
                if ignored && can_prune {
                    walk.skip_current_dir();
                }
            } else if !ignored {
                files.push(rel);
            }
        }
        Ok(self.files.get_or_init(|| files))
    }
}

fn parse_ignore(text: &str) -> Result<Vec<Rule>> {
    let mut rules = Vec::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let (exclude, pat) = match line.strip_prefix('!') {
            Some(p) => (false, p.trim()),
            None => (true, line),
        };
        let pat = pat.trim_start_matches("./").trim_start_matches('/').trim_end_matches('/');
        if pat.is_empty() {
            continue;
        }
        rules.push(Rule { path: glob(pat)?, below: glob(&format!("{pat}/**"))?, exclude });
    }
    Ok(rules)
}

fn glob(pat: &str) -> Result<GlobMatcher> {
    GlobBuilder::new(pat)
        .literal_separator(true)
        .build()
        .map(|g| g.compile_matcher())
        .map_err(|e| Error::new(format!("bad pattern `{pat}`: {e}")))
}

/// `./a/b/` → `a/b`; `.` → ``; rejects paths that leave the context.
fn clean_src(src: &str) -> Result<String> {
    let mut parts = Vec::new();
    for part in src.split('/') {
        match part {
            "" | "." => {}
            ".." => return Err(Error::new(format!("COPY source `{src}` is outside the build context"))),
            p => parts.push(p),
        }
    }
    Ok(parts.join("/"))
}

/// `a/b/c` → `a/b/c`, `a/b`, `a`.
fn ancestors(rel: &str) -> impl Iterator<Item = &str> {
    std::iter::successors(Some(rel), |p| p.rfind('/').map(|i| &p[..i]))
}
