mod guard;
mod save;
mod steps;

use crate::boat::{Boat, BoxSpec, Stream};
use crate::context::Context;
use crate::dockerfile::Base;
use crate::plan::{Op, Plan};
use crate::{Error, Result, cache};
use guard::Boxes;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

pub use save::reap;

/// Boxes left to the `--no-wait` helper are renamed `<REAP_PREFIX><project>`; `prune` deletes stale ones.
pub const REAP_PREFIX: &str = "boat-build-reap-";

static INTERRUPTED: AtomicBool = AtomicBool::new(false);

/// Ctrl-C reaches the running `boat exec` directly (same process group); we only record it so the build
/// stops between steps and the box guard still deletes the boxes.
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
    /// False for `--no-wait`: after a successful build, start the final saves and hand the boxes off.
    pub wait: bool,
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
    /// Every name saved: checkpoints, then the final snapshot, then the tag. Confirmed ready unless `handed_off`.
    pub saved: Vec<String>,
    /// `--no-wait`: boxes whose saves are still running; the caller must `reap` them.
    pub handed_off: Vec<String>,
    pub kept_box: Option<String>,
    /// Steps after FROM taken from the cache.
    pub cached_steps: usize,
    /// The final snapshot was already cached and nothing needed a box.
    pub up_to_date: bool,
}

const TRIAL: &str = "saved snapshots are not available on boat's free trial (boat answers \
    trial_saved_snapshots_not_allowed); end the trial with a first payment, or test the build with --no-save";

/// One build in progress: what steps and saves need, and the names whose saves were started.
struct Run<'a> {
    plan: &'a Plan,
    ctx: &'a Context,
    boat: &'a dyn Boat,
    opts: &'a BuildOptions,
    boxes: &'a Boxes<'a>,
    spec: BoxSpec,
    saves: Vec<String>,
}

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
        (true, Some(tag)) => save::tag_holds(boat, tag, plan.final_snapshot()),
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
    let boxes = Boxes::new(boat, boat.create(&spec)?, opts.keep_box);
    log(Event::Info(format!("build box {}", boxes.current())));
    let mut run = Run { plan, ctx, boat, opts, boxes: &boxes, spec, saves: Vec::new() };

    let mut result = if done { Ok(()) } else { boxes.keep_alive(opts, || run.steps(cached.map_or(1, |k| k + 1), log)) };
    if result.is_ok() && opts.save {
        let fin = (!done).then(|| plan.final_snapshot());
        result = run.save_final(fin.into_iter().chain(opts.tag.as_deref()), log);
    }
    if result.is_ok() && opts.save && !opts.wait {
        match boxes.hand_off(&format!("{REAP_PREFIX}{}", plan.project)) {
            Ok(ids) => {
                outcome.saved = run.saves;
                outcome.handed_off = ids;
                return Ok(outcome);
            }
            Err(e) => log(Event::Info(format!("could not hand the boxes off ({e}); waiting instead"))),
        }
    }
    // Wait even after a failure, so checkpoints taken before it serve the next build.
    let waited = if interrupted() { Ok(()) } else { run.wait_ready(log) };
    result?;
    waited?;
    outcome.saved = run.saves;
    if opts.keep_box {
        outcome.kept_box = Some(boxes.current());
    }
    Ok(outcome)
}
