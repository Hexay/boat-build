//! POSIX shell text for the box. Scripts travel base64-encoded inside the exec command, so no Dockerfile text is
//! ever re-quoted.

use crate::dockerfile::CmdForm;
use base64::Engine;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Per-build scratch on the box; snapshots do not keep `/tmp`.
pub const REMOTE_DIR: &str = "/tmp/boat-build";

/// A fresh local temp path for a file bound for `boat scp`, unique across concurrent builds in one process.
pub fn local_temp(name: &str) -> std::path::PathBuf {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("boat-build-{}-{seq}-{name}", std::process::id()))
}

/// POSIX single-quoting.
pub fn sq(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// A command that writes `content` to `path` as root with `mode`, without quoting `content`.
pub fn install(path: &str, content: &str, mode: &str) -> String {
    let b64 = base64::engine::general_purpose::STANDARD.encode(content);
    format!(
        "sudo mkdir -p {dir} && echo {b64} | base64 -d | sudo tee {p} >/dev/null && sudo chmod {mode} {p}",
        dir = sq(Path::new(path).parent().and_then(|p| p.to_str()).unwrap_or("/")),
        p = sq(path),
    )
}

pub fn exports(env: &BTreeMap<String, String>) -> String {
    env.iter().map(|(k, v)| format!("export {k}={}\n", sq(v))).collect()
}

/// `cd`, exports, `extra`, then the command: shell form as `/bin/sh -c` like Docker, exec form as the argv itself,
/// a script as a temporary executable file.
pub fn script(workdir: &str, env: &BTreeMap<String, String>, extra: &str, cmd: &CmdForm) -> String {
    let exec = match cmd {
        CmdForm::Shell(s) => format!("exec /bin/sh -c {}", sq(s)),
        CmdForm::Exec(argv) => format!("exec {}", argv.iter().map(|a| sq(a)).collect::<Vec<_>>().join(" ")),
        CmdForm::Script(body) => format!(
            "f=$(mktemp) && echo {} | base64 -d > \"$f\" && chmod 700 \"$f\" || exit 1\n\"$f\"; rc=$?\nrm -f \"$f\"\nexit $rc",
            base64::engine::general_purpose::STANDARD.encode(body)
        ),
    };
    format!("#!/bin/sh\ncd {} || exit 1\n{}{extra}{exec}\n", sq(workdir), exports(env))
}

/// A Dockerfile `USER`, which may be `user` or `user:group`.
pub fn split_user(user: &str) -> (&str, Option<&str>) {
    match user.split_once(':') {
        Some((u, g)) => (u, Some(g)),
        None => (user, None),
    }
}

pub fn sudo_user(user: &str) -> String {
    match split_user(user) {
        (u, Some(g)) => format!("sudo -H -u {} -g {}", sq(u), sq(g)),
        (u, None) => format!("sudo -H -u {}", sq(u)),
    }
}
