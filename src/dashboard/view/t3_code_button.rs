//! Shows the T3 Code button only on a computer that can use T3 Code.

use std::time::Duration;

use gpui::{AppContext as _, Context};

use super::StatusView;
use crate::t3_code::t3_code_usable;

/// Time between looks for T3 Code while it is not there.
const T3_CODE_CHECK_INTERVAL: Duration = Duration::from_secs(60);

impl StatusView {
    /// Whether the user wants the button and T3 Code can open here.
    pub(super) fn shows_t3_code_button(&self) -> bool {
        self.t3_code_usable
    }

    /// Starts the search for T3 Code, or removes the button and its window.
    pub(super) fn update_t3_code_button(&mut self, cx: &mut Context<Self>) {
        self.t3_code_check = None;
        if !self.carousel.read(cx).config.t3_code.enabled {
            self.t3_code_usable = false;
            self.t3_code = None;
            self.t3_code_files.finish();
            return;
        }
        if self.t3_code_usable {
            return;
        }
        self.t3_code_check = Some(cx.spawn(async move |view, cx| {
            while !cx.background_spawn(async { t3_code_usable() }).await {
                cx.background_executor().timer(T3_CODE_CHECK_INTERVAL).await;
            }
            if let Err(error) = view.update(cx, |view, cx| {
                view.t3_code_usable = true;
                cx.notify();
            }) {
                log::debug!("status window closed during the T3 Code check: {error:#}");
            }
        }));
    }
}
