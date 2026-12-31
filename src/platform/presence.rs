//! Camera sleep: sleeps the display after a set time with no person in view, and wakes it
//! when a person returns. The lock of the operating system still applies.
//!
//! Frames stay in memory on this device. The bundled detector checks each frame once, and
//! the worker drops it. Nothing is saved or uploaded.

mod active_hours;
mod camera;
mod detector;
mod display_sleep;
mod session;

use std::{
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant},
};

use gpui::{Context, Entity, RenderImage, Subscription, Task};

use super::power::{
    DisplayPowerError, IdleRequest, StatusPower, connected_display_count,
    display_sleep_power_limit, set_display_power,
};
use crate::config::{ActiveHours, CameraSleepConfig};
pub(crate) use active_hours::TimeOfDay;
pub(crate) use camera::PresenceCameraChoice;
use camera::{CameraRequests, PresenceCheck};
use display_sleep::{CommandResult, DisplayCommand, DisplaySleep, Event};

/// Shown when the computer cannot be kept awake while the display sleeps.
const DISPLAY_HOLD_FAILED_TEXT: &str =
    "Sleep needs the computer to stay awake, and the system did not allow it.";
const WAKE_ERROR_PREFIX: &str = "Could not wake the display: ";
const SLEEP_ERROR_PREFIX: &str = "Could not sleep the display: ";

const WAKE_RETRY_DELAY: Duration = Duration::from_secs(10);
/// Longest wait at quit for display commands. A running Linux sleep can run two helpers, and
/// the wake runs one more, each with a deadline of ten seconds.
const EXIT_DISPLAY_SETTLE: Duration = Duration::from_secs(33);
const EXIT_DISPLAY_POLL: Duration = Duration::from_millis(50);
/// Longest delay after active hours start or end. A timer until the next change would miss a
/// clock or time zone change.
const ACTIVE_HOURS_POLL: Duration = Duration::from_secs(5);

