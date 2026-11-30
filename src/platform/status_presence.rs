//! Camera sleep: keep the display on while a person is in view,
//! sleep it after a set time with no person, and wake it when a person returns.
//!
//! Frames stay in memory on this device. The bundled detector checks each
//! frame once, and the worker drops it. Nothing is saved or uploaded.

mod presence_camera;
mod presence_detector;

use std::{
    num::NonZeroU32,
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::ensure;
use futures_lite::future::race;
use gpui::{App, AppContext as _, Context, Entity, RenderImage, Task};
use image::{Frame, RgbImage};
use serde::{Deserialize, Serialize};

use super::status_power::{PresenceHold, StatusPower, set_status_display_power};
pub(crate) use presence_camera::PresenceCameraChoice;
use presence_camera::{
    PresenceFailure, PresencePreview, PresenceSignal, list_presence_cameras, run_presence_camera,
};

/// Default time with no person before the display sleeps: five minutes.
pub(crate) const DEFAULT_PRESENCE_TIMEOUT_SECONDS: NonZeroU32 = NonZeroU32::MIN.saturating_add(299);
/// Shortest allowed time with no person, so one missed frame cannot sleep the display.
pub(crate) const MIN_PRESENCE_TIMEOUT_SECONDS: u32 = 10;
/// Longest allowed time with no person: one day.
pub(crate) const MAX_PRESENCE_TIMEOUT_SECONDS: u32 = 24 * 60 * 60;
/// Wait time before the camera opens again after a failure.
const PRESENCE_RETRY_DELAY: Duration = Duration::from_secs(30);
/// The controller checks the absence timer at this interval.
const PRESENCE_TICK: Duration = Duration::from_secs(1);

/// Saved camera sleep settings from the Settings menu.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PresenceSettings {
    /// The user turned on camera sleep. Off by default.
    pub enabled: bool,
    /// Time with no person before the display sleeps.
    pub absence_timeout_seconds: NonZeroU32,
    /// ID of the chosen camera. `None` uses the first camera.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camera: Option<String>,
}

impl Default for PresenceSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            absence_timeout_seconds: DEFAULT_PRESENCE_TIMEOUT_SECONDS,
            camera: None,
        }
    }
}

impl PresenceSettings {
    /// Time with no person before the display sleeps.
    pub fn absence_timeout(&self) -> Duration {
        Duration::from_secs(u64::from(self.absence_timeout_seconds.get()))
    }

    /// Rejects a saved timeout outside 10 seconds to one day.
    pub fn validate_presence_settings(&self) -> anyhow::Result<()> {
        let seconds = self.absence_timeout_seconds.get();
        ensure!(
            (MIN_PRESENCE_TIMEOUT_SECONDS..=MAX_PRESENCE_TIMEOUT_SECONDS).contains(&seconds),
            "sleep time must be from 10 seconds to 24 hours"
        );
        Ok(())
    }
}

/// Display command from the absence timer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PresenceDisplayCommand {
    Sleep,
    Wake,
}

/// Absence timer: decides when the display sleeps and wakes.
#[derive(Clone, Copy, Debug)]
struct PresenceTracker {
    timeout: Duration,
    last_seen: Instant,
    asleep: bool,
}

impl PresenceTracker {
    /// Starts the timer as if a person was seen now.
    fn new_presence_tracker(timeout: Duration, now: Instant) -> Self {
        Self {
            timeout,
            last_seen: now,
            asleep: false,
        }
    }

    /// Records one checked frame.
    fn observe_frame(&mut self, person: bool, now: Instant) -> Option<PresenceDisplayCommand> {
        if person {
            self.last_seen = now;
            if self.asleep {
                self.asleep = false;
                return Some(PresenceDisplayCommand::Wake);
            }
            return None;
        }
        self.check_absence(now)
    }

    /// Time left before the display sleeps with no person.
    fn time_until_sleep(&self, now: Instant) -> Duration {
        self.timeout
            .saturating_sub(now.saturating_duration_since(self.last_seen))
    }

