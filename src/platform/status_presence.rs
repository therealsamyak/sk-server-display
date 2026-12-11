//! Camera sleep: sleep the display after a set time with no person in view,
//! and wake it when a person returns. The operating system lock still applies.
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
use gpui::{App, AppContext as _, Context, Entity, RenderImage, Subscription, Task};
use image::{Frame, RgbImage};
use serde::{Deserialize, Serialize};

use super::status_power::{
    DisplaySleepRefused, PresenceHold, StatusPower, display_power_window,
    display_sleep_power_limit, set_status_display_power,
};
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
/// Wait time before a failed wake runs again while detection is off.
const WAKE_RETRY_DELAY: Duration = Duration::from_secs(10);
/// Longest wait for the previous camera thread to stop before a new one starts.
///
/// Longer than one camera check can block, so a healthy camera always stops in time.
const CAMERA_WORKER_STOP_GRACE: Duration = Duration::from_secs(8);
/// Longest wait at quit for display commands. A running Linux sleep can run a
/// display count helper and a power helper, and the wake runs one more. Each
/// helper has a ten-second deadline, plus time to reap it and poll.
const EXIT_DISPLAY_SETTLE: Duration = Duration::from_secs(33);
const EXIT_DISPLAY_POLL: Duration = Duration::from_millis(50);
const CAMERA_WORKER_POLL: Duration = Duration::from_millis(100);
/// Longest wait for a camera frame. After it, the camera counts as stopped,
/// so a stalled camera never reads as absence.
const PRESENCE_FRAME_DEADLINE: Duration = Duration::from_secs(20);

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

/// Start of the error shown when the display does not wake.
const WAKE_ERROR_PREFIX: &str = "Could not wake the display: ";
const SLEEP_ERROR_PREFIX: &str = "Could not sleep the display: ";
/// Shown when the computer cannot be kept awake while the display sleeps.
const DISPLAY_HOLD_FAILED_TEXT: &str =
    "Sleep needs the computer to stay awake, and the system did not allow it.";

/// True when the camera opened but sent no frame within the deadline.
fn presence_frames_stalled(last_frame_at: Option<Instant>, now: Instant) -> bool {
    last_frame_at.is_some_and(|last| now.saturating_duration_since(last) >= PRESENCE_FRAME_DEADLINE)
}

/// What a display sleep does after the system hold changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DisplayHoldStep {
    /// Nothing to do, or the hold is still starting.
    Wait,
    /// The hold is active. Send the waiting sleep.
    SendSleep,
    /// The hold failed before the sleep was sent. Keep the display on.
    CancelSleep,
    /// The hold failed while the display sleeps. Wake it.
    WakeDisplay,
}

