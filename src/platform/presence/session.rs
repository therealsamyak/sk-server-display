use std::{
    sync::atomic::Ordering,
    time::{Duration, Instant},
};

use futures_lite::future::race;
use gpui::Context;

use super::super::power::PresenceHold;
use super::camera::{PresenceFailure, PresenceSignal, run_presence_camera};
use super::{PresenceCheck, PresencePhase, PresenceTracker, StatusPresence};

/// Wait time before the camera opens again after a failure.
const PRESENCE_RETRY_DELAY: Duration = Duration::from_secs(30);
/// Longest wait for the previous camera thread to stop before a new one starts.
///
/// Longer than one camera check can block, so a healthy camera always stops in time.
const CAMERA_WORKER_STOP_GRACE: Duration = Duration::from_secs(8);
const CAMERA_WORKER_POLL: Duration = Duration::from_millis(100);
/// Longest wait for a camera frame. After it, the camera counts as stopped,
/// so a stalled camera never reads as absence.
const PRESENCE_FRAME_DEADLINE: Duration = Duration::from_secs(20);

/// Longest delay after active hours start or end.
const ACTIVE_HOURS_POLL: Duration = Duration::from_secs(5);

/// True when the camera opened but sent no frame within the deadline.
fn presence_frames_stalled(last_frame_at: Option<Instant>, now: Instant) -> bool {
    last_frame_at.is_some_and(|last| now.saturating_duration_since(last) >= PRESENCE_FRAME_DEADLINE)
}

/// While awake, frames drive the controller. Only a stalled camera needs
/// a timer. Windows also checks power limits while the display sleeps.
fn camera_watchdog_delay(last_frame: Option<Instant>, asleep: bool, now: Instant) -> Duration {
    let remaining = last_frame.map_or(PRESENCE_FRAME_DEADLINE, |last| {
        PRESENCE_FRAME_DEADLINE.saturating_sub(now.saturating_duration_since(last))
    });
    if cfg!(windows) && asleep {
        remaining.min(Duration::from_secs(1))
    } else {
        remaining
    }
}

impl StatusPresence {
    /// Checks the clock while active hours are on. A timer until the next
    /// change would miss a clock or time zone change.
    pub(super) fn watch_active_hours(&mut self, cx: &mut Context<Self>) {
        if !(self.settings.enabled && self.settings.active_hours.is_some()) {
            self.active_hours_watch = None;
        } else if self.active_hours_watch.is_none() {
            self.active_hours_watch = Some(cx.spawn(async move |presence, cx| {
                loop {
                    cx.background_executor().timer(ACTIVE_HOURS_POLL).await;
                    if presence
                        .update(cx, |presence, cx| presence.sync_presence_session(cx))
                        .is_err()
                    {
                        return;
                    }
                }
            }));
        }
    }

    /// Starts or stops the camera for the settings, the active hours, and the
    /// Advanced page. In active hours, the display stays on, and the camera
    /// runs only for the camera check on that page.
    pub(super) fn sync_presence_session(&mut self, cx: &mut Context<Self>) {
        if self.exiting {
            return;
        }
        let always_on = self.settings.enabled
            && self
                .settings
                .active_hours
                .is_some_and(|hours| hours.active_now());
        if std::mem::replace(&mut self.always_on, always_on) != always_on {
            log::info!(
                "active hours {}",
                if always_on { "started" } else { "ended" }
            );
            if always_on {
                // The system can have turned the display off, such as after a
                // camera failure, so do this also when no sleep owes a wake.
                self.send_display_power(true, cx);
            }
            cx.notify();
        }
        let camera_needed = self.settings.enabled && (!always_on || self.preview_open);
        match (self.session.is_some(), camera_needed) {
            (false, true) => self.start_presence_session(cx),
            (true, false) => self.stop_presence_detection(PresencePhase::Off, cx),
            _ => {}
        }
        // After active hours, the hold stays until the camera opens or fails,
        // so the display does not turn off before the first check.
        if always_on && self.tracker.is_none_or(|tracker| !tracker.asleep) {
            self.set_power_hold(PresenceHold::Awake, cx);
        } else if !self.settings.enabled {
            // No camera runs in active hours, so nothing else ends their hold.
            self.set_power_hold(PresenceHold::Off, cx);
        }
    }