    /// Sleeps the display after the timeout with no person.
    fn check_absence(&mut self, now: Instant) -> Option<PresenceDisplayCommand> {
        if !self.asleep && now.saturating_duration_since(self.last_seen) >= self.timeout {
            self.asleep = true;
            return Some(PresenceDisplayCommand::Sleep);
        }
        None
    }

    /// Keeps the display on and starts a new absence period.
    fn cancel_sleep(&mut self, now: Instant) {
        self.asleep = false;
        self.last_seen = now;
    }
}

/// Time left as minutes and seconds, such as `4:05`.
fn presence_countdown_text(left: Duration) -> String {
    let seconds = left.as_secs();
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

/// Converts a preview frame to a GPUI image. GPUI images are BGRA.
fn presence_preview_render_image(frame: RgbImage) -> Arc<RenderImage> {
    // Mirror the frame, as camera previews usually do.
    let frame = image::imageops::flip_horizontal(&frame);
    let mut pixels = image::DynamicImage::ImageRgb8(frame).into_rgba8();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Arc::new(RenderImage::new(vec![Frame::new(pixels)]))
}

/// Whether the app can sleep its display with a session-wide power command.
///
/// Every supported power command turns off all displays of the session. Use
/// it only when the dashboard has the only display, so no other display goes dark.
fn check_display_sleep_scope(display_count: usize) -> Result<(), String> {
    match display_count {
        1 => Ok(()),
        0 => Err("No display is connected.".into()),
        count => Err(format!("Sleep needs one display. {count} are connected.")),
    }
}

/// Serializes display power commands, so the latest request wins.
///
/// One command runs at a time. A request during a command waits. When the
/// command finishes, the queue sends the latest request if it differs, so a
/// wake after a slow sleep always reaches the display last.
#[derive(Debug, Default)]
struct DisplayPowerQueue {
    /// Latest requested display power: `true` is on.
    desired: Option<bool>,
    /// Command that runs now.
    in_flight: Option<bool>,
}

impl DisplayPowerQueue {
    /// Records a request. Returns the command to start now, if none runs.
    fn request_display_power(&mut self, on: bool) -> Option<bool> {
        self.desired = Some(on);
        if self.in_flight.is_some() {
            return None;
        }
        self.in_flight = Some(on);
        Some(on)
    }

    /// Marks the running command done. Returns the next command to start.
    fn finish_display_power(&mut self, finished: bool) -> Option<bool> {
        self.in_flight = None;
        let next = self.desired.filter(|&desired| desired != finished)?;
        self.in_flight = Some(next);
        Some(next)
    }
}

/// Phase of the camera worker.
#[derive(Clone, Debug, PartialEq, Eq)]
enum PresencePhase {
    Off,
    Starting,
    WaitingForPermission,
    Watching,
    Unavailable(PresenceFailure),
}

/// Controls the camera worker, the absence timer, and the display power.
pub(crate) struct StatusPresence {
    settings: PresenceSettings,
    power: Entity<StatusPower>,
    phase: PresencePhase,
    tracker: Option<PresenceTracker>,
    display_error: Option<String>,
    display_power: DisplayPowerQueue,
    session: Option<Task<()>>,
    cameras: Vec<PresenceCameraChoice>,
    camera_list: Option<Task<()>>,
    /// Result of the newest checked frame, for the camera check.
    last_check: Option<PresenceCheck>,
    /// Shared with the camera worker. Filled only while the Advanced page is open.
    preview: Arc<PresencePreview>,
    preview_image: Option<Arc<RenderImage>>,
}

/// Result of one checked frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PresenceCheck {
    person: bool,
    /// Person score in percent.
    score: u8,
}

