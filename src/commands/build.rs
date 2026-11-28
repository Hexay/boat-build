use super::reap;
use boat_build::boat::cli::CliBoat;
use boat_build::boat::{Boat, Saved, Stream};
use boat_build::build::{self, BuildOptions, Event};
use boat_build::context::Context;
use boat_build::dockerfile::{Base, Instr};
use boat_build::plan::{self, Options, project_slug};
use boat_build::{Error, Result, cache, dockerfile, render, secrets};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(clap::Args)]
pub struct BuildArgs {
    /// Build context directory
    #[arg(default_value = ".")]
    context: PathBuf,
    /// Dockerfile [default: <context>/Dockerfile.boat, else <context>/Dockerfile]
    #[arg(short = 'f', long)]
    file: Option<PathBuf>,
    /// Also save the result under this plain name, for `boat new --from <tag>`
    #[arg(short = 't', long)]
    tag: Option<String>,
    /// Build argument, KEY=VALUE (repeatable)
    #[arg(long = "build-arg", value_name = "KEY=VALUE")]
    build_args: Vec<String>,
    /// Secret for `RUN --mount=type=secret`: id=ID,env=VAR or id=ID,src=PATH (repeatable)
    #[arg(long = "secret", value_name = "SPEC")]
    secrets: Vec<String>,
    /// Ignore cached snapshots and run every step
    #[arg(long)]
    no_cache: bool,
    /// Rebuild on boat's current base image, replacing cached snapshots
    #[arg(long)]
    pull: bool,
    /// Machine size of the build box
    #[arg(long = "type", default_value = "small", value_parser = ["small", "default", "large", "xlarge"])]
    box_type: String,
    /// boat organization to build in
    #[arg(long)]
    org: Option<String>,
    /// Save a checkpoint after any RUN/COPY slower than this (e.g. 60s, 2m)
    #[arg(long, default_value = "60s", value_parser = parse_duration)]
    checkpoint_after: u64,
    /// Print the plan without touching boat
    #[arg(long)]
    dry_run: bool,
    /// Print the plan as JSON (implies --dry-run)
    #[arg(long)]
    json: bool,
    /// Run every step, then delete the box without saving (checks a Dockerfile; works on the free trial)
    #[arg(long, conflicts_with = "dry_run")]
    no_save: bool,
    /// Keep the build box afterwards and print its id, for debugging
    #[arg(long, conflicts_with = "dry_run")]
    keep_box: bool,
    /// Exit once the final saves start (about 2 minutes sooner); a background helper deletes the build box
    /// when they are ready, and `boat-build prune` catches any it leaves
    #[arg(long, conflicts_with_all = ["dry_run", "keep_box", "no_save"])]
    no_wait: bool,
}

/// 2 h is the free-trial maximum; the keepalive renews it while steps run.
const BUILD_TTL_SECS: u64 = 7200;

pub fn run(args: BuildArgs) -> Result<()> {
    let file = dockerfile_path(&args.context, args.file.as_deref())?;
    let in_file = |e: Error| Error::new(format!("{}: {e}", file.display()));
    let src = std::fs::read_to_string(&file).map_err(|e| in_file(e.into()))?;
    let df = dockerfile::parse(&src).map_err(in_file)?;
    let ctx = Context::open(&args.context)?;
    if let Some(tag) = &args.tag {
        check_tag(tag)?;
    }
    let project_name = match &args.tag {
        Some(t) => t.clone(),
        None => ctx.root().file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
    };
    // A dry run still works without a boat login; it just cannot see the cache.
    let boat = match CliBoat::new(args.org.clone()) {
        Ok(b) => Ok(b),
        Err(e) if args.dry_run || args.json => Err(e.to_string()),
        Err(e) => return Err(e),
    };
    let snapshot_identity = match (df.steps.first().map(|s| &s.instr), &boat) {
        (Some(Instr::From(Base::Snapshot(name))), Ok(b)) => Some(base_identity(b, name)?),
        _ => None,
    };
    let opts = Options {
        project: project_slug(&project_name),
        build_args: args.build_args.iter().map(|kv| parse_kv(kv, "--build-arg")).collect::<Result<BTreeMap<_, _>>>()?,
        secrets: args.secrets.iter().map(|s| secret_id(s)).collect::<Result<BTreeSet<_>>>()?,
        snapshot_identity,
    };
    let plan = plan::plan(&df, &ctx, &opts).map_err(in_file)?;
    if args.json {
        println!("{}", serde_json::to_string_pretty(&plan).map_err(|e| Error::new(e.to_string()))?);
        return Ok(());
    }
    if args.dry_run {
        let view = match &boat {
            _ if args.no_cache || args.pull => Err("--no-cache/--pull".to_string()),
            Ok(b) => {
                cache::ready(b, &plan.project).map(|r| cache::longest_prefix(&plan, &r)).map_err(|e| e.to_string())
            }
            Err(e) => Err(e.clone()),
        };
        print!("{}", render::text(&plan, args.checkpoint_after, args.tag.as_deref(), &view));
        return Ok(());
    }
    let boat = boat.map_err(Error::new)?;
    let secret_values = args.secrets.iter().map(|s| secrets::read_spec(s)).collect::<Result<BTreeMap<_, _>>>()?;
    for w in &plan.warnings {
        eprintln!("boat-build: warning: {w}");
    }
    build::install_interrupt_handler();
    let build_opts = BuildOptions {
        box_type: args.box_type,
        ttl_secs: BUILD_TTL_SECS,
        keepalive: Duration::from_secs(15 * 60),
        save: !args.no_save,
        keep_box: args.keep_box,
        tag: args.tag.clone(),
        version: env!("CARGO_PKG_VERSION").into(),
        use_cache: !(args.no_cache || args.pull),
        checkpoint_after: Duration::from_secs(args.checkpoint_after),
        poll: Duration::from_secs(3),
        wait: !args.no_wait,
        secrets: secret_values,
    };
    let started = Instant::now();
    let outcome = build::build(&plan, &ctx, &boat, &build_opts, &mut print_event)?;
    eprintln!("boat-build: done in {:.0}s", started.elapsed().as_secs_f64());
    let result = args.tag.as_deref().unwrap_or(plan.final_snapshot());
    if !outcome.handed_off.is_empty() {
        let log = reap::spawn(args.org.as_deref(), &outcome.handed_off, &outcome.saved)?;
        println!(
            "saving {} in the background (about 2 minutes); then: boat new --from {result}",
            outcome.saved.join(", ")
        );
        println!("check with `boat-build ls`; the cleanup helper logs to {}", log.display());
        return Ok(());
    }
    match outcome.saved.last() {
        _ if outcome.up_to_date => println!("up to date; start a box with: boat new --from {result}"),
        Some(_) => println!("saved {}; start a box with: boat new --from {result}", outcome.saved.join(", ")),
        None => println!("all steps succeeded (--no-save: nothing saved)"),
    }
    if let Some(id) = outcome.kept_box {
        println!("build box kept: {id} (delete it with `boat delete {id} --yes`)");
    }
    Ok(())
}