    pub(super) fn start_presence_session(&mut self, cx: &mut Context<Self>) {
        self.phase = PresencePhase::Starting;
        self.refresh_presence_cameras(cx);
        let camera = self.settings.camera.clone();
        self.session = Some(cx.spawn(async move |presence, cx| {
            loop {
                let (stop_sender, stop) = std::sync::mpsc::channel::<()>();
                let (signal_sender, signals) = async_channel::bounded(8);
                let camera = camera.clone();
                // A healthy camera thread stops within about a second after
                // its session ends. Give it time before calling it stuck.
                let mut waited = Duration::ZERO;
                let (preview, display_off, busy) = loop {
                    let Ok((preview, display_off, busy)) = presence.update(cx, |presence, _| {
                        let busy = presence
                            .camera_worker
                            .as_ref()
                            .is_some_and(|worker| !worker.is_finished());
                        (
                            presence.preview.clone(),
                            presence.camera_display_off.clone(),
                            busy,
                        )
                    }) else {
                        return;
                    };
                    if !busy || waited >= CAMERA_WORKER_STOP_GRACE {
                        break (preview, display_off, busy);
                    }
                    cx.background_executor().timer(CAMERA_WORKER_POLL).await;
                    waited += CAMERA_WORKER_POLL;
                };
                let worker = if busy {
                    Err(PresenceFailure::CameraError(
                        "the camera is not responding".into(),
                    ))
                } else {
                    std::thread::Builder::new()
                        .name("presence-camera".into())
                        .spawn(move || {
                            run_presence_camera(stop, signal_sender, camera, &preview, &display_off)
                        })
                        .map_err(|error| {
                            PresenceFailure::CameraError(format!(
                                "could not start the camera thread: {error}"
                            ))
                        })
                };
                let mut startup_failure = match worker {
                    Ok(worker) => {
                        let Ok(()) = presence.update(cx, |presence, _| {
                            presence.camera_worker = Some(worker);
                        }) else {
                            return;
                        };
                        None
                    }
                    Err(failure) => Some(failure),
                };
                let mut delay = PRESENCE_FRAME_DEADLINE;
                loop {
                    let signal = if let Some(failure) = startup_failure.take() {
                        Some(Err(failure))
                    } else {
                        race(
                            async {
                                Some(signals.recv().await.map_err(|_| {
                                    PresenceFailure::CameraError("the camera worker stopped".into())
                                }))
                            },
                            async {
                                cx.background_executor().timer(delay).await;
                                None
                            },
                        )
                        .await
                    };
                    match presence.update(cx, |presence, cx| {
                        let watching = match signal {
                            Some(signal) => presence.handle_presence_signal(
                                signal.unwrap_or_else(PresenceSignal::Failed),
                                cx,
                            ),
                            None => presence.check_presence_timer(cx),
                        };
                        delay = camera_watchdog_delay(
                            presence.last_frame_at,
                            presence.tracker.is_some_and(|tracker| tracker.asleep),
                            Instant::now(),
                        );
                        watching
                    }) {
                        Ok(true) => {}
                        Ok(false) => break,
                        Err(_) => return,
                    }
                }
                drop(stop_sender);
                cx.background_executor().timer(PRESENCE_RETRY_DELAY).await;
                if presence
                    .update(cx, |presence, cx| {
                        presence.phase = PresencePhase::Starting;
                        presence.refresh_presence_cameras(cx);
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
            }
        }));
        cx.notify();
    }

    /// Applies one worker message. Returns false when the worker stopped.
    fn handle_presence_signal(&mut self, signal: PresenceSignal, cx: &mut Context<Self>) -> bool {
        let now = Instant::now();
        let watching = match signal {
            PresenceSignal::WaitingForPermission => {
                self.phase = PresencePhase::WaitingForPermission;
                true
            }
            PresenceSignal::CameraReady { name } => {
                self.phase = PresencePhase::Watching;
                log::info!("camera sleep is watching {name}");
                self.tracker = Some(PresenceTracker::new(self.settings.absence_timeout(), now));
                self.last_frame_at = Some(now);
                self.set_power_hold(PresenceHold::Awake, cx);
                true
            }
            PresenceSignal::FrameChecked { person, score } => {
                self.check_power_limit_while_asleep(cx);
                log::debug!("camera sleep frame: person {person}, score {score}%");
                self.last_check = Some(PresenceCheck { person, score });
                self.last_frame_at = Some(now);
                self.show_presence_preview(cx);
                let always_on = self.always_on;
                let command = self
                    .tracker
                    .as_mut()
                    // Active hours count as a person in view.
                    .and_then(|tracker| tracker.observe_frame(person || always_on, now));
                if let Some(command) = command {
                    self.run_display_command(command, cx);
                }
                true
            }
            PresenceSignal::Failed(failure) => {
                self.stop_presence_detection(PresencePhase::Unavailable(failure), cx);
                false
            }
        };
        self.camera_display_off.store(
            self.tracker.is_some_and(|tracker| tracker.asleep),
            Ordering::Relaxed,
        );
        cx.notify();
        watching
    }

    /// Checks the frame deadline. Returns false when the camera stopped
    /// sending frames.
    ///
    /// The display sleeps only on a checked frame with no person, never on
    /// this timer, so missing frames never read as absence.
    fn check_presence_timer(&mut self, cx: &mut Context<Self>) -> bool {
        if !presence_frames_stalled(self.last_frame_at, Instant::now()) {
            self.check_power_limit_while_asleep(cx);
            return true;
        }
        self.handle_presence_signal(
            PresenceSignal::Failed(PresenceFailure::CameraError(
                "the camera stopped sending frames".into(),
            )),
            cx,
        )
    }

    /// Stops watching. The display wakes if it sleeps. Outside active hours,
    /// normal idle rules apply.
    pub(super) fn stop_presence_detection(&mut self, phase: PresencePhase, cx: &mut Context<Self>) {
        let asleep = self.display_sleep.stop_display_sleep();
        self.tracker = None;
        self.last_frame_at = None;
        self.last_check = None;
        self.clear_presence_preview(cx);
        if phase == PresencePhase::Off {
            self.session = None;
            self.display_error = None;
        }
        self.phase = phase;
        if asleep {
            self.send_display_power(true, cx);
        }
        let hold = if self.always_on {
            PresenceHold::Awake
        } else {
            PresenceHold::Off
        };
        self.set_power_hold(hold, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::{Duration, Instant, PRESENCE_FRAME_DEADLINE, presence_frames_stalled};

    #[test]
    fn awake_watchdog_waits_for_the_frame_deadline() {
        let start = Instant::now();
        assert_eq!(
            super::camera_watchdog_delay(Some(start), false, start),
            PRESENCE_FRAME_DEADLINE
        );
        let late = start + PRESENCE_FRAME_DEADLINE - Duration::from_millis(25);
        assert_eq!(
            super::camera_watchdog_delay(Some(start), false, late),
            Duration::from_millis(25)
        );
        assert_eq!(
            super::camera_watchdog_delay(Some(start), true, late),
            Duration::from_millis(25)
        );
    }

    #[test]
    fn stalled_camera_frames_stop_detection() {
        let start = Instant::now();
        let deadline = start + PRESENCE_FRAME_DEADLINE;
        assert!(!presence_frames_stalled(None, deadline));
        assert!(!presence_frames_stalled(
            Some(start),
            deadline - Duration::from_secs(1)
        ));
        assert!(presence_frames_stalled(Some(start), deadline));
    }
}
