use boat_build::boat::Boat;
use boat_build::boat::cli::CliBoat;
use boat_build::cache::{self, Entry, Kind};
use boat_build::{Result, render};
use std::time::{SystemTime, UNIX_EPOCH};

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
    if doomed.is_empty() {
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

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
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

/// `2026-11-28T18:29:59.771Z` -> seconds since the epoch (UTC only, as boat sends it).
fn unix_secs(iso: &str) -> Option<u64> {
    let num = |r: std::ops::Range<usize>| iso.get(r)?.parse::<i64>().ok();
    let (y, m, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (hh, mm, ss) = (num(11..13)?, num(14..16)?, num(17..19)?);
    // Days from civil date (Howard Hinnant's algorithm).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    let days = era * 146097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719468;
    u64::try_from(days * 86400 + hh * 3600 + mm * 60 + ss).ok()
}

#[cfg(test)]
mod tests {
    #[test]
    fn iso_to_unix() {
        assert_eq!(super::unix_secs("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(super::unix_secs("2026-11-28T18:29:59.771Z"), Some(1_795_890_599));
    }
}
