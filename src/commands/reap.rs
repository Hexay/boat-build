//! `--no-wait`: a detached `boat-build reap` waits for the saves, then deletes the boxes they came from (a box
//! deleted mid-save fails the save, docs/plan.md S12). Its output goes to a log file in the temp directory.
use boat_build::boat::cli::CliBoat;
use boat_build::{Error, Result, build};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

#[derive(clap::Args)]
pub struct ReapArgs {
    #[arg(long = "box", required = true)]
    boxes: Vec<String>,
    #[arg(long = "save", required = true)]
    saves: Vec<String>,
    #[arg(long)]
    org: Option<String>,
}

pub fn run(args: ReapArgs) -> Result<()> {
    let boat = CliBoat::new(args.org)?;
    build::reap(&boat, &args.boxes, &args.saves, Duration::from_secs(10))
}

/// Starts the helper outside this terminal's process group, so closing the terminal or Ctrl-C leaves it running.
pub fn spawn(org: Option<&str>, boxes: &[String], saves: &[String]) -> Result<PathBuf> {
    let log = std::env::temp_dir().join(format!("boat-build-reap-{}.log", std::process::id()));
    let out = std::fs::File::create(&log)?;
    let mut cmd = Command::new(std::env::current_exe()?);
    cmd.arg("reap");
    for b in boxes {
        cmd.args(["--box", b]);
    }
    for s in saves {
        cmd.args(["--save", s]);
    }
    if let Some(org) = org {
        cmd.args(["--org", org]);
    }
    cmd.stdin(Stdio::null()).stdout(out.try_clone()?).stderr(out);
    detach(&mut cmd);
    cmd.spawn().map_err(|e| Error::new(format!("starting the cleanup helper: {e}")))?;
    Ok(log)
}

#[cfg(unix)]
fn detach(cmd: &mut Command) {
    std::os::unix::process::CommandExt::process_group(cmd, 0);
}

#[cfg(windows)]
fn detach(cmd: &mut Command) {
    const DETACHED_PROCESS: u32 = 0x8;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x200;
    std::os::windows::process::CommandExt::creation_flags(cmd, DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
}
