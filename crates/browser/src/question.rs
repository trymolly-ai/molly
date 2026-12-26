//! What a page asks of the person. A page can put a question under the pointer just as they
//! click, so nothing about it can be pressed until it has shown for a moment.

use std::time::{Duration, Instant};

use browser_shared::message::Id;

/// Chromium guards its own questions for as long, which is the time a double click may take
/// (`InputEventActivationProtector`): the second click of one often lands here. With more the person
/// would press a button that doesn't answer yet.
const A_MOMENT: Duration = Duration::from_millis(500);

#[derive(Debug)]
pub struct Question<T> {
    pub id: Id,
    pub asks: T,
    /// It has shown long enough to be answered.
    pub ready: bool,
    pub(crate) since: Instant,
}

impl<T> Question<T> {
    pub(crate) fn new(id: Id, asks: T) -> Self {
        Question { id, asks, ready: false, since: Instant::now() }
    }

    /// It shows from now on.
    pub(crate) fn shows(&mut self, now: Instant) {
        (self.ready, self.since) = (false, now);
    }

    /// Whether it can be answered from now on, or how long until then.
    pub(crate) fn pass(&mut self, now: Instant) -> Result<bool, Duration> {
        if self.ready {
            return Ok(false);
        }
        let shown = now.saturating_duration_since(self.since);
        self.ready = shown >= A_MOMENT;
        if self.ready { Ok(true) } else { Err(A_MOMENT - shown) }
    }
}
