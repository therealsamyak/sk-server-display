//! Startup times in the log. The display benchmark reads these lines.

use std::{
    sync::{
        OnceLock,
        atomic::{AtomicU8, Ordering},
    },
    time::Instant,
};

static PROCESS_START: OnceLock<Instant> = OnceLock::new();
/// One bit for each milestone that is in the log.
static LOGGED: AtomicU8 = AtomicU8::new(0);

#[derive(Clone, Copy)]
pub enum StartupMilestone {
    FirstViewBuilt,
    FirstFramePresented,
    /// Every feed has its first poll result, data or error.
    AllFeedsPolled,
}

pub fn record_process_start() {
    PROCESS_START.get_or_init(Instant::now);
}

/// Logs the time from process start to a milestone, only the first time.
pub fn log_startup_milestone(milestone: StartupMilestone) {
    let bit = 1 << milestone as u8;
    if LOGGED.fetch_or(bit, Ordering::Relaxed) & bit != 0 {
        return;
    }
    let text = match milestone {
        StartupMilestone::FirstViewBuilt => "first view built",
        StartupMilestone::FirstFramePresented => "first frame presented",
        StartupMilestone::AllFeedsPolled => "all feeds polled",
    };
    if let Some(start) = PROCESS_START.get() {
        let ms = start.elapsed().as_secs_f64() * 1000.0;
        log::info!("startup: {text} after {ms:.1} ms");
    }
}