fn print_event(event: Event) {
    match event {
        Event::Info(msg) => eprintln!("boat-build: {msg}"),
        Event::Step { index, total, source } => {
            eprintln!("\n[{index}/{}] {}", total - 1, source.split_whitespace().collect::<Vec<_>>().join(" "))
        }
        Event::Output(Stream::Stdout, data) => {
            print!("{data}");
            let _ = std::io::stdout().flush();
        }
        Event::Output(Stream::Stderr, data) => eprint!("{data}"),
        Event::StepDone { secs, .. } if secs >= 1.0 => eprintln!("  ({secs:.1}s)"),
        Event::StepDone { .. } => {}
    }
}

fn dockerfile_path(context: &Path, file: Option<&Path>) -> Result<PathBuf> {
    if let Some(f) = file {
        return Ok(f.to_path_buf());
    }
    ["Dockerfile.boat", "Dockerfile"]
        .iter()
        .map(|n| context.join(n))
        .find(|p| p.is_file())
        .ok_or_else(|| Error::new(format!("no Dockerfile.boat or Dockerfile in {}", context.display())))
}

fn parse_kv(kv: &str, flag: &str) -> Result<(String, String)> {
    match kv.split_once('=') {
        Some((k, v)) if !k.is_empty() => Ok((k.to_string(), v.to_string())),
        _ => Err(Error::new(format!("{flag} expects KEY=VALUE, got `{kv}`"))),
    }
}

/// The id of `id=ID,env=VAR` or `id=ID,src=PATH`; planning needs no value, so a dry run works without it.
fn secret_id(spec: &str) -> Result<String> {
    let fields: BTreeMap<_, _> = spec.split(',').filter_map(|p| p.split_once('=')).collect();
    let id = fields.get("id").filter(|v| !v.is_empty());
    match (id, fields.get("env"), fields.get("src")) {
        (Some(id), Some(_), None) | (Some(id), None, Some(_)) => Ok(id.to_string()),
        _ => Err(Error::new(format!("--secret expects id=ID,env=VAR or id=ID,src=PATH, got `{spec}`"))),
    }
}

/// boat's saved-snapshot name rule (`^[a-z0-9][a-z0-9-]{0,62}$`); `bb-` is the cache's namespace.
fn check_tag(tag: &str) -> Result<()> {
    let ok = tag.len() <= 63
        && tag.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && !tag.starts_with("bb-")
        && tag.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if ok {
        Ok(())
    } else {
        Err(Error::new(format!("bad tag `{tag}`: use [a-z0-9-], up to 63 chars, not starting with - or bb-")))
    }
}

/// The base's artifact id goes into the FROM key, so re-saving the base invalidates the cache.
fn base_identity(boat: &CliBoat, name: &str) -> Result<String> {
    match boat.get_saved(name)? {
        Some(Saved { status, snapshot_id: Some(id), .. }) if status == "ready" => Ok(id),
        Some(s) => Err(Error::new(format!("FROM boat:{name}: the saved snapshot is {}, not ready", s.status))),
        None => Err(Error::new(format!("FROM boat:{name}: no saved snapshot with that name"))),
    }
}

fn parse_duration(s: &str) -> std::result::Result<u64, String> {
    let (num, mult) = match s.strip_suffix('m') {
        Some(n) => (n, 60),
        None => (s.strip_suffix('s').unwrap_or(s), 1),
    };
    num.parse::<u64>().map(|n| n * mult).map_err(|_| format!("expected seconds or minutes like 60s or 2m, got `{s}`"))
}
