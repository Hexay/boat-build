//! `RUN --mount=type=secret`. A value travels by `boat scp` to tmpfs, moves to `/run/boat-build/secrets/<step>`, and
//! is bind-mounted at its target in a private mount namespace for that one step. It is never on a command line, in a
//! cache key, or on the box's disk, so no snapshot holds it.

use crate::dockerfile::SecretMount;
use crate::plan::Op;
use crate::shell::{REMOTE_DIR, local_temp, split_user, sq, sudo_user};
use crate::{Error, Result};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

/// `--secret id=ID,env=VAR` or `id=ID,src=PATH`, read now so a missing value fails before any box exists.
pub fn read_spec(spec: &str) -> Result<(String, Vec<u8>)> {
    let fields: BTreeMap<_, _> = spec.split(',').filter_map(|p| p.split_once('=')).collect();
    let id = fields.get("id").filter(|v| !v.is_empty());
    let value = match (id, fields.get("env"), fields.get("src")) {
        (Some(_), Some(var), None) => std::env::var_os(var)
            .map(|v| v.into_encoded_bytes())
            .ok_or_else(|| Error::new(format!("--secret {spec}: ${var} is not set")))?,
        (Some(_), None, Some(path)) => std::fs::read(path).map_err(|e| Error::new(format!("--secret {spec}: {e}")))?,
        _ => return Err(Error::new(format!("--secret expects id=ID,env=VAR or id=ID,src=PATH, got `{spec}`"))),
    };
    Ok((id.unwrap().to_string(), value))
}

/// A secret mount of one step whose value was given, and where its value is staged on the box.
pub struct Staged<'a> {
    pub mount: &'a SecretMount,
    pub remote: String,
}

/// The step's mounts that have a value; Docker skips a mount whose secret was not given.
pub fn staged<'a>(index: usize, op: &'a Op, given: &BTreeMap<String, Vec<u8>>) -> Vec<Staged<'a>> {
    let Op::Run { secrets, .. } = op else { return Vec::new() };
    secrets
        .iter()
        .filter(|m| given.contains_key(&m.id))
        .enumerate()
        .map(|(n, mount)| Staged { mount, remote: format!("/dev/shm/boat-build-{index}-{n}") })
        .collect()
}

/// Writes a value to a private local temp file for `boat scp`; the caller removes it.
pub fn local_file(value: &[u8], index: usize, n: usize) -> Result<PathBuf> {
    let path = local_temp(&format!("secret-{index}-{n}"));
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    opts.open(&path)?.write_all(value)?;
    Ok(path)
}

fn dir(index: usize) -> String {
    format!("/run/boat-build/secrets/{index}")
}

fn file(index: usize, n: usize) -> String {
    format!("{}/{n}", dir(index))
}

/// Lines for the step's own script: `env=` secrets, read as the step user from the root-staged files.
pub fn env_lines(index: usize, staged: &[Staged]) -> String {
    staged
        .iter()
        .enumerate()
        .filter_map(|(n, s)| {
            s.mount
                .env
                .as_ref()
                .map(|var| format!("{var}=\"$(cat {})\" || exit 1\nexport {var}\n", sq(&file(index, n))))
        })
        .collect()
}

/// Root scripts `(wrapper, mounter)`: the wrapper stages files and cleans up on every exit; the mounter runs inside
/// `unshare --mount`, binds each file target, then becomes the step user and runs `run_script`.
pub fn scripts(index: usize, user: &str, staged: &[Staged], run_script: &str) -> (String, String) {
    let owner = sq(split_user(user).0);
    let mut wrap = format!("#!/bin/sh\nS={}\n", sq(&dir(index)));
    let mut cleanup = String::from("rm -rf \"$S\"");
    let mut stage = String::from("mkdir -p -m 711 /run/boat-build/secrets && mkdir -m 700 \"$S\" && chown ");
    stage.push_str(&format!("{owner} \"$S\" || exit 1\n"));
    let mut mounter = String::from("#!/bin/sh\n");
    for (n, s) in staged.iter().enumerate() {
        let (src, dst) = (sq(&s.remote), sq(&file(index, n)));
        cleanup.push_str(&format!("; rm -f {src}"));
        stage.push_str(&format!("mv {src} {dst} && chown {owner} {dst} && chmod 400 {dst} || exit 1\n"));
        let target = &s.mount.target;
        if target.is_empty() {
            continue;
        }
        let parent = Path::new(target).parent().and_then(|p| p.to_str()).unwrap_or("/");
        stage.push_str(&format!(
            "[ -e {t} ] || {{ mkdir -p {p} && : > {t} && c{n}=1; }} || exit 1\n",
            t = sq(target),
            p = sq(parent)
        ));
        cleanup.push_str(&format!("; [ -n \"$c{n}\" ] && rm -f {}", sq(target)));
        mounter.push_str(&format!("mount --bind {dst} {} || exit 1\n", sq(target)));
    }
    wrap.push_str(&format!("cleanup() {{ {cleanup}; }}\ntrap cleanup EXIT\ntrap 'exit 130' INT TERM HUP\n{stage}"));
    wrap.push_str(&format!("unshare --mount --propagation private {}\n", sq(&mounter_path(index))));
    mounter.push_str(&format!("exec {} {}\n", sudo_user(user), sq(run_script)));
    (wrap, mounter)
}

pub fn wrapper_path(index: usize) -> String {
    format!("{REMOTE_DIR}/secrets-{index}.sh")
}

pub fn mounter_path(index: usize) -> String {
    format!("{REMOTE_DIR}/mount-{index}.sh")
}
