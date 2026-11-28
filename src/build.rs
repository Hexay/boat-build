use crate::boat::{Boat, BoxSpec, Stream};
use crate::context::Context;
use crate::dockerfile::Base;
use crate::plan::{Op, Plan};
use crate::{Error, Result, step};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

static INTERRUPTED: AtomicBool = AtomicBool::new(false);

/// Ctrl-C reaches the running `boat exec` directly (same process group); we only record it so the build
/// stops between steps and the box guard still deletes the box.
pub fn install_interrupt_handler() {
    let _ = ctrlc::set_handler(|| INTERRUPTED.store(true, Ordering::SeqCst));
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
}

pub enum Event<'a> {
    Info(String),
    Step { index: usize, total: usize, source: &'a str },
    Output(Stream, &'a str),
    StepDone { index: usize, secs: f64 },
}

#[derive(Debug, Default)]
pub struct Outcome {
    pub saved: Vec<String>,
    pub kept_box: Option<String>,
}

const TRIAL: &str = "saved snapshots are not available on boat's free trial (boat answers \
    trial_saved_snapshots_not_allowed); end the trial with a first payment, or test the build with --no-save";

pub fn build(plan: &Plan, ctx: &Context, boat: &dyn Boat, opts: &BuildOptions, log: &mut dyn FnMut(Event)) -> Result<Outcome> {
    if opts.save && boat.is_trial()? {
        return Err(Error::new(TRIAL));
    }
    let from = match &plan.steps[0].op {
        Op::From { base: Base::Snapshot(name) } => Some(name.clone()),
        _ => None,
    };
    let spec = BoxSpec { name: format!("boat-build-{}", plan.project), box_type: opts.box_type.clone(), ttl_secs: opts.ttl_secs, from };
    log(Event::Info(format!("creating a {} build box", spec.box_type)));
    let id = boat.create(&spec)?;
    let guard = BoxGuard { boat, id: id.clone(), keep: opts.keep_box };
    log(Event::Info(format!("build box {id}")));

    let (tx, rx) = mpsc::channel::<()>();
    let result = std::thread::scope(|s| {
        let id = id.as_str();
        s.spawn(move || {
            while let Err(mpsc::RecvTimeoutError::Timeout) = rx.recv_timeout(opts.keepalive) {
                let _ = boat.extend(id, opts.ttl_secs);
            }
        });
        let r = run_steps(plan, ctx, boat, id, opts, log);
        drop(tx);
        r
    });
    result?;

    let mut outcome = Outcome::default();
    if opts.save {
        log(Event::Info("stopping the box for a complete final snapshot".into()));
        boat.stop(&id)?;
        for name in std::iter::once(plan.final_snapshot()).chain(opts.tag.as_deref()) {
            log(Event::Info(format!("saving {name}")));
            boat.save(&id, name)?;
            outcome.saved.push(name.to_string());
        }
    }
    if opts.keep_box {
        outcome.kept_box = Some(id.clone());
    }
    drop(guard);
    Ok(outcome)
}

fn run_steps(plan: &Plan, ctx: &Context, boat: &dyn Boat, id: &str, opts: &BuildOptions, log: &mut dyn FnMut(Event)) -> Result<()> {
    sh(boat, id, &step::prepare_remote_dir(), "prepare", log)?;
    let total = plan.steps.len();
    for s in &plan.steps[1..] {
        if INTERRUPTED.load(Ordering::SeqCst) {
            return Err(Error::new("interrupted"));
        }
        log(Event::Step { index: s.index, total, source: &s.source });
        let started = Instant::now();
        let what = format!("line {}", s.line);
        match &s.op {
            Op::Run { .. } => sh(boat, id, &step::run(s.index, &s.op)?, &what, log)?,
            Op::Copy { .. } => {
                let local = std::env::temp_dir().join(format!("boat-build-{}-{}.tar", std::process::id(), s.index));
                let sent = step::copy_tar(ctx, &s.op, &local)
                    .and_then(|n| boat.upload(id, &local, &step::copy_remote_tar(s.index)).map(|()| n));
                let _ = std::fs::remove_file(&local);
                log(Event::Info(format!("copied {} files", sent.map_err(|e| e.with_line(s.line))?)));
                sh(boat, id, &step::copy_extract(s.index), &what, log)?;
            }
            Op::Workdir { path } => sh(boat, id, &step::workdir(path), &what, log)?,
            Op::From { .. } | Op::Env { .. } | Op::User { .. } | Op::Arg | Op::Start => {}
        }
        log(Event::StepDone { index: s.index, secs: started.elapsed().as_secs_f64() });
    }
    sh(boat, id, &step::finalize(plan, &opts.version), "finalize", log)
}

/// Runs a command, streaming its output; a non-zero exit is an error naming `what`.
fn sh(boat: &dyn Boat, id: &str, command: &str, what: &str, log: &mut dyn FnMut(Event)) -> Result<()> {
    let code = boat.exec(id, command, &mut |stream, data| log(Event::Output(stream, data)))?;
    match code {
        0 => Ok(()),
        _ if INTERRUPTED.load(Ordering::SeqCst) => Err(Error::new("interrupted")),
        c => Err(Error::new(format!("{what}: command exited with {c}"))),
    }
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
