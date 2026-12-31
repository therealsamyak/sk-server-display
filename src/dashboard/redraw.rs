//! Status redraw timer: draws a view again when its time-based text changes.
//!
//! GPUI draws a view again only after `cx.notify()`. Clock text, data ages,
//! and freshness change with time and not with new data. Each view records
//! the earliest of these changes while it renders, and this timer notifies
//! the view at that time. Views with no time-based text never wake up. No view
//! wakes up while [`StatusRedrawPause`] is on.

use std::{
    cell::Cell,
    time::{Duration, Instant},
};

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
    task: Option<(Instant, Task<()>)>,
}

impl StatusRedrawTimer {
    /// Asks for a redraw after `delay`. The earliest request wins.
    pub fn redraw_after(&self, delay: Duration) {
        let next = self.next_in.get().map_or(delay, |next| next.min(delay));
        self.next_in.set(Some(next));
    }

    /// Formats a data age, such as `4s`, and asks for a redraw when the text
    /// changes.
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

    /// Schedules the earliest visible change. Keep an existing timer for the
    /// same deadline when unrelated content redraws.
    pub fn schedule_status_redraw<V: 'static>(&mut self, cx: &mut Context<V>) {
        let now = Instant::now();
        let paused = *cx.global::<StatusRedrawPause>() == StatusRedrawPause(true);
        let deadline = self
            .next_in
            .take()
            .filter(|_| !paused)
            .map(|delay| now + delay + STATUS_REDRAW_MARGIN);
        if let (Some(deadline), Some((previous, _))) = (deadline, &self.task)
            && *previous > now
            && deadline
                .max(*previous)
                .duration_since(deadline.min(*previous))
                <= STATUS_REDRAW_MARGIN
        {
            return;
        }
        self.task = deadline.map(|deadline| {
            let task = cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(deadline.saturating_duration_since(Instant::now()))
                    .await;
                this.update(cx, |_, cx| cx.notify()).ok();
            });
            (deadline, task)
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
