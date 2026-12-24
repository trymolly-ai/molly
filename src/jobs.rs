//! Background work for the UI thread. A job runs on a worker thread and hands back a closure
//! that `poll` applies to `Molly`, so git, file and process work never holds up a frame.
//! Headless runs and tests apply jobs inline, so snapshots and assertions stay deterministic.

use std::sync::mpsc::{self, Receiver, Sender};

use rune::Waker;

use crate::state::Molly;

pub type Apply = Box<dyn FnOnce(&mut Molly) + Send>;

pub struct Jobs {
    tx: Sender<Apply>,
    rx: Receiver<Apply>,
    waker: Option<Waker>,
    /// Tests that need a job to finish later hold it here (`defer_jobs`).
    #[cfg(test)]
    deferred: Option<Vec<Box<dyn FnOnce() -> Apply + Send>>>,
}

impl Default for Jobs {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        Jobs {
            tx,
            rx,
            waker: None,
            #[cfg(test)]
            deferred: None,
        }
    }
}

impl Jobs {
    pub fn set_waker(&mut self, waker: Waker) {
        self.waker = Some(waker);
    }

    fn inline() -> bool {
        cfg!(test) || rune::is_headless()
    }

    /// A sender for long-running work that reports more than once (a streaming command).
    pub fn sender(&self) -> (Sender<Apply>, Option<Waker>) {
        (self.tx.clone(), self.waker.clone())
    }
}

/// Sends one result to the UI and wakes it.
pub fn deliver(tx: &Sender<Apply>, waker: &Option<Waker>, apply: Apply) -> bool {
    let sent = tx.send(apply).is_ok();
    if sent {
        if let Some(w) = waker {
            w();
        }
    }
    sent
}

impl Molly {
    /// Runs `work` off the UI thread and applies what it returns on the next poll.
    pub fn spawn_job<F>(&mut self, work: F)
    where
        F: FnOnce() -> Apply + Send + 'static,
    {
        if !self.try_spawn_job(work) {
            self.notify("Molly couldn't start a background task.");
        }
    }

    pub(crate) fn try_spawn_job<F>(&mut self, work: F) -> bool
    where
        F: FnOnce() -> Apply + Send + 'static,
    {
        #[cfg(test)]
        if let Some(held) = self.jobs.deferred.as_mut() {
            held.push(Box::new(work));
            return true;
        }
        if Jobs::inline() {
            work()(self);
            return true;
        }
        let (tx, waker) = self.jobs.sender();
        std::thread::Builder::new()
            .name("molly-job".into())
            .spawn(move || {
                deliver(&tx, &waker, work());
            }).is_ok()
    }

    /// Applies finished background work. Returns whether anything changed.
    pub fn drain_jobs(&mut self) -> bool {
        let done: Vec<Apply> = self.jobs.rx.try_iter().collect();
        let changed = !done.is_empty();
        for apply in done {
            apply(self);
        }
        changed
    }
}

#[cfg(test)]
impl Molly {
    /// Holds jobs started from here on until `finish_jobs`, as if they were still running.
    pub fn defer_jobs(&mut self) {
        self.jobs.deferred = Some(Vec::new());
    }

    /// Finishes the oldest held job; later ones stay held.
    pub fn finish_first_job(&mut self) {
        let Some(held) = self.jobs.deferred.as_mut().filter(|h| !h.is_empty()) else {
            return;
        };
        let work = held.remove(0);
        work()(self);
    }

    /// Finishes the held jobs, in order, and stops holding.
    pub fn finish_jobs(&mut self) {
        for work in self.jobs.deferred.take().unwrap_or_default() {
            work()(self);
        }
    }
}
