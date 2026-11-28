mod commands;

use clap::{Parser, Subcommand};
use commands::build::BuildArgs;
use commands::cache::{LsArgs, PruneArgs};
use std::process::ExitCode;

/// Build boat.dev saved snapshots from a Dockerfile, with a step cache. Unofficial.
#[derive(Parser)]
#[command(name = "boat-build", version)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Build a saved snapshot from a Dockerfile (`FROM boat` or `FROM boat:<saved-snapshot>`)
    Build(BuildArgs),
    /// List boat-build's tags, finished builds and checkpoints, with age, size and cost
    Ls(LsArgs),
    /// Delete cache snapshots that no tag and no recent build needs
    Prune(PruneArgs),
    /// Internal: the `--no-wait` cleanup helper
    #[command(hide = true)]
    Reap(commands::reap::ReapArgs),
}

fn main() -> ExitCode {
    let result = match Cli::parse().command {
        Command::Build(args) => commands::build::run(args),
        Command::Ls(args) => commands::cache::ls(args),
        Command::Prune(args) => commands::cache::prune(args),
        Command::Reap(args) => commands::reap::run(args),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("boat-build: {e}");
            ExitCode::FAILURE
        }
    }
}