impl StatusPresence {
    /// Applies the saved settings. The camera opens only when the user turned it on.
    pub(crate) fn new_status_presence(
        settings: PresenceSettings,
        power: Entity<StatusPower>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut presence = Self {
            settings: PresenceSettings::default(),
            power,
            phase: PresencePhase::Off,
            tracker: None,
            display_error: None,
            display_power: DisplayPowerQueue::default(),
            session: None,
            cameras: Vec::new(),
            camera_list: None,
            last_check: None,
            preview: Arc::default(),
            preview_image: None,
        };
        presence.apply_presence_settings(settings, cx);
        presence
    }

    /// The settings in use.
    pub(crate) fn presence_settings(&self) -> &PresenceSettings {
        &self.settings
    }

    /// Connected cameras from the last camera list.
    pub(crate) fn presence_cameras(&self) -> &[PresenceCameraChoice] {
        &self.cameras
    }

    /// Lists the connected cameras again, off the UI thread.
    pub(crate) fn refresh_presence_cameras(&mut self, cx: &mut Context<Self>) {
        let cameras = cx.background_spawn(async { list_presence_cameras() });
        self.camera_list = Some(cx.spawn(async move |presence, cx| {
            let cameras = cameras.await.unwrap_or_else(|failure| {
                log::debug!("could not list cameras: {failure:?}");
                Vec::new()
            });
            if let Err(error) = presence.update(cx, |presence, cx| {
                presence.cameras = cameras;
                cx.notify();
            }) {
                log::debug!("camera sleep closed: {error}");
            }
        }));
    }

    /// Starts or stops detection, changes the camera, or changes the timeout.
    pub(crate) fn apply_presence_settings(
        &mut self,
        settings: PresenceSettings,
        cx: &mut Context<Self>,
    ) {
        let was_enabled = self.settings.enabled;
        let camera_changed = self.settings.camera != settings.camera;
        self.settings = settings;
        if let Some(tracker) = &mut self.tracker {
            tracker.timeout = self.settings.absence_timeout();
        }
        match (was_enabled, self.settings.enabled) {
            (false, true) => self.start_presence_session(cx),
            (true, false) => self.stop_presence_detection(PresencePhase::Off, cx),
            (true, true) if camera_changed => {
                self.stop_presence_detection(PresencePhase::Off, cx);
                self.start_presence_session(cx);
            }
            _ => {}
        }
        cx.notify();
    }

    /// Problem to show under the Sleep settings, if any.
    pub(crate) fn presence_notice_text(&self) -> Option<String> {
        match &self.phase {
            PresencePhase::WaitingForPermission => {
                Some("Allow camera access in the system prompt.".into())
            }
            PresencePhase::Unavailable(failure) => Some(failure.presence_failure_text()),
            PresencePhase::Off | PresencePhase::Starting | PresencePhase::Watching => {
                self.display_error.clone()
            }
        }
    }

    /// Camera check line for the Advanced page: what the camera sees now.
    pub(crate) fn presence_status_text(&self) -> Option<String> {
        match &self.phase {
            PresencePhase::Starting => Some("Starting the camera.".into()),
            PresencePhase::Watching => Some(match (self.last_check, self.tracker) {
                (None, _) => "Camera on. Checking the first frame.".into(),
                (Some(check), _) if check.person => format!("Person in view ({}%).", check.score),
                (Some(check), Some(tracker)) if tracker.asleep => {
                    format!("No one in view ({}%). The display sleeps.", check.score)
                }
                (Some(check), Some(tracker)) => format!(
                    "No one in view ({}%). Sleep in {}.",
                    check.score,
                    presence_countdown_text(tracker.time_until_sleep(Instant::now()))
                ),
                (Some(check), None) => format!("No one in view ({}%).", check.score),
            }),
            PresencePhase::Off
            | PresencePhase::WaitingForPermission
            | PresencePhase::Unavailable(_) => None,
        }
    }

    /// The newest camera frame for the Advanced page, while the page is open.
    pub(crate) fn presence_preview_image(&self) -> Option<Arc<RenderImage>> {
        self.preview_image.clone()
    }

    /// Starts the camera preview while the Advanced page is open, and stops it after.
    pub(crate) fn set_presence_preview(&mut self, open: bool, cx: &mut Context<Self>) {
        self.preview.set_preview_wanted(open);
        if !open {
            self.clear_presence_preview(cx);
        }
    }

