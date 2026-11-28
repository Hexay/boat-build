//! Remote commands for each step. Scripts travel base64-encoded inside the exec command, so no RUN text is
//! ever re-quoted; they land in `/tmp/boat-build`, which snapshots do not keep.

use crate::context::Context;
use crate::dockerfile::CmdForm;
use crate::plan::{Op, Plan};
use crate::{Error, Result};
use base64::Engine;
use std::collections::BTreeMap;
use std::path::Path;

pub const REMOTE_DIR: &str = "/tmp/boat-build";

/// POSIX single-quoting.
pub fn sq(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// A command that writes `content` to `path` as root with `mode`, without quoting `content`.
fn install(path: &str, content: &str, mode: &str) -> String {
    let b64 = base64::engine::general_purpose::STANDARD.encode(content);
    format!(
        "sudo mkdir -p {dir} && echo {b64} | base64 -d | sudo tee {p} >/dev/null && sudo chmod {mode} {p}",
        dir = sq(Path::new(path).parent().and_then(|p| p.to_str()).unwrap_or("/")),
        p = sq(path),
    )
}

fn exports(env: &BTreeMap<String, String>) -> String {
    env.iter().map(|(k, v)| format!("export {k}={}\n", sq(v))).collect()
}

/// Docker runs shell-form RUN as `/bin/sh -c`; exec form runs the argv directly.
pub fn run(index: usize, op: &Op) -> Result<String> {
    let Op::Run { cmd, env, user, workdir, .. } = op else { return Err(Error::new("run() needs a RUN op")) };
    let exec = match cmd {
        CmdForm::Shell(s) => format!("exec /bin/sh -c {}", sq(s)),
        CmdForm::Exec(argv) => format!("exec {}", argv.iter().map(|a| sq(a)).collect::<Vec<_>>().join(" ")),
    };
    let script = format!("#!/bin/sh\ncd {} || exit 1\n{}{exec}\n", sq(workdir), exports(env));
    let path = format!("{REMOTE_DIR}/run-{index}.sh");
    Ok(format!("{} && sudo -H -u {} {}", install(&path, &script, "755"), sq(user), sq(&path)))
}

pub fn workdir(path: &str) -> String {
    format!("sudo mkdir -p {}", sq(path))
}

pub fn copy_remote_tar(index: usize) -> String {
    format!("{REMOTE_DIR}/copy-{index}.tar")
}

/// Unpacks the step's tar at `/` as root; owner and mode come from the tar headers (see `copy_tar`).
pub fn copy_extract(index: usize) -> String {
    let tar = sq(&copy_remote_tar(index));
    format!("sudo tar -xf {tar} -C / --same-owner --same-permissions && rm -f {tar}")
}

pub fn prepare_remote_dir() -> String {
    format!("mkdir -p {REMOTE_DIR}")
}

/// Builds the COPY archive locally, entries at their destination paths. `--chown` becomes the entries' user and
/// group names, `--chmod` their mode; otherwise files are root-owned with their context mode, as in Docker.
pub fn copy_tar(ctx: &Context, op: &Op, out: &Path) -> Result<usize> {
    let Op::Copy { srcs, dest, chown, chmod, .. } = op else { return Err(Error::new("copy_tar() needs a COPY op")) };
    let map = ctx.copy_map(srcs, dest)?;
    let (user, group) = match chown.as_deref() {
        Some(c) => c.split_once(':').map(|(u, g)| (u.to_string(), g.to_string())).unwrap_or((c.to_string(), c.to_string())),
        None => ("root".into(), "root".into()),
    };
    let mode = chmod.as_deref().map(|m| u32::from_str_radix(m, 8)).transpose().map_err(|_| Error::new("bad --chmod"))?;
    let mut tar = tar::Builder::new(std::fs::File::create(out)?);
    tar.follow_symlinks(false);
    for (rel, dst) in &map {
        let src = ctx.root().join(rel);
        let meta = std::fs::symlink_metadata(&src)?;
        let mut header = tar::Header::new_gnu();
        header.set_metadata(&meta);
        header.set_uid(0);
        header.set_gid(0);
        header.set_username(&user).map_err(|e| Error::new(format!("--chown user: {e}")))?;
        header.set_groupname(&group).map_err(|e| Error::new(format!("--chown group: {e}")))?;
        if let Some(m) = mode {
            header.set_mode(m);
        }
        let path = dst.trim_start_matches('/');
        if meta.file_type().is_symlink() {
            tar.append_link(&mut header, path, std::fs::read_link(&src)?)?;
        } else {
            tar.append_data(&mut header, path, std::fs::File::open(&src)?)?;
        }
    }
    tar.finish()?;
    Ok(map.len())
}

/// Written at the end of every build: the final ENV for login shells, and a manifest for traceability.
pub fn finalize(plan: &Plan, version: &str) -> String {
    let env = plan.steps.iter().fold(BTreeMap::new(), |mut acc, s| {
        if let Op::Env { vars } = &s.op {
            acc.extend(vars.iter().cloned());
        }
        acc
    });
    let manifest = serde_json::json!({
        "tool": "boat-build",
        "version": version,
        "project": plan.project,
        "key": plan.steps.last().map(|s| s.key.as_str()),
        "snapshot": plan.final_snapshot(),
    });
    let profile = "[ -r /etc/boat-build/env.sh ] && . /etc/boat-build/env.sh\n";
    [
        install("/etc/boat-build/env.sh", &exports(&env), "644"),
        install("/etc/profile.d/boat-build.sh", profile, "644"),
        install("/etc/boat-build/manifest.json", &manifest.to_string(), "644"),
        format!("{} | sudo tee /etc/boat-build/base-fingerprint >/dev/null", FINGERPRINT),
        format!("sudo rm -rf {REMOTE_DIR}"),
        "sync".into(),
    ]
    .join(" && ")
}

/// See docs/plan.md, spike S1. Excludes /opt/ascii-agent, which upgrades itself.
const FINGERPRINT: &str = "{ cat /etc/hetzner-build 2>/dev/null; dpkg-query -W -f='${Package} ${Version}\\n'; \
    sudo awk '{print $2}' /var/log/ascii-hardening.log 2>/dev/null | sort -u; uname -r; } | sha256sum | cut -c1-64";
