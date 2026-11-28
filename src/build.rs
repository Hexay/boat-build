use crate::boat::{Boat, BoxSpec, Stream};
use crate::context::Context;
use crate::dockerfile::Base;
use crate::plan::{Checkpoint, Op, Plan, PlanStep};
use crate::{Error, Result, cache, secrets, shell, step};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

static INTERRUPTED: AtomicBool = AtomicBool::new(false);

/// Ctrl-C reaches the running `boat exec` directly (same process group); we only record it so the build
/// stops between steps and the box guard still deletes the box.
pub fn install_interrupt_handler() {
    let _ = ctrlc::set_handler(|| INTERRUPTED.store(true, Ordering::SeqCst));
}

fn interrupted() -> bool {
    INTERRUPTED.load(Ordering::SeqCst)
}

pub struct BuildOptions {
    pub box_type: String,
    pub ttl_secs: u64,
    /// Re-extend the box's auto-stop this often while steps run; `boat exec` does not count as activity.
    pub keepalive: Duration,
    pub save: bool,
    pub keep_box: bool,
    pub tag: Option<String>,
    pub version: String,
    /// False for `--no-cache` and `--pull`: run every step and replace the cached names.
    pub use_cache: bool,
    pub checkpoint_after: Duration,
    /// How often to ask whether a save is ready.
    pub poll: Duration,
    /// `--secret` values by id; they never enter the plan or a key.
    pub secrets: Secrets,
}

pub type Secrets = BTreeMap<String, Vec<u8>>;

