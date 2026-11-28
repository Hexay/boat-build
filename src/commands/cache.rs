use boat_build::boat::Boat;
use boat_build::boat::cli::CliBoat;
use boat_build::build::REAP_PREFIX;
use boat_build::cache::{self, Entry, Kind};
use boat_build::time::{iso8601, now, unix_secs};
use boat_build::{Result, render};

/// A `--no-wait` box whose helper never deleted it (see `build::hand_off`); saves are long settled by then.
const STALE_AFTER_SECS: u64 = 3600;

#[derive(clap::Args)]
pub struct LsArgs {
    /// boat organization whose snapshots to list
    #[arg(long)]
    org: Option<String>,
}

#[derive(clap::Args)]
pub struct PruneArgs {
    /// Keep this many newest finished builds per project, besides everything a tag needs
    #[arg(long, default_value_t = 1)]
    keep: usize,
    /// Only prune this project's cache
    #[arg(long)]
    project: Option<String>,
    /// Print what would be deleted without deleting it
    #[arg(long)]
    dry_run: bool,
    /// boat organization to prune in
    #[arg(long)]
    org: Option<String>,
}

pub fn ls(args: LsArgs) -> Result<()> {
    let boat = CliBoat::new(args.org)?;
    let entries = cache::entries(&boat)?;
    let now = now();
    println!("{:<44}  {:<10}  {:<20}  {:>5}  {:>8}  USED BY", "NAME", "KIND", "PROJECT", "AGE", "SIZE");
    for e in &entries {
        let status = if e.saved.status == "ready" { String::new() } else { format!(" ({})", e.saved.status) };
        println!(
            "{:<44}  {:<10}  {:<20}  {:>5}  {:>8}  {}{status}",
            e.saved.name,
            kind(e),
            e.project,
            age(e, now),
            e.saved.size_bytes.map(render::bytes).unwrap_or_default(),
            e.used_by.join(", "),
        );
    }
    if let Some(a) = boat.allowance()? {
        println!(
            "\n{} saved snapshots in this wallet, {} included; {} extra cost ${:.3}/day (${:.3} each).",
            a.used, a.included, a.extra, a.extra_daily_dollars, a.price_per_extra_daily_dollars
        );
    }
    Ok(())
}

pub fn prune(args: PruneArgs) -> Result<()> {
    let boat = CliBoat::new(args.org)?;
    let entries = cache::entries(&boat)?;
    let doomed = cache::prune_candidates(&entries, args.keep, args.project.as_deref());
    let prefix = format!("{REAP_PREFIX}{}", args.project.as_deref().unwrap_or(""));
    let boxes = boat.stale_boxes(&prefix, &iso8601(now().saturating_sub(STALE_AFTER_SECS)))?;
    if doomed.is_empty() && boxes.is_empty() {
        println!("nothing to prune");
        return Ok(());
    }
    let now = now();
    let mut deleted = 0;
    for e in &doomed {
        let what = format!("{} ({}, {}, {})", e.saved.name, kind(e), e.project, age(e, now));
        if args.dry_run {
            println!("would delete {what}");
        } else if boat.delete_saved(&e.saved.name)? {
            println!("deleted {what}");
            deleted += 1;
        } else {
            println!("skipped {what}: a save under that name is still running");
        }
    }
    for id in &boxes {
        if args.dry_run {
            println!("would delete stopped build box {id} (left by --no-wait)");
        } else {
            boat.delete(id)?;
            println!("deleted stopped build box {id} (left by --no-wait)");
            deleted += 1;
        }
    }
    if !args.dry_run {
        println!("{deleted} deleted; `boat-build ls` shows what is left");
    }
    Ok(())
}

fn kind(e: &Entry) -> &'static str {
    match e.kind {
        Kind::Tag => "tag",
        Kind::Final => "final",
        Kind::Checkpoint => "checkpoint",
    }
}

fn age(e: &Entry, now: u64) -> String {
    match e.saved.created_at.as_deref().and_then(unix_secs) {
        Some(t) if now >= t => match now - t {
            s if s < 3600 => format!("{}m", s / 60),
            s if s < 86400 => format!("{}h", s / 3600),
            s => format!("{}d", s / 86400),
        },
        _ => "?".into(),
    }
}
