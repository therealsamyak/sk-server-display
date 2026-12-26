//! Startup milestones consumed by the display benchmark.

use std::{
    sync::{
        OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

static PROCESS_START: OnceLock<Instant> = OnceLock::new();

#[derive(Clone, Copy)]
pub enum StartupMilestone {
    FirstViewBuilt,
    FirstFramePresented,
    /// Every feed has its first poll result, data or error.
    AllFeedsPolled,
}

impl StartupMilestone {
    fn milestone_text(self) -> &'static str {
        match self {
            Self::FirstViewBuilt => "first view built",
            Self::FirstFramePresented => "first frame presented",
            Self::AllFeedsPolled => "all feeds polled",
        }
    }
}

const MILESTONE_COUNT: usize = StartupMilestone::AllFeedsPolled as usize + 1;
static LOGGED: [AtomicBool; MILESTONE_COUNT] = [const { AtomicBool::new(false) }; MILESTONE_COUNT];

/// Records the start of dashboard initialization, before parsing its arguments.
pub fn record_process_start() {
    PROCESS_START.get_or_init(Instant::now);
}

/// Logs the time from process start to a milestone. Only the first call for
/// each milestone logs, so callers can call it on every frame.
pub fn log_startup_milestone(milestone: StartupMilestone) {
    if LOGGED[milestone as usize].swap(true, Ordering::Relaxed) {
        return;
    }
    let Some(start) = PROCESS_START.get() else {
        return;
    };
    log::info!(
        "startup: {} after {:.1} ms",
        milestone.milestone_text(),
        start.elapsed().as_secs_f64() * 1000.0
    );
}