pub enum Event<'a> {
    Info(String),
    Step { index: usize, total: usize, source: &'a str },
    Output(Stream, &'a str),
    StepDone { index: usize, secs: f64 },
}

#[derive(Debug, Default)]
pub struct Outcome {
    /// Every name saved and confirmed ready: checkpoints, then the final snapshot, then the tag.
    pub saved: Vec<String>,
    pub kept_box: Option<String>,
    /// Steps after FROM taken from the cache.
    pub cached_steps: usize,
    /// The final snapshot was already cached and nothing needed a box.
    pub up_to_date: bool,
}

const TRIAL: &str = "saved snapshots are not available on boat's free trial (boat answers \
    trial_saved_snapshots_not_allowed); end the trial with a first payment, or test the build with --no-save";
const SAVE_TIMEOUT: Duration = Duration::from_secs(30 * 60);

pub fn build(
    plan: &Plan,
    ctx: &Context,
    boat: &dyn Boat,
    opts: &BuildOptions,
    log: &mut dyn FnMut(Event),
) -> Result<Outcome> {
    if opts.save && boat.is_trial()? {
        return Err(Error::new(TRIAL));
    }
    let last = plan.steps.len() - 1;
    let cached = if opts.use_cache { cache::longest_prefix(plan, &cache::ready(boat, &plan.project)?) } else { None };
    let mut outcome = Outcome { cached_steps: cached.unwrap_or(0), ..Default::default() };
    let done = cached == Some(last);
    if let Some(k) = cached.filter(|&k| k > 0) {
        log(Event::Info(format!("cached: steps 1-{k} ({})", plan.steps[k].snapshot)));
    }
    let tag_current = || match (opts.save, opts.tag.as_deref()) {
        (true, Some(tag)) => tag_holds(boat, tag, plan.final_snapshot()),
        _ => Ok(true),
    };
    if done && !opts.keep_box && tag_current()? {
        outcome.up_to_date = true;
        return Ok(outcome);
    }

    let from = match (cached, &plan.steps[0].op) {
        (Some(k), _) => Some(plan.steps[k].snapshot.clone()),
        (None, Op::From { base: Base::Snapshot(name) }) => Some(name.clone()),
        (None, _) => None,
    };
    let spec = BoxSpec {
        name: format!("boat-build-{}", plan.project),
        box_type: opts.box_type.clone(),
        ttl_secs: opts.ttl_secs,
        from,
    };
    log(Event::Info(format!("creating a {} build box", spec.box_type)));
    let id = boat.create(&spec)?;
    let guard = BoxGuard { boat, id: id.clone(), keep: opts.keep_box };
    log(Event::Info(format!("build box {id}")));

    let mut saves = Vec::new();
    let mut result = if done {
        Ok(())
    } else {
        with_keepalive(boat, &id, opts, || {
            run_steps(plan, ctx, boat, &id, opts, cached.map_or(1, |k| k + 1), &mut saves, log)
        })
    };
    if result.is_ok() && opts.save {
        let fin = (!done).then(|| plan.final_snapshot());
        result = save(boat, &id, fin.into_iter().chain(opts.tag.as_deref()), &mut saves, log);
    }
    // Wait even after a failure, so checkpoints taken before it serve the next build.
    let waited = if interrupted() { Ok(()) } else { wait_ready(boat, &saves, opts.poll, log) };
    result?;
    waited?;
    outcome.saved = saves;
    if opts.keep_box {
        outcome.kept_box = Some(id.clone());
    }
    drop(guard);
    Ok(outcome)
}

fn with_keepalive<T>(boat: &dyn Boat, id: &str, opts: &BuildOptions, work: impl FnOnce() -> T) -> T {
    let (tx, rx) = mpsc::channel::<()>();
    std::thread::scope(|s| {
        s.spawn(move || {
            while let Err(mpsc::RecvTimeoutError::Timeout) = rx.recv_timeout(opts.keepalive) {
                let _ = boat.extend(id, opts.ttl_secs);
            }
        });
        let r = work();
        drop(tx);
        r
    })
}

#[allow(clippy::too_many_arguments)]
fn run_steps(
    plan: &Plan,
    ctx: &Context,
    boat: &dyn Boat,
    id: &str,
    opts: &BuildOptions,
    first: usize,
    saves: &mut Vec<String>,
    log: &mut dyn FnMut(Event),
) -> Result<()> {
    sh(boat, id, &step::prepare_remote_dir(), "prepare", log)?;
    let total = plan.steps.len();
    for s in &plan.steps[first..] {
        if interrupted() {
            return Err(Error::new("interrupted"));
        }
        log(Event::Step { index: s.index, total, source: s.source.lines().next().unwrap_or("") });
        let started = Instant::now();
        run_op(ctx, boat, id, s, &opts.secrets, log)?;
        let took = started.elapsed();
        log(Event::StepDone { index: s.index, secs: took.as_secs_f64() });
        let due = match s.checkpoint {
            Checkpoint::Forced => true,
            Checkpoint::IfSlow => took > opts.checkpoint_after,
            Checkpoint::None | Checkpoint::Final => false,
        };
        if due && opts.save {
            save(boat, id, std::iter::once(s.snapshot.as_str()), saves, log)?;
            log(Event::Info("resuming the build box".into()));
            boat.resume(id)?;
            // A stop does not keep /tmp.
            sh(boat, id, &step::prepare_remote_dir(), "prepare", log)?;
        }
    }
    sh(boat, id, &step::finalize(plan, &opts.version), "finalize", log)
}

fn run_op(
    ctx: &Context,
    boat: &dyn Boat,
    id: &str,
    s: &PlanStep,
    given: &Secrets,
    log: &mut dyn FnMut(Event),
) -> Result<()> {
    let what = format!("line {}", s.line);
    match &s.op {
        Op::Run { .. } => {
            let staged = secrets::staged(s.index, &s.op, given);
            for (n, st) in staged.iter().enumerate() {
                let local = secrets::local_file(&given[&st.mount.id], s.index, n)?;
                let sent = boat.upload(id, &local, &st.remote);
                let _ = std::fs::remove_file(&local);
                sent.map_err(|e| e.with_line(s.line))?;
            }
            sh(boat, id, &step::run(s.index, &s.op, &staged)?, &what, log)
        }
        Op::Copy { .. } => {
            let local = shell::local_temp(&format!("copy-{}.tar", s.index));
            let sent = step::copy_tar(ctx, s.index, &s.op, &local)
                .and_then(|n| boat.upload(id, &local, &step::copy_remote_tar(s.index)).map(|()| n));
            let _ = std::fs::remove_file(&local);
            log(Event::Info(format!("copied {} files", sent.map_err(|e| e.with_line(s.line))?)));
            sh(boat, id, &step::copy_extract(s.index, &s.op)?, &what, log)
        }
        Op::Workdir { path, user } => sh(boat, id, &step::workdir(path, user), &what, log),
        Op::From { .. } | Op::Env { .. } | Op::User { .. } | Op::Shell { .. } | Op::Arg | Op::Start => Ok(()),
    }
}

/// Runs a command, streaming its output; a non-zero exit is an error naming `what`.
fn sh(boat: &dyn Boat, id: &str, command: &str, what: &str, log: &mut dyn FnMut(Event)) -> Result<()> {
    match boat.exec(id, command, &mut |stream, data| log(Event::Output(stream, data)))? {
        0 => Ok(()),
        _ if interrupted() => Err(Error::new("interrupted")),
        c => Err(Error::new(format!("{what}: command exited with {c}"))),
    }
}

/// Whether `tag` already holds the build whose final cache name is `final_name`, per its manifest.
fn tag_holds(boat: &dyn Boat, tag: &str, final_name: &str) -> Result<bool> {
    let Some(saved) = boat.get_saved(tag)?.filter(|s| s.status == "ready") else { return Ok(false) };
    let Some(id) = saved.snapshot_id else { return Ok(false) };
    Ok(boat.manifest(&id)?.is_some_and(|m| m.snapshot == final_name))
}

/// Stops the box (a stop takes a complete snapshot, see docs/plan.md) and starts saving each name.
fn save<'n>(
    boat: &dyn Boat,
    id: &str,
    names: impl Iterator<Item = &'n str>,
    saves: &mut Vec<String>,
    log: &mut dyn FnMut(Event),
) -> Result<()> {
    sh(boat, id, &step::scrub_exec_logs(), "scrub exec logs", log)?;
    log(Event::Info("stopping the build box for a complete snapshot".into()));
    boat.stop(id)?;
    for name in names {
        log(Event::Info(format!("saving {name}")));
        boat.save(id, name)?;
        saves.push(name.to_string());
    }
    Ok(())
}