impl CameraSleepConfig {
    fn absence_timeout(&self) -> Duration {
        Duration::from_secs(u64::from(self.absence_timeout_seconds.get()))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum CameraState {
    Off,
    Starting,
    WaitingForPermission,
    /// With the result of the newest frame.
    Watching(Option<PresenceCheck>),
    /// With the text for the user. The camera opens again after a delay.
    Unavailable(String),
}

/// Controls the camera worker and the display power.
pub(crate) struct StatusPresence {
    settings: CameraSleepConfig,
    /// The last active hours, to offer them again after the user turned them off.
    last_active_hours: ActiveHours,
    power: Entity<StatusPower>,
    started: Instant,
    display: DisplaySleep,
    display_error: Option<String>,
    camera: CameraState,
    session: Option<Task<()>>,
    cameras: Vec<PresenceCameraChoice>,
    camera_list: Option<Task<()>>,
    requests: Arc<CameraRequests>,
    preview_image: Option<Arc<RenderImage>>,
    /// Camera detection is on, and active hours keep the display on now.
    always_on: bool,
    active_hours_watch: Option<Task<()>>,
    _watches: [Subscription; 3],
}

impl StatusPresence {
    /// Applies the saved settings. The camera opens only when the user turned it on.
    pub(crate) fn new(
        settings: CameraSleepConfig,
        power: Entity<StatusPower>,
        cx: &mut Context<Self>,
    ) -> Self {
        let this = cx.weak_entity();
        let watches = [
            cx.observe(&power, |presence, _, cx| {
                presence.display_event(Event::HoldChanged, cx);
            }),
            cx.on_app_quit(Self::wake_on_native_quit),
            cx.on_system_wake(move |cx| {
                this.update(cx, Self::display_lit_by_system).ok();
            }),
        ];
        let mut presence = Self {
            display: DisplaySleep::new(settings.absence_timeout()),
            settings: CameraSleepConfig::default(),
            last_active_hours: ActiveHours::default(),
            power,
            started: Instant::now(),
            display_error: None,
            camera: CameraState::Off,
            session: None,
            cameras: Vec::new(),
            camera_list: None,
            requests: Arc::default(),
            preview_image: None,
            always_on: false,
            active_hours_watch: None,
            _watches: watches,
        };
        // An earlier run ended while the display was off, and this run would not wake it for a
        // person. The wake also restores the sign-in delay.
        #[cfg(target_os = "windows")]
        if super::power::sign_in_delay_suspended() {
            presence.display_event(Event::KeepOn, cx);
        }
        presence.apply_presence_settings(settings, cx);
        presence
    }

    /// Whether camera sleep has the display off, so nothing on it needs updates.
    /// False while the Advanced page shows the camera.
    pub(crate) fn display_asleep(&self) -> bool {
        self.display.display_asleep() && !self.preview_open()
    }

    /// Input or a system wake turned the display on without a person in view.
    pub(crate) fn display_lit_by_system(&mut self, cx: &mut Context<Self>) {
        self.display_event(Event::LitBySystem, cx);
    }

    pub(crate) fn presence_settings(&self) -> &CameraSleepConfig {
        &self.settings
    }

    /// The active hours in use, or the last ones while they are off.
    pub(crate) fn last_active_hours(&self) -> ActiveHours {
        self.last_active_hours
    }

    /// Connected cameras from the last camera list.
    pub(crate) fn presence_cameras(&self) -> &[PresenceCameraChoice] {
        &self.cameras
    }

    /// The newest camera frame, while the Advanced page is open.
    pub(crate) fn presence_preview_image(&self) -> Option<Arc<RenderImage>> {
        self.preview_image.clone()
    }

    /// Starts the camera preview while the Advanced page is open, and stops it after.
    pub(crate) fn set_presence_preview(&mut self, open: bool, cx: &mut Context<Self>) {
        self.requests.preview.store(open, Ordering::Relaxed);
        if !open {
            self.replace_preview(None, cx);
        }
        self.sync_session(cx);
        cx.notify();
    }

    fn preview_open(&self) -> bool {
        self.requests.preview.load(Ordering::Relaxed)
    }

    /// Starts or stops detection, changes the camera, or changes the timeout.
    pub(crate) fn apply_presence_settings(
        &mut self,
        settings: CameraSleepConfig,
        cx: &mut Context<Self>,
    ) {
        let camera_changed = self.settings.camera != settings.camera;
        self.settings = settings;
        self.display.timeout = self.settings.absence_timeout();
        let hours = self.settings.active_hours.filter(|_| self.settings.enabled);
        self.last_active_hours = self.settings.active_hours.unwrap_or(self.last_active_hours);
        self.active_hours_watch = hours.map(|_| {
            cx.spawn(async move |presence, cx| {
                loop {
                    cx.background_executor().timer(ACTIVE_HOURS_POLL).await;
                    if presence.update(cx, Self::sync_session).is_err() {
                        return;
                    }
                }
            })
        });
        if camera_changed && self.session.is_some() {
            self.stop_camera(CameraState::Off, cx);
        }
        self.sync_session(cx);
        cx.notify();
    }

    /// Problem to show under the Sleep settings, if any.
    pub(crate) fn presence_notice_text(&self) -> Option<String> {
        match &self.camera {
            CameraState::WaitingForPermission => {
                Some("Allow camera access in the system prompt.".into())
            }
            CameraState::Unavailable(text) => Some(text.clone()),
            CameraState::Off | CameraState::Starting | CameraState::Watching(_) => {
                self.display_error.clone()
            }
        }
    }

    /// Camera check line for the Advanced page: what the camera sees now.
    pub(crate) fn presence_status_text(&self) -> Option<String> {
        let check = match &self.camera {
            CameraState::Off | CameraState::WaitingForPermission | CameraState::Unavailable(_) => {
                return None;
            }
            CameraState::Starting => return Some("Starting the camera.".into()),
            CameraState::Watching(None) => {
                return Some("Camera on. Checking the first frame.".into());
            }
            CameraState::Watching(Some(check)) => check,
        };
        let score = check.score_percent;
        if check.person {
            return Some(format!("Person in view ({score}%)."));
        }
        let plan = if self.always_on {
            format!("On until {}.", self.last_active_hours.end)
        } else if self.display.no_one_in_view() {
            "The display sleeps.".into()
        } else {
            let left = self.display.time_until_sleep(self.started.elapsed());
            let seconds = left.unwrap_or_default().as_secs();
            format!("Sleep in {}:{:02}.", seconds / 60, seconds % 60)
        };
        Some(format!("No one in view ({score}%). {plan}"))
    }

    /// Moves the state machine, and then does what its new state asks for.
    fn display_event(&mut self, event: Event, cx: &mut Context<Self>) {
        let now = self.started.elapsed();
        self.display.step(event, now);
        let asleep = self.display.no_one_in_view();
        // The system hold keeps detection running while the display sleeps. A Linux desktop
        // locks when it is idle for some time, so staying signed in needs the full hold.
        let stay_signed_in = cfg!(target_os = "linux") && self.settings.stay_signed_in;
        let hold = self.display.time_until_sleep(now).map(|_| {
            if asleep && !stay_signed_in {
                IdleRequest::SystemOnly
            } else {
                IdleRequest::DisplayAndSystem
            }
        });
        let hold_active = self.power.update(cx, |power, cx| {
            power.set_presence_hold(hold, cx);
            power.hold_active()
        });
        if asleep && hold_active == Some(false) {
            self.display_error = Some(DISPLAY_HOLD_FAILED_TEXT.into());
        }
        if let Some(command) = self.display.next_command(hold_active, now) {
            self.run_display_command(command, cx);
        }
        let display_off = self.display.no_one_in_view();
        (self.requests.display_off).store(display_off, Ordering::Relaxed);
        cx.notify();
    }

    /// Why the display must stay on now, although no person is in view.
    fn display_sleep_limit(&self, cx: &Context<Self>) -> Option<String> {
        let left = self.display.time_until_sleep(self.started.elapsed());
        // Every power command turns off all displays, so no other display may go dark.
        let displays = if left == Some(Duration::ZERO) {
            connected_display_count(cx)
        } else if self.display.no_one_in_view() {
            1
        } else {
            return None;
        };
        match displays {
            1 => display_sleep_power_limit(),
            0 => Some("No display is connected.".into()),
            count => Some(format!("Sleep needs one display. {count} are connected.")),
        }
    }

    fn run_display_command(&mut self, command: DisplayCommand, cx: &mut Context<Self>) {
        let on = command == DisplayCommand::Wake;
        if !on {
            self.display_error = None;
        }
        let change = set_display_power(on, self.settings.stay_signed_in, cx);
        cx.spawn(async move |presence, cx| {
            let result = change.await;
            let finish = |presence: &mut Self, cx: &mut Context<Self>| {
                presence.finish_display_command(command, result, cx);
            };
            if presence.update(cx, finish).is_err() {
                log::debug!("camera sleep closed during a display command");
            }
        })
        .detach();
    }

    fn finish_display_command(
        &mut self,
        command: DisplayCommand,
        result: Result<(), DisplayPowerError>,
        cx: &mut Context<Self>,
    ) {
        let prefix = match command {
            DisplayCommand::Sleep => SLEEP_ERROR_PREFIX,
            DisplayCommand::Wake => WAKE_ERROR_PREFIX,
        };
        let (result, error) = match result {
            Ok(()) => (CommandResult::Done, None),
            Err(DisplayPowerError::Refused(error)) => (CommandResult::Refused, Some(error)),
            Err(DisplayPowerError::Failed(error)) => (CommandResult::Failed, Some(error)),
        };
        if let Some(error) = error {
            let text = format!("{prefix}{error:#}.");
            // A failed wake repeats. Log each new error once.
            if self.display_error.as_ref() != Some(&text) {
                log::warn!("{text}");
            }
            self.display_error = Some(text);
            if command == DisplayCommand::Wake {
                Self::retry_wake_later(cx);
            }
        } else if command == DisplayCommand::Wake {
            self.display_error
                .take_if(|error| error.starts_with(WAKE_ERROR_PREFIX));
        }
        self.display_event(Event::CommandFinished(result), cx);
    }

    /// The display can still be dark. Try again until a wake succeeds.
    fn retry_wake_later(cx: &mut Context<Self>) {
        cx.spawn(async move |presence, cx| {
            cx.background_executor().timer(WAKE_RETRY_DELAY).await;
            let retry = |presence: &mut Self, cx: &mut Context<Self>| {
                presence.display_event(Event::WakeRetryDue, cx);
            };
            presence.update(cx, retry).ok();
        })
        .detach();
    }

    /// Stops camera sleep before the app quits, and wakes the display if a sleep reached it
    /// or still runs. The task ends once no display command runs, or after
    /// [`EXIT_DISPLAY_SETTLE`].
    ///
    /// A replacement process, such as an installed update, has no record of the sleep, so it
    /// would not wake the display. The UI must keep running, because a Windows sleep needs it.
    pub(crate) fn settle_display_for_exit(&mut self, cx: &mut Context<Self>) -> Task<()> {
        self.stop_camera(CameraState::Off, cx);
        self.display_event(Event::Quit, cx);
        cx.spawn(async move |presence, cx| {
            let started = Instant::now();
            while presence
                .read_with(cx, |presence, _| presence.display.command_running())
                .unwrap_or(false)
            {
                if started.elapsed() >= EXIT_DISPLAY_SETTLE {
                    log::warn!("quitting before the display command finished");
                    return;
                }
                cx.background_executor().timer(EXIT_DISPLAY_POLL).await;
            }
        })
    }

    /// Best-effort wake for a quit that skips [`Self::settle_display_for_exit`], such as Quit
    /// from the macOS Dock. GPUI waits only briefly for it.
    fn wake_on_native_quit(&mut self, cx: &mut Context<Self>) -> impl Future<Output = ()> + use<> {
        let display = &self.display;
        let needed = !display.quitting() && display.wake_owed() && !display.command_running();
        let wake = needed.then(|| set_display_power(true, false, cx));
        async move {
            if let Some(wake) = wake
                && let Err(error) = wake.await
            {
                log::warn!("could not wake the display before quitting: {error:?}");
            }
        }
    }
}
