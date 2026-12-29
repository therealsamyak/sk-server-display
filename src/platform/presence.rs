//! Camera sleep: sleep the display after a set time with no person in view,
//! and wake it when a person returns. The operating system lock still applies.
//!
//! Frames stay in memory on this device. The bundled detector checks each
//! frame once, and the worker drops it. Nothing is saved or uploaded.

mod active_hours;
mod camera;
mod detector;
mod display_hold;
mod display_power;
mod display_sleep;
mod preview;
mod session;
mod tracker;

use std::{
    num::NonZeroU32,
    sync::{Arc, atomic::AtomicBool},
    time::{Duration, Instant},
};

use anyhow::ensure;
use gpui::{Context, Entity, RenderImage, Subscription, Task};
use serde::{Deserialize, Serialize};

use super::power::StatusPower;
pub(crate) use active_hours::{ActiveHours, TimeOfDay};
pub(crate) use camera::PresenceCameraChoice;
use camera::{PresenceFailure, PresencePreview, list_presence_cameras};
use display_sleep::DisplaySleep;
use tracker::{PresenceTracker, presence_countdown_text};

/// Default time with no person before the display sleeps: five minutes.
pub(crate) const DEFAULT_PRESENCE_TIMEOUT_SECONDS: NonZeroU32 = NonZeroU32::MIN.saturating_add(299);
/// Shortest allowed time with no person, so one missed frame cannot sleep the display.
pub(crate) const MIN_PRESENCE_TIMEOUT_SECONDS: u32 = 10;
/// Longest allowed time with no person: one day.
pub(crate) const MAX_PRESENCE_TIMEOUT_SECONDS: u32 = 24 * 60 * 60;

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
    /// Windows does not lock while the camera has the display off. Off by
    /// default, because anyone in view can then use the computer.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stay_signed_in: bool,
    /// Time of day when the display stays on without the camera.
    #[serde(default, skip_serializing_if = "ActiveHours::is_default")]
    pub active_hours: ActiveHours,
}

impl Default for PresenceSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            absence_timeout_seconds: DEFAULT_PRESENCE_TIMEOUT_SECONDS,
            camera: None,
            stay_signed_in: false,
            active_hours: ActiveHours::default(),
        }
    }
}

impl PresenceSettings {
    /// Time with no person before the display sleeps.
    pub fn absence_timeout(&self) -> Duration {
        Duration::from_secs(u64::from(self.absence_timeout_seconds.get()))
    }

    /// Rejects a saved timeout outside 10 seconds to one day, and equal active hours.
    pub fn validate_presence_settings(&self) -> anyhow::Result<()> {
        let seconds = self.absence_timeout_seconds.get();
        ensure!(
            (MIN_PRESENCE_TIMEOUT_SECONDS..=MAX_PRESENCE_TIMEOUT_SECONDS).contains(&seconds),
            "sleep time must be from 10 seconds to 24 hours"
        );
        self.active_hours.validate_active_hours()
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
    display_sleep: DisplaySleep,
    /// When the worker last reported a frame, or the camera opened.
    last_frame_at: Option<Instant>,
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
    /// Shared with the camera worker, which checks more often while it is set.
    /// Updated with each worker message.
    camera_display_off: Arc<AtomicBool>,
    preview_image: Option<Arc<RenderImage>>,
    /// The Advanced page is open and shows the camera, also in active hours.
    preview_open: bool,
    /// Camera detection is on, and active hours keep the display on now.
    always_on: bool,
    active_hours_watch: Option<Task<()>>,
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
    pub(crate) fn new(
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
            display_sleep: DisplaySleep::default(),
            last_frame_at: None,
            wake_retry: None,
            camera_worker: None,
            session: None,
            cameras: Vec::new(),
            camera_list: None,
            last_check: None,
            preview: Arc::default(),
            camera_display_off: Arc::default(),
            preview_image: None,
            preview_open: false,
            always_on: false,
            active_hours_watch: None,
            exiting: false,
            _power_watch: power_watch,
            _quit_watch: quit_watch,
        };
        // An earlier run ended while the display was off. This run would not
        // wake it for a person. The wake also restores the sign-in delay.
        #[cfg(target_os = "windows")]
        if super::power::sign_in_delay_suspended() {
            presence.send_display_power(true, cx);
        }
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
        let camera_changed = self.settings.camera != settings.camera;
        self.settings = settings;
        if let Some(tracker) = &mut self.tracker {
            tracker.timeout = self.settings.absence_timeout();
        }
        if camera_changed && self.session.is_some() {
            self.stop_presence_detection(PresencePhase::Off, cx);
        }
        self.watch_active_hours(cx);
        self.sync_presence_session(cx);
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
                (Some(check), _) if self.always_on => format!(
                    "No one in view ({}%). On until {}.",
                    check.score, self.settings.active_hours.end
                ),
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
}

#[cfg(test)]
mod tests {
    use super::{Duration, MAX_PRESENCE_TIMEOUT_SECONDS, NonZeroU32, PresenceSettings};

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
                ..PresenceSettings::default()
            };
            assert!(settings.validate_presence_settings().is_err());
        }
    }
}