/// Saves finish asynchronously; the box must outlive them, and a failed save fails the build.
fn wait_ready(boat: &dyn Boat, names: &[String], poll: Duration, log: &mut dyn FnMut(Event)) -> Result<()> {
    let deadline = Instant::now() + SAVE_TIMEOUT;
    let mut pending: Vec<&str> = names.iter().map(String::as_str).collect();
    if !pending.is_empty() {
        log(Event::Info(format!("waiting for {} save(s) to finish", pending.len())));
    }
    while !pending.is_empty() {
        let mut still = Vec::new();
        for name in pending {
            match boat.get_saved(name)? {
                Some(s) if s.status == "ready" => {}
                Some(s) if s.status == "failed" => {
                    return Err(Error::new(format!(
                        "saving {name} failed: {}",
                        s.error.as_deref().unwrap_or("no reason given")
                    )));
                }
                _ => still.push(name),
            }
        }
        pending = still;
        if pending.is_empty() {
            break;
        }
        if interrupted() || Instant::now() > deadline {
            return Err(Error::new(format!("gave up waiting for {}", pending.join(", "))));
        }
        std::thread::sleep(poll);
    }
    Ok(())
}

/// Deletes the build box however the build ends, unless `--keep-box`.
struct BoxGuard<'a> {
    boat: &'a dyn Boat,
    id: String,
    keep: bool,
}

impl Drop for BoxGuard<'_> {
    fn drop(&mut self) {
        if self.keep {
            return;
        }
        if let Err(e) = self.boat.delete(&self.id) {
            eprintln!("boat-build: could not delete build box {}: {e}; run `boat delete {} --yes`", self.id, self.id);
        }
    }
}
