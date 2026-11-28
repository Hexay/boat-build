use super::BuildOptions;
use crate::Result;
use crate::boat::Boat;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, mpsc};

/// The build's boxes: the one steps run on, and stopped ones left alone until their checkpoint saves are ready.
/// Dropping it deletes them all however the build ends; `--keep-box` spares the current one.
pub(super) struct Boxes<'a> {
    boat: &'a dyn Boat,
    current: Mutex<String>,
    all: Mutex<Vec<String>>,
    keep: bool,
    handed_off: AtomicBool,
}

impl<'a> Boxes<'a> {
    pub(super) fn new(boat: &'a dyn Boat, id: String, keep: bool) -> Self {
        Boxes { boat, current: Mutex::new(id.clone()), all: Mutex::new(vec![id]), keep, handed_off: false.into() }
    }

    /// Renames every box to `name` so `prune` can find them, and leaves deleting them to the caller.
    pub(super) fn hand_off(&self, name: &str) -> Result<Vec<String>> {
        let all = self.all.lock().unwrap().clone();
        for id in &all {
            self.boat.rename(id, name)?;
        }
        self.handed_off.store(true, Ordering::SeqCst);
        Ok(all)
    }

    pub(super) fn current(&self) -> String {
        self.current.lock().unwrap().clone()
    }

    /// Moves the build to `id`; the previous box stays until the guard drops.
    pub(super) fn switch_to(&self, id: String) {
        self.all.lock().unwrap().push(id.clone());
        *self.current.lock().unwrap() = id;
    }

    /// Runs `work` while re-extending the current box's auto-stop; `boat exec` does not count as activity.
    pub(super) fn keep_alive<T>(&self, opts: &BuildOptions, work: impl FnOnce() -> T) -> T {
        let (tx, rx) = mpsc::channel::<()>();
        std::thread::scope(|s| {
            s.spawn(move || {
                while let Err(mpsc::RecvTimeoutError::Timeout) = rx.recv_timeout(opts.keepalive) {
                    let _ = self.boat.extend(&self.current(), opts.ttl_secs);
                }
            });
            let r = work();
            drop(tx);
            r
        })
    }
}

impl Drop for Boxes<'_> {
    fn drop(&mut self) {
        if self.handed_off.load(Ordering::SeqCst) {
            return;
        }
        let current = self.current();
        for id in self.all.lock().unwrap().iter() {
            if self.keep && *id == current {
                continue;
            }
            if let Err(e) = self.boat.delete(id) {
                eprintln!("boat-build: could not delete build box {id}: {e}; run `boat delete {id} --yes`");
            }
        }
    }
}
