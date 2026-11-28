mod common;

use boat_build::systemd;
use common::*;

const DF: &str = "FROM boat\nUSER user\nRUN --mount=type=secret,id=npm,target=/root/.npmrc \
    --mount=type=secret,id=tok,env=TOKEN --mount=type=secret,id=absent npm ci\nCMD [\"node\", \"server.js\"]\n";
const VALUE: &[u8] = b"//registry/:_authToken=s3cr3t-value";

fn build_with_secrets() -> FakeBoat {
    let boat = FakeBoat::default();
    let mut o = opts(false);
    o.secrets = [("npm".to_string(), VALUE.to_vec()), ("tok".to_string(), b"t0ken".to_vec())].into();
    run(&boat, DF, &o).unwrap();
    boat
}

#[test]
fn values_travel_by_upload_never_in_a_command() {
    let boat = build_with_secrets();
    let uploads = boat.uploads.lock().unwrap().clone();
    assert_eq!(
        uploads,
        vec![
            ("/dev/shm/boat-build-2-0".to_string(), VALUE.to_vec()),
            ("/dev/shm/boat-build-2-1".into(), b"t0ken".to_vec())
        ]
    );
    for cmd in boat.commands.lock().unwrap().iter() {
        let text = [cmd.clone()].into_iter().chain(scripts_in(cmd)).collect::<String>();
        assert!(!text.contains("s3cr3t") && !text.contains("t0ken"), "secret leaked into: {text}");
    }
}

#[test]
fn the_wrapper_mounts_file_targets_privately_and_cleans_up() {
    let boat = build_with_secrets();
    let cmds = boat.commands.lock().unwrap().clone();
    let run = cmds.iter().find(|c| c.contains("run-2.sh")).unwrap();
    assert!(run.ends_with("sudo '/tmp/boat-build/secrets-2.sh'"), "{run}");
    let scripts = scripts_in(run);
    let [user, mounter, wrapper] = &scripts[..] else { panic!("{scripts:?}") };
    assert!(user.contains("TOKEN=\"$(cat '/run/boat-build/secrets/2/1')\" || exit 1\nexport TOKEN\n"), "{user}");
    assert!(mounter.contains("mount --bind '/run/boat-build/secrets/2/0' '/root/.npmrc'"), "{mounter}");
    assert!(!mounter.contains("secrets/2/1' '"), "env-only secrets get no file target: {mounter}");
    assert!(mounter.ends_with("exec sudo -H -u 'user' '/tmp/boat-build/run-2.sh'\n"), "{mounter}");
    assert!(wrapper.contains("trap cleanup EXIT"));
    assert!(wrapper.contains("mv '/dev/shm/boat-build-2-0' '/run/boat-build/secrets/2/0' && chown 'user'"));
    assert!(wrapper.contains("[ -n \"$c0\" ] && rm -f '/root/.npmrc'"), "a target we created is removed: {wrapper}");
    assert!(wrapper.contains("unshare --mount --propagation private '/tmp/boat-build/mount-2.sh'"));
    assert!(!wrapper.contains("absent"), "a secret that was not given is skipped");
}

#[test]
fn cmd_becomes_an_enabled_unit() {
    let boat = build_with_secrets();
    let cmds = boat.commands.lock().unwrap().clone();
    let fin = cmds.iter().find(|c| c.contains("boat-build/env.sh")).unwrap();
    assert!(fin.contains(&format!("systemctl enable --quiet {}", systemd::UNIT)));
    assert!(!fin.contains("systemctl start"), "the build never runs CMD");
    let scripts = scripts_in(fin);
    assert!(scripts.iter().any(|s| s.contains("ExecStart=/etc/boat-build/start.sh") && s.contains("User=user\n")));
    assert!(
        scripts
            .iter()
            .any(|s| s.starts_with("#!/bin/sh\ncd '/' || exit 1\n") && s.ends_with("exec 'node' 'server.js'\n"))
    );
}

#[test]
fn user_with_group_and_no_cmd() {
    assert!(systemd::unit("p", "app:staff").contains("User=app\nGroup=staff\n"));
    let boat = FakeBoat::default();
    run(&boat, "FROM boat\nRUN true\n", &opts(false)).unwrap();
    let cmds = boat.commands.lock().unwrap().clone();
    assert!(!cmds.iter().any(|c| c.contains("systemctl")));
}
