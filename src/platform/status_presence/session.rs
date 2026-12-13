use std::time::{Duration, Instant};

use futures_lite::future::race;
use gpui::Context;

use super::super::status_power::PresenceHold;
use super::display_power::display_may_be_dark;
use super::presence_camera::{PresenceFailure, PresenceSignal, run_presence_camera};
use super::{PresenceCheck, PresencePhase, PresenceTracker, StatusPresence};

/// Wait time before the camera opens again after a failure.
const PRESENCE_RETRY_DELAY: Duration = Duration::from_secs(30);
/// The controller checks the absence timer at this interval.
const PRESENCE_TICK: Duration = Duration::from_secs(1);
/// Longest wait for the previous camera thread to stop before a new one starts.
///
/// Longer than one camera check can block, so a healthy camera always stops in time.
const CAMERA_WORKER_STOP_GRACE: Duration = Duration::from_secs(8);
const CAMERA_WORKER_POLL: Duration = Duration::from_millis(100);
/// Longest wait for a camera frame. After it, the camera counts as stopped,
/// so a stalled camera never reads as absence.
const PRESENCE_FRAME_DEADLINE: Duration = Duration::from_secs(20);

/// True when the camera opened but sent no frame within the deadline.
fn presence_frames_stalled(last_frame_at: Option<Instant>, now: Instant) -> bool {
    last_frame_at.is_some_and(|last| now.saturating_duration_since(last) >= PRESENCE_FRAME_DEADLINE)
}

impl StatusPresence {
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
                let (preview, busy) = loop {
                    let Ok((preview, busy)) = presence.update(cx, |presence, _| {
                        let busy = presence
                            .camera_worker
                            .as_ref()
                            .is_some_and(|worker| !worker.is_finished());
                        (presence.preview.clone(), busy)
                    }) else {
                        return;
                    };
                    if !busy || waited >= CAMERA_WORKER_STOP_GRACE {
                        break (preview, busy);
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
                        .spawn(move || run_presence_camera(stop, signal_sender, camera, &preview))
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
                                cx.background_executor().timer(PRESENCE_TICK).await;
                                None
                            },
                        )
                        .await
                    };
                    match presence.update(cx, |presence, cx| match signal {
                        Some(signal) => presence.handle_presence_signal(
                            signal.unwrap_or_else(PresenceSignal::Failed),
                            cx,
                        ),
                        None => presence.check_presence_timer(cx),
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
                self.tracker = Some(PresenceTracker::new_presence_tracker(
                    self.settings.absence_timeout(),
                    now,
                ));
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
                let command = self
                    .tracker
                    .as_mut()
                    .and_then(|tracker| tracker.observe_frame(person, now));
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

    /// Stops watching. The display wakes if it sleeps, and normal idle rules apply.
    pub(super) fn stop_presence_detection(&mut self, phase: PresencePhase, cx: &mut Context<Self>) {
        let asleep = display_may_be_dark(self.wake_owed, self.sleep_pending);
        self.tracker = None;
        self.sleep_pending = false;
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
        self.set_power_hold(PresenceHold::Off, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::{Duration, Instant, PRESENCE_FRAME_DEADLINE, presence_frames_stalled};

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
