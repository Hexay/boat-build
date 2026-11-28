//! Remote commands for each step (shell text helpers in `shell`).

mod copy;

pub use copy::{copy_extract, copy_remote_tar, copy_tar};

use crate::plan::{Op, Plan};
use crate::secrets::{self, Staged};
use crate::shell::{REMOTE_DIR, exports, install, script, split_user, sq, sudo_user};
use crate::{Error, Result, systemd};
use std::collections::BTreeMap;

/// A RUN step; with secrets, it runs through the root wrapper in `secrets`.
pub fn run(index: usize, op: &Op, staged: &[Staged]) -> Result<String> {
    let Op::Run { cmd, env, user, workdir, .. } = op else { return Err(Error::new("run() needs a RUN op")) };
    let path = format!("{REMOTE_DIR}/run-{index}.sh");
    let user_script = install(&path, &script(workdir, env, &secrets::env_lines(index, staged), cmd), "755");
    if staged.is_empty() {
        return Ok(format!("{user_script} && {} {}", sudo_user(user), sq(&path)));
    }
    let (wrapper, mounter) = secrets::scripts(index, user, staged, &path);
    let (wp, mp) = (secrets::wrapper_path(index), secrets::mounter_path(index));
    Ok(format!(
        "{user_script} && {} && {} && sudo {}",
        install(&mp, &mounter, "700"),
        install(&wp, &wrapper, "700"),
        sq(&wp)
    ))
}

/// As in BuildKit, a directory WORKDIR creates belongs to the current USER.
pub fn workdir(path: &str, user: &str) -> String {
    let p = sq(path);
    match split_user(user) {
        ("root", _) => format!("sudo mkdir -p {p}"),
        (u, g) => format!(
            "[ -d {p} ] || {{ sudo mkdir -p {p} && sudo chown {}{} {p}; }}",
            sq(u),
            g.map(|g| format!(":{}", sq(g))).unwrap_or_default()
        ),
    }
}

/// boat keeps every streaming exec's stdout/stderr in `~/.ascii/processes`, which snapshots keep (spike S9), so the
/// build's own logs are removed before each save. The folder only exists once a streaming exec has run.
pub fn scrub_exec_logs() -> String {
    "rm -rf \"$HOME/.ascii/processes\"".into()
}

pub fn prepare_remote_dir() -> String {
    format!("mkdir -p {REMOTE_DIR}")
}

/// Written at the end of every build: the final ENV for login shells, the CMD unit, and a manifest.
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
        "chain": plan.steps.iter().map(|s| s.snapshot.as_str()).collect::<Vec<_>>(),
        "start": plan.start.as_ref().map(|_| systemd::UNIT),
    });
    let profile = "[ -r /etc/boat-build/env.sh ] && . /etc/boat-build/env.sh\n";
    let mut cmds = vec![
        install("/etc/boat-build/env.sh", &exports(&env), "644"),
        install("/etc/profile.d/boat-build.sh", profile, "644"),
        install("/etc/boat-build/manifest.json", &manifest.to_string(), "644"),
    ];
    if let Some(start) = &plan.start {
        cmds.extend(systemd::install_commands(&plan.project, start));
    }
    cmds.extend([
        format!("{FINGERPRINT} | sudo tee /etc/boat-build/base-fingerprint >/dev/null"),
        format!("sudo rm -rf {REMOTE_DIR}"),
        "sync".into(),
    ]);
    cmds.join(" && ")
}

/// See docs/plan.md, spike S1. Excludes /opt/ascii-agent, which upgrades itself.
const FINGERPRINT: &str = "{ cat /etc/hetzner-build 2>/dev/null; dpkg-query -W -f='${Package} ${Version}\\n'; \
    sudo awk '{print $2}' /var/log/ascii-hardening.log 2>/dev/null | sort -u; uname -r; } | sha256sum | cut -c1-64";