/// Selects the display step for a waiting sleep, a sleeping display, and the
/// system hold: `Some(true)` active, `Some(false)` failed, `None` starting.
fn display_hold_step(
    sleep_pending: bool,
    asleep: bool,
    hold_ready: Option<bool>,
) -> DisplayHoldStep {
    match (hold_ready, sleep_pending, asleep) {
        (Some(true), true, _) => DisplayHoldStep::SendSleep,
        (Some(false), true, _) => DisplayHoldStep::CancelSleep,
        (Some(false), false, true) => DisplayHoldStep::WakeDisplay,
        _ => DisplayHoldStep::Wait,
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
            return std::mem::take(&mut self.asleep).then_some(PresenceDisplayCommand::Wake);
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
    /// Whether a command is running.
    in_flight: bool,
}

impl DisplayPowerQueue {
    /// Records a request. Returns the command to start now, if none runs.
    fn request_display_power(&mut self, on: bool) -> Option<bool> {
        self.desired = Some(on);
        (!std::mem::replace(&mut self.in_flight, true)).then_some(on)
    }

    /// Settles a sleep refused before its command ran: the display stays on,
    /// and a queued wake is dropped. Returns a wake to start only when an
    /// earlier sleep can still keep the display dark.
    fn refuse_display_sleep(&mut self, wake_owed: bool) -> Option<bool> {
        self.desired = Some(true);
        self.finish_display_power(!wake_owed)
    }

    /// Marks the running command done. Returns the next command to start.
    fn finish_display_power(&mut self, finished: bool) -> Option<bool> {
        let next = self.desired.filter(|&desired| desired != finished);
        self.in_flight = next.is_some();
        next
    }
}

/// True when a sleep reached the display or is running, so stopping camera
/// sleep must wake it. A sleep that waits for the system hold never ran.
fn display_may_be_dark(wake_owed: bool, sleep_pending: bool) -> bool {
    wake_owed && !sleep_pending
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
    /// The display sleeps once the system hold keeps the computer awake.
    sleep_pending: bool,
    /// When the worker last reported a frame, or the camera opened.
    last_frame_at: Option<Instant>,
    /// A sleep reached the display, and no wake succeeded after it.
    wake_owed: bool,
    wake_retry: Option<Task<()>>,
    /// The camera thread. A camera read can block in the system. A new
    /// thread starts only after the old one ends, so two never hold the camera.
    camera_worker: Option<std::thread::JoinHandle<()>>,
    session: Option<Task<()>>,
    cameras: Vec<PresenceCameraChoice>,
    camera_list: Option<Task<()>>,
    /// Result of the newest checked frame, for the camera check.
    last_check: Option<PresenceCheck>,
    /// Shared with the camera worker. Filled only while the Advanced page is open.
    preview: Arc<PresencePreview>,
    preview_image: Option<Arc<RenderImage>>,
    /// The app quits after the display settles. No new sleep starts.
    exiting: bool,
    _power_watch: Subscription,
    _quit_watch: Subscription,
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
        let power_watch = cx.observe(&power, |presence, _, cx| presence.check_power_hold(cx));
        let quit_watch = cx.on_app_quit(|presence, cx| presence.wake_on_native_quit(cx));
        let mut presence = Self {
            settings: PresenceSettings::default(),
            power,
            phase: PresencePhase::Off,
            tracker: None,
            display_error: None,
            display_power: DisplayPowerQueue::default(),
            sleep_pending: false,
            last_frame_at: None,
            wake_owed: false,
            wake_retry: None,
            camera_worker: None,
            session: None,
            cameras: Vec::new(),
            camera_list: None,
            last_check: None,
            preview: Arc::default(),
            preview_image: None,
            exiting: false,
            _power_watch: power_watch,
            _quit_watch: quit_watch,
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
        // A short-lived thread, because Windows camera calls set up COM on
        // their thread and keep it until the thread ends.
        let (sender, receiver) = async_channel::bounded(1);
        let thread = std::thread::Builder::new()
            .name("presence-camera-list".into())
            .spawn(move || {
                if sender.send_blocking(list_presence_cameras()).is_err() {
                    log::debug!("camera list arrived after the page closed");
                }
            });
        if let Err(error) = thread {
            log::debug!("could not start the camera list thread: {error}");
        }
        self.camera_list = Some(cx.spawn(async move |presence, cx| {
            let cameras = match receiver.recv().await {
                Ok(Ok(cameras)) => cameras,
                Ok(Err(failure)) => {
                    log::debug!("could not list cameras: {failure:?}");
                    Vec::new()
                }
                Err(_) => Vec::new(),
            };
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
    fn stop_presence_detection(&mut self, phase: PresencePhase, cx: &mut Context<Self>) {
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

    fn run_display_command(&mut self, command: PresenceDisplayCommand, cx: &mut Context<Self>) {
        match command {
            PresenceDisplayCommand::Sleep => self.sleep_display(cx),
            PresenceDisplayCommand::Wake => {
                // A sleep that waits for the system hold never reached the display.
                if !std::mem::take(&mut self.sleep_pending) {
                    self.send_display_power(true, cx);
                }
                self.set_power_hold(PresenceHold::Awake, cx);
            }
        }
    }

    fn sleep_display(&mut self, cx: &mut Context<Self>) {
        if self.exiting || self.display_sleep_blocked(cx) {
            return;
        }
        self.display_error = None;
        // Swap the display hold for a system-only hold. The display sleeps
        // only after the system hold is active, so the computer stays awake
        // and detection continues while the display sleeps.
        self.set_power_hold(PresenceHold::Asleep, cx);
        self.sleep_pending = true;
        self.check_power_hold(cx);
    }

    /// Sends a waiting sleep once the system hold is active. Keeps the display
    /// on when the hold fails, because the computer could then suspend and
    /// stop detection.
    fn check_power_hold(&mut self, cx: &mut Context<Self>) {
        let asleep = self.tracker.is_some_and(|tracker| tracker.asleep);
        let step = display_hold_step(
            self.sleep_pending,
            asleep,
            self.power.read(cx).system_hold_ready(),
        );
        match step {
            DisplayHoldStep::Wait => {}
            DisplayHoldStep::SendSleep => {
                self.sleep_pending = false;
                self.send_display_power(false, cx);
            }
            DisplayHoldStep::CancelSleep | DisplayHoldStep::WakeDisplay => {
                self.sleep_pending = false;
                self.cancel_display_sleep(DISPLAY_HOLD_FAILED_TEXT.into(), cx);
                if step == DisplayHoldStep::WakeDisplay {
                    self.send_display_power(true, cx);
                }
            }
        }
    }

    /// Wakes a sleeping display when the power state stops allowing sleep,
    /// such as a Windows Modern Standby laptop that goes on battery.
    fn check_power_limit_while_asleep(&mut self, cx: &mut Context<Self>) {
        if !self.sleep_pending
            && self.tracker.is_some_and(|tracker| tracker.asleep)
            && let Some(limitation) = display_sleep_power_limit()
        {
            self.cancel_display_sleep(limitation, cx);
            self.send_display_power(true, cx);
        }
    }

    /// True when the display must stay on: other displays are connected, or
    /// the power state cannot keep the computer awake.
    fn display_sleep_blocked(&mut self, cx: &mut Context<Self>) -> bool {
        let limitation = check_display_sleep_scope(cx.displays().len())
            .err()
            .or_else(display_sleep_power_limit);
        let Some(limitation) = limitation else {
            return false;
        };
        log::info!("camera sleep skipped: {limitation}");
        self.cancel_display_sleep(limitation, cx);
        true
    }

    /// Keeps the display on, shows why, and starts a new absence period.
    fn cancel_display_sleep(&mut self, reason: String, cx: &mut Context<Self>) {
        self.display_error = Some(reason);
        if let Some(tracker) = &mut self.tracker {
            tracker.cancel_sleep(Instant::now());
            self.set_power_hold(PresenceHold::Awake, cx);
        }
        cx.notify();
    }

    fn send_display_power(&mut self, on: bool, cx: &mut Context<Self>) {
        if let Some(command) = self.display_power.request_display_power(on) {
            self.start_display_power(command, cx);
        }
    }

    fn start_display_power(&mut self, on: bool, cx: &mut Context<Self>) {
        // A sleep can wait in the queue. Check the displays again before it
        // runs, and never start one while the app quits.
        if !on && (self.exiting || self.display_sleep_blocked(cx)) {
            if let Some(next) = self.display_power.finish_display_power(on) {
                self.start_display_power(next, cx);
            }
            return;
        }
        let wake_was_owed = self.wake_owed;
        if !on {
            self.wake_owed = true;
        }
        self.wake_retry = None;
        let window = display_power_window(cx);
        let change = cx.background_spawn(set_status_display_power(on, window));
        cx.spawn(async move |presence, cx| {
            let result = change.await;
            if let Err(error) = presence.update(cx, |presence, cx| {
                presence.finish_display_power(on, wake_was_owed, result, cx)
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
        wake_was_owed: bool,
        result: anyhow::Result<()>,
        cx: &mut Context<Self>,
    ) {
        if let Err(error) = result {
            let prefix = if on {
                WAKE_ERROR_PREFIX
            } else {
                SLEEP_ERROR_PREFIX
            };
            let text = format!("{prefix}{error:#}.");
            let refused = !on && error.is::<DisplaySleepRefused>();
            // A failed wake repeats each frame. Log each new error once.
            if self.display_error.as_ref() != Some(&text) {
                let level = if refused {
                    log::Level::Info
                } else {
                    log::Level::Warn
                };
                log::log!(level, "{text}");
            }
            if refused {
                // The sleep command did not run. A wake would restart the
                // screen lock timer, so only send one if a prior sleep owes it.
                self.wake_owed = wake_was_owed;
                self.cancel_display_sleep(text, cx);
                if let Some(next) = self.display_power.refuse_display_sleep(wake_was_owed) {
                    self.start_display_power(next, cx);
                }
                return;
            }
            self.display_error = Some(text);
            if on {
                // The display can still be dark. Try again until a wake
                // succeeds, whether or not the camera sees a person.
                self.schedule_wake_retry(cx);
            } else {
                // The sleep can still take effect late, for example after a
                // timeout. Keep the display on and send a wake to settle it.
                if let Some(tracker) = self.tracker.as_mut().filter(|tracker| tracker.asleep) {
                    tracker.cancel_sleep(Instant::now());
                    self.set_power_hold(PresenceHold::Awake, cx);
                }
                self.display_power.request_display_power(true);
            }
        } else if on {
            self.wake_owed = false;
            // The display is on again. Remove an earlier wake error.
            if self
                .display_error
                .as_deref()
                .is_some_and(|error| error.starts_with(WAKE_ERROR_PREFIX))
            {
                self.display_error = None;
            }
        }
        if let Some(next) = self.display_power.finish_display_power(on) {
            self.start_display_power(next, cx);
        }
        cx.notify();
    }

    /// Stops camera sleep before the app quits, and wakes the display if a
    /// sleep reached it or is still running. The returned task ends once no
    /// display command runs, or after [`EXIT_DISPLAY_SETTLE`].
    ///
    /// A replacement process, such as an installed update, has no record of
    /// the sleep, so it would not wake the display for a returning person.
    /// The wake waits in the display command queue behind a running sleep, so
    /// a sleep never lands after it. The UI keeps running while it waits,
    /// which a Windows sleep needs to finish.
    pub(crate) fn settle_display_for_exit(&mut self, cx: &mut Context<Self>) -> Task<()> {
        self.exiting = true;
        self.stop_presence_detection(PresencePhase::Off, cx);
        self.wake_retry = None;
        cx.spawn(async move |presence, cx| {
            let deadline = Instant::now() + EXIT_DISPLAY_SETTLE;
            while presence
                .read_with(cx, |presence, _| presence.display_power.in_flight)
                .unwrap_or(false)
            {
                if Instant::now() >= deadline {
                    log::warn!("quitting before the display command finished");
                    return;
                }
                cx.background_executor().timer(EXIT_DISPLAY_POLL).await;
            }
        })
    }

    /// Best-effort wake for a quit that skips [`Self::settle_display_for_exit`],
    /// such as Quit from the macOS Dock. GPUI waits only briefly for it, so it
    /// runs only when no display command is running.
    fn wake_on_native_quit(
        &mut self,
        cx: &mut Context<Self>,
    ) -> impl std::future::Future<Output = ()> + use<> {
        let needed = !self.exiting && self.wake_owed && !self.display_power.in_flight;
        // `caffeinate` runs longer than GPUI waits at quit, so only start it.
        #[cfg(target_os = "macos")]
        let wake = needed.then(|| {
            cx.background_spawn(async { super::status_power::start_status_display_wake() })
        });
        #[cfg(not(target_os = "macos"))]
        let wake = needed.then(|| {
            let window = display_power_window(cx);
            cx.background_spawn(set_status_display_power(true, window))
        });
        async move {
            if let Some(wake) = wake
                && let Err(error) = wake.await
            {
                log::warn!("could not wake the display before quitting: {error:#}");
            }
        }
    }

    /// Tries a failed wake again later, until a wake succeeds or a new
    /// display command runs.
    fn schedule_wake_retry(&mut self, cx: &mut Context<Self>) {
        self.wake_retry = Some(cx.spawn(async move |presence, cx| {
            cx.background_executor().timer(WAKE_RETRY_DELAY).await;
            if let Err(error) = presence.update(cx, |presence, cx| {
                if presence.wake_owed {
                    presence.send_display_power(true, cx);
                }
            }) {
                log::debug!("camera sleep closed: {error}");
            }
        }));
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
    fn display_sleeps_only_after_the_system_hold_is_active() {
        use DisplayHoldStep::*;
        for (pending, asleep, supported, expected) in [
            (true, true, None, Wait),
            (true, true, Some(true), SendSleep),
            (true, true, Some(false), CancelSleep),
            (false, true, Some(false), WakeDisplay),
            (false, false, Some(false), Wait),
            (false, true, Some(true), Wait),
        ] {
            assert_eq!(display_hold_step(pending, asleep, supported), expected);
        }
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

    #[test]
    fn camera_check_counts_down_to_sleep() {
        let start = Instant::now();
        let tracker = PresenceTracker::new_presence_tracker(TIMEOUT, start);
        for (elapsed, remaining) in [(0, TIMEOUT.as_secs()), (25, 5), (TIMEOUT.as_secs() * 2, 0)] {
            assert_eq!(
                tracker.time_until_sleep(start + Duration::from_secs(elapsed)),
                Duration::from_secs(remaining)
            );
        }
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
    fn exit_wake_runs_after_a_running_sleep() {
        let mut queue = DisplayPowerQueue::default();
        // A sleep starts and owes a wake before its command finishes.
        assert_eq!(queue.request_display_power(false), Some(false));
        let wake_owed = true;
        // The app quits while the sleep runs. Stopping camera sleep queues a wake.
        assert!(display_may_be_dark(wake_owed, false));
        assert_eq!(queue.request_display_power(true), None);
        assert!(queue.in_flight, "the exit waits while a command runs");
        // The wake starts only after the sleep finishes, so it lands last.
        assert_eq!(queue.finish_display_power(false), Some(true));
        assert!(queue.in_flight);
        assert_eq!(queue.finish_display_power(true), None);
        assert!(
            !queue.in_flight,
            "the exit continues once the wake finishes"
        );
        // A sleep that waits for the system hold never reached the display.
        assert!(!display_may_be_dark(true, true));
        assert!(!display_may_be_dark(false, false));
    }

    #[test]
    fn refused_sleep_drops_a_queued_wake() {
        let mut queue = DisplayPowerQueue::default();
        assert_eq!(queue.request_display_power(false), Some(false));
        // A person returns while the sleep checks run, and then the sleep is refused.
        assert_eq!(queue.request_display_power(true), None);
        assert_eq!(queue.refuse_display_sleep(false), None);
        // An earlier sleep can still keep the display dark, so the wake runs.
        assert_eq!(queue.request_display_power(false), Some(false));
        assert_eq!(queue.refuse_display_sleep(true), Some(true));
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
