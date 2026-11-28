use super::{Event, Run, Secrets, interrupted};
use crate::boat::Boat;
use crate::context::Context;
use crate::plan::{Checkpoint, Op, PlanStep};
use crate::{Error, Result, secrets, shell, step};
use std::time::Instant;

impl Run<'_> {
    /// Runs the steps from `first` on, checkpointing where due, then writes the final files.
    pub(super) fn steps(&mut self, first: usize, log: &mut dyn FnMut(Event)) -> Result<()> {
        sh(self.boat, &self.boxes.current(), &step::prepare_remote_dir(), "prepare", log)?;
        let total = self.plan.steps.len();
        for s in &self.plan.steps[first..] {
            if interrupted() {
                return Err(Error::new("interrupted"));
            }
            log(Event::Step { index: s.index, total, source: s.source.lines().next().unwrap_or("") });
            let started = Instant::now();
            run_op(self.ctx, self.boat, &self.boxes.current(), s, &self.opts.secrets, log)?;
            let took = started.elapsed();
            log(Event::StepDone { index: s.index, secs: took.as_secs_f64() });
            let due = match s.checkpoint {
                Checkpoint::Forced => true,
                Checkpoint::IfSlow => took > self.opts.checkpoint_after,
                Checkpoint::None | Checkpoint::Final => false,
            };
            if due && self.opts.save {
                self.checkpoint(&s.snapshot, log)?;
            }
        }
        sh(self.boat, &self.boxes.current(), &step::finalize(self.plan, &self.opts.version), "finalize", log)
    }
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
pub(super) fn sh(boat: &dyn Boat, id: &str, command: &str, what: &str, log: &mut dyn FnMut(Event)) -> Result<()> {
    match boat.exec(id, command, &mut |stream, data| log(Event::Output(stream, data)))? {
        0 => Ok(()),
        _ if interrupted() => Err(Error::new("interrupted")),
        c => Err(Error::new(format!("{what}: command exited with {c}"))),
    }
}
