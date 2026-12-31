//! Pauses the dashboard while camera sleep has the display off.

use gpui::Context;

use super::StatusDisplayApp;
use crate::dashboard::redraw::StatusRedrawPause;

impl StatusDisplayApp {
    /// Pauses feed polls, redraw timers, and the slideshow while no one can see
    /// the display. When it wakes, each feed polls at once and each view draws.
    pub(super) fn follow_display_sleep(&mut self, cx: &mut Context<Self>) {
        let asleep = self.presence.read(cx).display_asleep();
        if std::mem::replace(&mut self.display_asleep, asleep) == asleep {
            return;
        }
        log::info!("dashboard {}", if asleep { "paused" } else { "continues" });
        cx.set_global(StatusRedrawPause(asleep));
        self.board
            .update(cx, |board, cx| board.set_polls_paused(asleep, cx));
        if !asleep {
            self.carousel.update(cx, |carousel, _| {
                carousel.last_switch = std::time::Instant::now()
            });
            cx.refresh_windows();
        }
    }
}
