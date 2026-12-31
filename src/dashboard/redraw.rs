//! Status redraw timer: draws a view again when its time-based text changes.
//!
//! GPUI draws a view again only after `cx.notify()`. Clock text, data ages,
//! and freshness change with time and not with new data. Each view records
//! the earliest of these changes while it renders, and this timer notifies
//! the view at that time.

use std::{cell::Cell, time::Duration};

use gpui::{Context, Global, Task};
use time::OffsetDateTime;

use crate::dashboard::format::{format_status_age, status_age_text_valid_for, timer_colon_phase};

/// Extra wait after a text change, so the redraw sees the new text and not
/// the last moment of the old text.
const STATUS_REDRAW_MARGIN: Duration = Duration::from_millis(5);

/// Whether redraw timers wait, because no one can see the display. Refresh the
/// windows after a change to `false`, so each view starts its timer again.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StatusRedrawPause(pub bool);

impl Global for StatusRedrawPause {}

/// Redraw timer of one view.
#[derive(Default)]
pub struct StatusRedrawTimer {
    next_in: Cell<Option<Duration>>,
    task: Option<Task<()>>,
}

impl StatusRedrawTimer {
    /// Asks for a redraw after `delay`. The earliest request wins.
    pub fn redraw_after(&self, delay: Duration) {
        let next = self.next_in.get().map_or(delay, |next| next.min(delay));
        self.next_in.set(Some(next));
    }

    /// Formats a data age, such as `4s`, and asks for a redraw when it changes.
    pub fn status_age_text(&self, age: Duration) -> String {
        self.redraw_after(status_age_text_valid_for(age));
        format_status_age(age)
    }

    /// Whether the colon of a running timer shows now. Asks for a redraw when
    /// it blinks, which also keeps the time of the timer current.
    pub fn timer_colon_visible(&self, now: OffsetDateTime) -> bool {
        let (visible, change) = timer_colon_phase(now);
        self.redraw_after(change);
        visible
    }

    /// Schedules the earliest requested change, in place of the last one.
    pub fn schedule_status_redraw<V: 'static>(&mut self, cx: &mut Context<V>) {
        let paused = cx.global::<StatusRedrawPause>().0;
        let delay = self.next_in.take().filter(|_| !paused);
        self.task = delay.map(|delay| {
            cx.spawn(async move |this, cx| {
                let timer = cx.background_executor().timer(delay + STATUS_REDRAW_MARGIN);
                timer.await;
                this.update(cx, |_, cx| cx.notify()).ok();
            })
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redraw_timer_keeps_the_earliest_request() {
        let timer = StatusRedrawTimer::default();
        timer.redraw_after(Duration::from_secs(30));
        assert_eq!(timer.status_age_text(Duration::from_millis(4_250)), "4s");
        timer.redraw_after(Duration::from_secs(10));
        assert_eq!(timer.next_in.get(), Some(Duration::from_millis(750)));
    }
}
