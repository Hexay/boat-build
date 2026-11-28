use super::steps::sh;
use super::{Event, Run, interrupted};
use crate::boat::Boat;
use crate::{Error, Result, step};
use std::time::{Duration, Instant};

const SAVE_TIMEOUT: Duration = Duration::from_secs(30 * 60);

impl Run<'_> {
    /// Saves a checkpoint without waiting for it: the stopped box stays untouched until its save is ready, and
    /// the build continues on a fork of it (docs/plan.md, S10–S11).
    pub(super) fn checkpoint(&mut self, name: &str, log: &mut dyn FnMut(Event)) -> Result<()> {
        let id = self.boxes.current();
        self.stop_and_save(&id, std::iter::once(name), log)?;
        log(Event::Info("forking the build box to continue while the checkpoint saves".into()));
        let fork = self.boat.fork(&id, &self.spec)?;
        self.boxes.switch_to(fork.clone());
        log(Event::Info(format!("build box {fork}")));
        // A stop does not keep /tmp.
        sh(self.boat, &fork, &step::prepare_remote_dir(), "prepare", log)
    }

    /// Stops the current box and starts saving every name from it at once.
    pub(super) fn save_final<'n>(
        &mut self,
        names: impl Iterator<Item = &'n str>,
        log: &mut dyn FnMut(Event),
    ) -> Result<()> {
        let id = self.boxes.current();
        self.stop_and_save(&id, names, log)
    }

    /// A stop takes a complete snapshot (docs/plan.md); saves only start here, see `wait_ready`.
    fn stop_and_save<'n>(
        &mut self,
        id: &str,
        names: impl Iterator<Item = &'n str>,
        log: &mut dyn FnMut(Event),
    ) -> Result<()> {
        sh(self.boat, id, &step::scrub_exec_logs(), "scrub exec logs", log)?;
        log(Event::Info("stopping the build box for a complete snapshot".into()));
        self.boat.stop(id)?;
        for name in names {
            log(Event::Info(format!("saving {name}")));
            self.boat.save(id, name)?;
            self.saves.push(name.to_string());
        }
        Ok(())
    }

    pub(super) fn wait_ready(&self, log: &mut dyn FnMut(Event)) -> Result<()> {
        if !self.saves.is_empty() {
            log(Event::Info(format!("waiting for {} save(s) to finish", self.saves.len())));
        }
        wait_saves(self.boat, &self.saves, self.opts.poll)
    }
}

/// Waits for every named save; their boxes must outlive them (S12), and a failed save is an error.
fn wait_saves(boat: &dyn Boat, names: &[String], poll: Duration) -> Result<()> {
    let deadline = Instant::now() + SAVE_TIMEOUT;
    let mut pending: Vec<&str> = names.iter().map(String::as_str).collect();
    while !pending.is_empty() {
        let mut still = Vec::new();
        for name in pending {
            match boat.get_saved(name)? {
                Some(s) if s.status == "ready" => {}
                Some(s) if s.status == "failed" => {
                    let why = s.error.as_deref().unwrap_or("no reason given");
                    return Err(Error::new(format!("saving {name} failed: {why}")));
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

/// The `--no-wait` helper's job: once the saves settle, delete the boxes they were saved from, even if a save
/// failed. Returns the first error after deleting.
pub fn reap(boat: &dyn Boat, boxes: &[String], saves: &[String], poll: Duration) -> Result<()> {
    let waited = wait_saves(boat, saves, poll);
    for id in boxes {
        boat.delete(id)?;
    }
    waited
}

/// Whether `tag` already holds the build whose final cache name is `final_name`, per its manifest.
pub(super) fn tag_holds(boat: &dyn Boat, tag: &str, final_name: &str) -> Result<bool> {
    let Some(saved) = boat.get_saved(tag)?.filter(|s| s.status == "ready") else { return Ok(false) };
    let Some(id) = saved.snapshot_id else { return Ok(false) };
    Ok(boat.manifest(&id)?.is_some_and(|m| m.snapshot == final_name))
}
