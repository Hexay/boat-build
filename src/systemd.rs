//! CMD/ENTRYPOINT as `boat-build-start.service`: enabled, not started, so it runs on every boot of a box made from
//! the snapshot (new, fork, cold resume). Like Docker, the build itself never runs CMD.

use crate::plan::Start;
use crate::shell::{install, script, split_user};

pub const UNIT: &str = "boat-build-start.service";
const SCRIPT: &str = "/etc/boat-build/start.sh";

/// systemd's default PATH matches the one RUN steps get through sudo, so CMD finds what RUN installed.
pub fn unit(project: &str, user: &str) -> String {
    let (u, g) = split_user(user);
    let group = g.map(|g| format!("Group={g}\n")).unwrap_or_default();
    format!(
        "[Unit]\nDescription=boat-build start command for {project}\nWants=network-online.target\nAfter=network-online.target\n\n\
         [Service]\nType=exec\nUser={u}\n{group}ExecStart={SCRIPT}\nRestart=on-failure\nRestartSec=2\n\n\
         [Install]\nWantedBy=multi-user.target\n"
    )
}

pub fn install_commands(project: &str, start: &Start) -> Vec<String> {
    vec![
        install(SCRIPT, &script(&start.workdir, &start.env, "", &start.command), "755"),
        install(&format!("/etc/systemd/system/{UNIT}"), &unit(project, &start.user), "644"),
        format!("sudo systemctl daemon-reload && sudo systemctl enable --quiet {UNIT}"),
    ]
}