    fn clear_presence_preview(&mut self, cx: &mut Context<Self>) {
        if let Some(image) = self.preview_image.take() {
            cx.drop_image(image, None);
        }
    }

    /// Shows the newest preview frame and releases the one it replaces.
    fn show_presence_preview(&mut self, cx: &mut Context<Self>) {
        let Some(frame) = self.preview.take_preview_frame() else {
            return;
        };
        self.clear_presence_preview(cx);
        self.preview_image = Some(presence_preview_render_image(frame));
    }

    fn start_presence_session(&mut self, cx: &mut Context<Self>) {
        self.phase = PresencePhase::Starting;
        self.refresh_presence_cameras(cx);
        let camera = self.settings.camera.clone();
        self.session = Some(cx.spawn(async move |presence, cx| {
            loop {
                let (stop_sender, stop) = std::sync::mpsc::channel::<()>();
                let (signal_sender, signals) = async_channel::bounded(8);
                let camera = camera.clone();
                let Ok(preview) = presence.update(cx, |presence, _| presence.preview.clone())
                else {
                    return;
                };
                let worker = std::thread::Builder::new()
                    .name("presence-camera".into())
                    .spawn(move || run_presence_camera(stop, signal_sender, camera, &preview));
                if let Err(error) = worker {
                    let failure = PresenceFailure::CameraError(format!(
                        "could not start the camera thread: {error}"
                    ));
                    if presence
                        .update(cx, |presence, cx| {
                            presence.handle_presence_signal(PresenceSignal::Failed(failure), cx)
                        })
                        .is_err()
                    {
                        return;
                    }
                }
                loop {
                    let next = race(async { Some(signals.recv().await) }, async {
                        cx.background_executor().timer(PRESENCE_TICK).await;
                        None
                    })
                    .await;
                    let watching = presence.update(cx, |presence, cx| match next {
                        Some(Ok(signal)) => presence.handle_presence_signal(signal, cx),
                        Some(Err(_)) => presence.handle_presence_signal(
                            PresenceSignal::Failed(PresenceFailure::CameraError(
                                "the camera worker stopped".into(),
                            )),
                            cx,
                        ),
                        None => {
                            presence.check_presence_timer(cx);
                            true
                        }
                    });
                    match watching {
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
                self.set_power_hold(PresenceHold::Awake, cx);
                true
            }
            PresenceSignal::FrameChecked { person, score } => {
                log::debug!("camera sleep frame: person {person}, score {score}%");
                self.last_check = Some(PresenceCheck { person, score });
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

    fn check_presence_timer(&mut self, cx: &mut Context<Self>) {
        let Some(tracker) = &mut self.tracker else {
            return;
        };
        if let Some(command) = tracker.check_absence(Instant::now()) {
            self.run_display_command(command, cx);
            cx.notify();
        }
    }

    /// Stops watching. The display wakes if it sleeps, and normal idle rules apply.
    fn stop_presence_detection(&mut self, phase: PresencePhase, cx: &mut Context<Self>) {
        let asleep = self.tracker.is_some_and(|tracker| tracker.asleep);
        self.tracker = None;
        self.last_check = None;
        self.clear_presence_preview(cx);
        if phase == PresencePhase::Off {
            self.session = None;
            self.display_error = None;
        }
        self.phase = phase;
        if asleep {
            self.wake_display(cx);
        }
        self.set_power_hold(PresenceHold::Off, cx);
    }

    fn run_display_command(&mut self, command: PresenceDisplayCommand, cx: &mut Context<Self>) {
        match command {
            PresenceDisplayCommand::Sleep => self.sleep_display(cx),
            PresenceDisplayCommand::Wake => {
                self.wake_display(cx);
                self.set_power_hold(PresenceHold::Awake, cx);
            }
        }
    }

    fn sleep_display(&mut self, cx: &mut Context<Self>) {
        if let Err(limitation) = check_display_sleep_scope(cx.displays().len()) {
            log::info!("camera sleep skipped: {limitation}");
            self.display_error = Some(limitation);
            if let Some(tracker) = &mut self.tracker {
                tracker.cancel_sleep(Instant::now());
            }
            return;
        }
        self.display_error = None;
        // Release the display hold first. The system hold keeps the computer
        // awake, so detection continues while the display sleeps.
        self.set_power_hold(PresenceHold::Asleep, cx);
        self.send_display_power(false, cx);
    }

    fn wake_display(&mut self, cx: &mut Context<Self>) {
        self.send_display_power(true, cx);
    }

    fn send_display_power(&mut self, on: bool, cx: &mut Context<Self>) {
        if let Some(command) = self.display_power.request_display_power(on) {
            self.start_display_power(command, cx);
        }
    }

    fn start_display_power(&mut self, on: bool, cx: &mut Context<Self>) {
        let change = cx.background_spawn(set_status_display_power(on));
        cx.spawn(async move |presence, cx| {
            let result = change.await;
            if let Err(error) = presence.update(cx, |presence, cx| {
                presence.finish_display_power(on, result, cx)
            }) {
                log::debug!("camera sleep closed: {error}");
            }
        })
        .detach();
    }

    /// Reports a finished display command and starts the next queued one.
    fn finish_display_power(
        &mut self,
        on: bool,
        result: anyhow::Result<()>,
        cx: &mut Context<Self>,
    ) {
        if let Err(error) = result {
            log::warn!(
                "could not {} the display: {error:#}",
                if on { "wake" } else { "sleep" }
            );
            if on {
                self.display_error = Some(format!("Could not wake the display: {error:#}."));
            } else {
                self.display_error = Some(format!("Could not sleep the display: {error:#}."));
                // The display did not sleep. Do not wait for a wake that has nothing to undo.
                if let Some(tracker) = self.tracker.as_mut().filter(|tracker| tracker.asleep) {
                    tracker.cancel_sleep(Instant::now());
                    self.set_power_hold(PresenceHold::Awake, cx);
                }
            }
        }
        if let Some(next) = self.display_power.finish_display_power(on) {
            self.start_display_power(next, cx);
        }
        cx.notify();
    }

    fn set_power_hold(&self, hold: PresenceHold, cx: &mut App) {
        self.power
            .update(cx, |power, cx| power.set_presence_hold(hold, cx));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TIMEOUT: Duration = Duration::from_secs(30);

    #[test]
    fn camera_check_counts_down_to_sleep() {
        let start = Instant::now();
        let tracker = PresenceTracker::new_presence_tracker(TIMEOUT, start);
        assert_eq!(tracker.time_until_sleep(start), TIMEOUT);
        assert_eq!(
            tracker.time_until_sleep(start + Duration::from_secs(25)),
            Duration::from_secs(5)
        );
        assert_eq!(
            tracker.time_until_sleep(start + TIMEOUT * 2),
            Duration::ZERO
        );
        assert_eq!(presence_countdown_text(Duration::from_secs(245)), "4:05");
        assert_eq!(presence_countdown_text(Duration::ZERO), "0:00");
    }

    #[test]
    fn camera_preview_is_mirrored_bgra() {
        let mut frame = RgbImage::new(2, 1);
        frame.put_pixel(0, 0, image::Rgb([255, 0, 0]));
        frame.put_pixel(1, 0, image::Rgb([0, 0, 255]));
        let image = presence_preview_render_image(frame);
        let bytes = image.as_bytes(0).unwrap();
        // Blue moves to the left. BGRA puts blue first.
        assert_eq!(&bytes[..4], &[255, 0, 0, 255]);
        assert_eq!(&bytes[4..8], &[0, 0, 255, 255]);
    }

    #[test]
    fn display_sleeps_after_the_absence_timeout() {
        let start = Instant::now();
        let mut tracker = PresenceTracker::new_presence_tracker(TIMEOUT, start);
        assert_eq!(
            tracker.observe_frame(false, start + Duration::from_secs(29)),
            None
        );
        assert_eq!(
            tracker.check_absence(start + TIMEOUT),
            Some(PresenceDisplayCommand::Sleep)
        );
        assert_eq!(tracker.check_absence(start + TIMEOUT * 2), None);
        assert!(tracker.asleep);
    }

    #[test]
    fn a_person_resets_the_timer_and_wakes_the_display() {
        let start = Instant::now();
        let mut tracker = PresenceTracker::new_presence_tracker(TIMEOUT, start);
        let seen = start + Duration::from_secs(20);
        assert_eq!(tracker.observe_frame(true, seen), None);
        assert_eq!(tracker.check_absence(start + TIMEOUT), None);
        assert_eq!(
            tracker.check_absence(seen + TIMEOUT),
            Some(PresenceDisplayCommand::Sleep)
        );
        assert_eq!(tracker.observe_frame(false, seen + TIMEOUT * 2), None);
        assert_eq!(
            tracker.observe_frame(true, seen + TIMEOUT * 3),
            Some(PresenceDisplayCommand::Wake)
        );
        assert_eq!(tracker.observe_frame(true, seen + TIMEOUT * 3), None);
    }

    #[test]
    fn cancelled_sleep_starts_a_new_absence_period() {
        let start = Instant::now();
        let mut tracker = PresenceTracker::new_presence_tracker(TIMEOUT, start);
        assert_eq!(
            tracker.check_absence(start + TIMEOUT),
            Some(PresenceDisplayCommand::Sleep)
        );
        tracker.cancel_sleep(start + TIMEOUT);
        assert!(!tracker.asleep);
        assert_eq!(
            tracker.check_absence(start + TIMEOUT * 2 - Duration::from_secs(1)),
            None
        );
        assert_eq!(
            tracker.check_absence(start + TIMEOUT * 2),
            Some(PresenceDisplayCommand::Sleep)
        );
    }

    #[test]
    fn wake_after_an_unfinished_sleep_runs_last() {
        let mut queue = DisplayPowerQueue::default();
        assert_eq!(queue.request_display_power(false), Some(false));
        // A person returns while the sleep command still runs.
        assert_eq!(queue.request_display_power(true), None);
        assert_eq!(queue.finish_display_power(false), Some(true));
        assert_eq!(queue.finish_display_power(true), None);
    }

    #[test]
    fn display_queue_sends_only_the_latest_request() {
        let mut queue = DisplayPowerQueue::default();
        assert_eq!(queue.request_display_power(true), Some(true));
        assert_eq!(queue.request_display_power(false), None);
        assert_eq!(queue.request_display_power(true), None);
        // The latest request matches the finished command, so nothing more runs.
        assert_eq!(queue.finish_display_power(true), None);
        assert_eq!(queue.request_display_power(false), Some(false));
        assert_eq!(queue.request_display_power(true), None);
        assert_eq!(queue.request_display_power(false), None);
        assert_eq!(queue.finish_display_power(false), None);
    }

    #[test]
    fn display_sleep_needs_a_single_display() {
        assert_eq!(check_display_sleep_scope(1), Ok(()));
        assert!(check_display_sleep_scope(0).is_err());
        let limitation = check_display_sleep_scope(2).unwrap_err();
        assert_eq!(limitation, "Sleep needs one display. 2 are connected.");
    }

    #[test]
    fn settings_default_to_off_and_check_the_timeout() {
        let settings = PresenceSettings::default();
        assert!(!settings.enabled);
        assert_eq!(settings.absence_timeout(), Duration::from_secs(300));
        settings.validate_presence_settings().unwrap();
        for seconds in [9, MAX_PRESENCE_TIMEOUT_SECONDS + 1] {
            let settings = PresenceSettings {
                enabled: true,
                absence_timeout_seconds: NonZeroU32::new(seconds).unwrap(),
                camera: None,
            };
            assert!(settings.validate_presence_settings().is_err());
        }
    }
}
