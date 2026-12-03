//! Read local battery status, inhibit idle sleep while requested, and turn
//! the display off or on for camera presence detection.

use std::time::Duration;

use gpui::{Context, EventEmitter, Task};

#[cfg(target_os = "linux")]
#[path = "status_power/linux.rs"]
mod platform;
#[cfg(target_os = "macos")]
#[path = "status_power/macos.rs"]
mod platform;
#[cfg(target_os = "windows")]
#[path = "status_power/windows.rs"]
mod platform;

const IDLE_INHIBITION_REASON: &str = "Stay awake is enabled in Server Status Display";
const PRESENCE_INHIBITION_REASON: &str = "Camera sleep is enabled in Server Status Display";
const BATTERY_POLL_INTERVAL: Duration = Duration::from_secs(5);
const AC_ONLY_BATTERY_LABEL: &str = "100% plugged in";

/// Maintains the battery label for the computer running the dashboard.
pub(crate) struct LocalBatteryStatus {
    reading: Option<BatteryReading>,
    _poll: Task<()>,
}

/// The compact battery label changed.
pub(crate) struct BatteryLabelChanged;

impl EventEmitter<BatteryLabelChanged> for LocalBatteryStatus {}

/// Local battery status and optional estimates from the operating system.
#[derive(PartialEq)]
pub(crate) struct BatteryReading {
    pub label: String,
    pub net_watts: Option<f64>,
    pub remaining_seconds: Option<u64>,
    pub on_battery: bool,
}

impl BatteryReading {
    fn new(label: String) -> Self {
        Self {
            label,
            net_watts: None,
            remaining_seconds: None,
            on_battery: false,
        }
    }
}

impl LocalBatteryStatus {
    /// Reads local battery status on the background executor.
    pub(crate) fn new_local_battery_status(cx: &mut Context<Self>) -> Self {
        let poll = cx.spawn(async |status, cx| {
            let executor = cx.background_executor().clone();
            let mut reader = BatteryReader::default();
            loop {
                let (next_reader, reading) = executor
                    .spawn(async move {
                        let text = reader.read_battery_status().await;
                        (reader, text)
                    })
                    .await;
                reader = next_reader;
                if status
                    .update(cx, |status, cx| {
                        if status.reading != reading {
                            let old_label = status.battery_label();
                            let new_label = reading.as_ref().map(|reading| reading.label.as_str());
                            if old_label != new_label {
                                cx.emit(BatteryLabelChanged);
                            }
                            status.reading = reading;
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
                executor.timer(BATTERY_POLL_INTERVAL).await;
            }
        });
        Self {
            reading: None,
            _poll: poll,
        }
    }

    /// Returns the most recent local battery label.
    pub(crate) fn battery_label(&self) -> Option<&str> {
        self.battery_reading().map(|reading| reading.label.as_str())
    }

    /// Returns the operating system's latest battery telemetry.
    pub(crate) fn battery_reading(&self) -> Option<&BatteryReading> {
        self.reading.as_ref()
    }
}

#[derive(Default)]
struct BatteryReader {
    #[cfg(target_os = "linux")]
    system_bus: Option<ashpd::zbus::Connection>,
}

impl BatteryReader {
    async fn read_battery_status(&mut self) -> Option<BatteryReading> {
        #[cfg(target_os = "linux")]
        {
            platform::read_battery_status(&mut self.system_bus).await
        }
        #[cfg(not(target_os = "linux"))]
        {
            platform::read_battery_status()
        }
    }
}

#[derive(Clone, Copy)]
enum BatteryPowerState {
    Charging,
    PluggedIn,
    OnBattery,
}

fn format_battery_status(percent: Option<f64>, state: Option<BatteryPowerState>) -> Option<String> {
    let percent = percent.filter(|value| (0.0..=100.0).contains(value));
    let state = state.map(|state| match state {
        BatteryPowerState::Charging => "charging",
        BatteryPowerState::PluggedIn => "plugged in",
        BatteryPowerState::OnBattery => "on battery",
    });
    match (percent, state) {
        (Some(percent), Some(state)) => Some(format!("{percent:.0}% {state}")),
        (Some(percent), None) => Some(format!("{percent:.0}%")),
        (None, Some(state)) => Some(state.into()),
        (None, None) => None,
    }
}

#[cfg(any(target_os = "windows", test))]
fn format_windows_battery(ac_line: u8, flags: u8, percent: u8) -> Option<String> {
    const CHARGING: u8 = 8;
    const NO_BATTERY: u8 = 128;
    const UNKNOWN_FLAGS: u8 = 255;
    let battery_known = flags != UNKNOWN_FLAGS;
    if battery_known && flags & NO_BATTERY != 0 {
        return (ac_line == 1).then(|| AC_ONLY_BATTERY_LABEL.into());
    }
    let state = match ac_line {
        _ if battery_known && flags & CHARGING != 0 => Some(BatteryPowerState::Charging),
        1 => Some(BatteryPowerState::PluggedIn),
        0 => Some(BatteryPowerState::OnBattery),
        _ => None,
    };
    format_battery_status(Some(f64::from(percent)), state)
}

/// State of the operating system's idle inhibition request.
#[derive(Clone, Copy, Default)]
pub(crate) enum IdlePowerState {
    #[default]
    Off,
    #[cfg(target_os = "linux")]
    Pending,
    Active,
    Failed,
}

/// Display hold that camera presence detection asks for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum PresenceHold {
    /// Presence detection is off or not watching. Normal idle rules apply.
    #[default]
    Off,
    /// A person was seen recently. The computer stays awake. The display
    /// follows normal idle rules, so the operating system can still lock.
    Awake,
    /// No person was seen. The display sleeps, and the computer stays awake.
    Asleep,
}

/// Idle sleep that the app asks the operating system to block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum IdleRequest {
    /// Block idle display sleep and idle system sleep.
    DisplayAndSystem,
    /// Block idle system sleep only, so the display can sleep.
    SystemOnly,
}

/// Selects the idle request for the stay awake choice and the presence hold.
///
/// Camera detection blocks only idle system sleep, so detection continues.
/// A display idle request also stops the automatic screen lock on KDE
/// Plasma, GNOME, and macOS, so only stay awake asks for it.
fn idle_request(keep_awake: bool, presence: PresenceHold) -> Option<IdleRequest> {
    match presence {
        PresenceHold::Asleep => Some(IdleRequest::SystemOnly),
        PresenceHold::Awake if keep_awake => Some(IdleRequest::DisplayAndSystem),
        PresenceHold::Awake => Some(IdleRequest::SystemOnly),
        PresenceHold::Off => keep_awake.then_some(IdleRequest::DisplayAndSystem),
    }
}

struct IdleMonitor {
    request: IdleRequest,
    _monitor: platform::DisplayPowerMonitor,
}

/// Owns the app's idle inhibition request and exposes its status.
#[derive(Default)]
pub(crate) struct StatusPower {
    keep_awake: bool,
    presence: PresenceHold,
    monitor: Option<IdleMonitor>,
    state: IdlePowerState,
}

impl StatusPower {
    /// Starts or releases the stay awake idle inhibition request.
    pub(crate) fn set_keep_awake(&mut self, keep_awake: bool, cx: &mut Context<Self>) {
        self.keep_awake = keep_awake;
        self.apply_idle_request(cx);
    }

    /// Changes the idle inhibition that camera presence detection needs.
    pub(crate) fn set_presence_hold(&mut self, hold: PresenceHold, cx: &mut Context<Self>) {
        if self.presence != hold {
            self.presence = hold;
            self.apply_idle_request(cx);
        }
    }

    /// Whether the idle hold keeps the computer awake: `Some(true)` when
    /// active, `Some(false)` when it failed, `None` while it starts or is off.
    pub(crate) fn system_hold_ready(&self) -> Option<bool> {
        match self.state {
            IdlePowerState::Active => Some(true),
            IdlePowerState::Failed => Some(false),
            _ => None,
        }
    }

    /// Returns the stay awake status for the toolbar.
    pub(crate) fn idle_power_state(&self) -> IdlePowerState {
        if self.keep_awake {
            self.state
        } else {
            IdlePowerState::Off
        }
    }

    fn apply_idle_request(&mut self, cx: &mut Context<Self>) {
        match idle_request(self.keep_awake, self.presence) {
            None => {
                self.monitor = None;
                self.state = IdlePowerState::Off;
            }
            Some(request)
                if self
                    .monitor
                    .as_ref()
                    .is_none_or(|monitor| monitor.request != request) =>
            {
                self.monitor = None;
                self.start_idle_inhibition(request, cx);
            }
            Some(_) => {}
        }
        cx.notify();
    }

    fn inhibition_reason(&self) -> &'static str {
        if self.keep_awake {
            IDLE_INHIBITION_REASON
        } else {
            PRESENCE_INHIBITION_REASON
        }
    }

    #[cfg(target_os = "linux")]
    fn start_idle_inhibition(&mut self, request: IdleRequest, cx: &mut Context<Self>) {
        self.state = IdlePowerState::Pending;
        let monitor = platform::DisplayPowerMonitor::start(request, self.inhibition_reason(), cx);
        self.monitor = Some(IdleMonitor {
            request,
            _monitor: monitor,
        });
    }

    #[cfg(not(target_os = "linux"))]
    fn start_idle_inhibition(&mut self, request: IdleRequest, cx: &mut Context<Self>) {
        self.state =
            match platform::DisplayPowerMonitor::start(request, self.inhibition_reason(), cx) {
                Ok(monitor) => {
                    self.monitor = Some(IdleMonitor {
                        request,
                        _monitor: monitor,
                    });
                    IdlePowerState::Active
                }
                Err(error) => {
                    log::warn!("idle inhibition unavailable: {error:#}");
                    IdlePowerState::Failed
                }
            };
    }
}

/// Window that sends the display power command. Only Windows uses it: the
/// monitor command goes to the app's own status window.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct DisplayPowerWindow {
    #[cfg(target_os = "windows")]
    hwnd: Option<isize>,
}

/// Finds the window for the display power command.
pub(crate) fn display_power_window(cx: &mut gpui::App) -> DisplayPowerWindow {
    #[cfg(target_os = "windows")]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        let hwnd = cx.windows().into_iter().find_map(|handle| {
            handle
                .update(cx, |_, window, _| {
                    // GPUI's own `Window::window_handle` returns its window ID.
                    match HasWindowHandle::window_handle(window).map(|handle| handle.as_raw()) {
                        Ok(RawWindowHandle::Win32(handle)) => Some(handle.hwnd.get()),
                        _ => None,
                    }
                })
                .ok()
                .flatten()
        });
        DisplayPowerWindow { hwnd }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = cx;
        DisplayPowerWindow::default()
    }
}

/// Why the display must stay on now, if the power state does not allow
/// display sleep. Only Windows limits it, on battery with Modern Standby.
pub(crate) fn display_sleep_power_limit() -> Option<String> {
    #[cfg(target_os = "windows")]
    {
        platform::display_sleep_power_limit()
    }
    #[cfg(not(target_os = "windows"))]
    {
        None
    }
}

/// Display sleep refused before the power command ran, such as when more
/// than one display is active. The display is still on, so no wake is needed.
#[derive(Debug)]
pub(crate) struct DisplaySleepRefused(pub(crate) anyhow::Error);

impl std::fmt::Display for DisplaySleepRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:#}", self.0)
    }
}

impl std::error::Error for DisplaySleepRefused {}

/// Turns the physical display off or on for camera presence detection.
///
/// The computer stays awake. Run it on the background executor: it can wait
/// for a desktop service, a helper program, or the status window.
pub(crate) async fn set_status_display_power(
    on: bool,
    window: DisplayPowerWindow,
) -> anyhow::Result<()> {
    #[cfg(target_os = "linux")]
    {
        let _ = window;
        platform::set_display_power(on).await
    }
    #[cfg(target_os = "windows")]
    {
        platform::set_display_power(on, window)
    }
    #[cfg(target_os = "macos")]
    {
        let _ = window;
        platform::set_display_power(on)
    }
}

/// Runs a display power helper program and waits up to ten seconds for it.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn run_display_power_command(program: &str, args: &[&str]) -> anyhow::Result<()> {
    use anyhow::{Context as _, bail};
    use std::process::{Command, Stdio};

    const COMMAND_TIMEOUT: Duration = Duration::from_secs(10);
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("could not start {program}"))?;
    let deadline = std::time::Instant::now() + COMMAND_TIMEOUT;
    loop {
        if let Some(status) = child
            .try_wait()
            .with_context(|| format!("could not wait for {program}"))?
        {
            if !status.success() {
                bail!("{program} failed with {status}");
            }
            return Ok(());
        }
        if std::time::Instant::now() >= deadline {
            if let Err(error) = child.kill() {
                log::debug!("could not stop {program}: {error}");
            }
            if let Err(error) = child.wait() {
                log::debug!("could not reap {program}: {error}");
            }
            bail!("{program} did not finish");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(test)]
mod tests {
    use super::{
        DisplaySleepRefused, IdleRequest, PresenceHold, format_windows_battery, idle_request,
    };

    #[test]
    fn refused_display_sleep_stays_recognizable() {
        fn refuse() -> anyhow::Result<()> {
            Err(anyhow::anyhow!("sleep needs one display, and 2 are active"))
                .map_err(DisplaySleepRefused)?;
            Ok(())
        }
        let error = refuse().unwrap_err();
        assert!(error.is::<DisplaySleepRefused>());
        assert_eq!(
            format!("{error:#}"),
            "sleep needs one display, and 2 are active"
        );
        assert!(!anyhow::anyhow!("pmset failed").is::<DisplaySleepRefused>());
    }

    #[test]
    fn presence_hold_selects_the_idle_request() {
        let examples = [
            (false, PresenceHold::Off, None),
            (true, PresenceHold::Off, Some(IdleRequest::DisplayAndSystem)),
            // Without stay awake, the screen lock timeout stays active.
            (false, PresenceHold::Awake, Some(IdleRequest::SystemOnly)),
            (
                true,
                PresenceHold::Awake,
                Some(IdleRequest::DisplayAndSystem),
            ),
            (false, PresenceHold::Asleep, Some(IdleRequest::SystemOnly)),
            (true, PresenceHold::Asleep, Some(IdleRequest::SystemOnly)),
        ];
        for (keep_awake, hold, expected) in examples {
            assert_eq!(idle_request(keep_awake, hold), expected);
        }
    }

    #[test]
    fn windows_battery_distinguishes_power_states() {
        let examples = [
            ((0, 4, 12), Some("12% on battery")),
            ((1, 8 | 2, 65), Some("65% charging")),
            ((1, 0, 80), Some("80% plugged in")),
            ((1, 128, 255), Some("100% plugged in")),
            ((0, 128, 255), None),
            ((1, 255, 255), Some("plugged in")),
            ((255, 255, 65), Some("65%")),
            ((255, 255, 255), None),
        ];
        for ((ac_line, flags, percent), expected) in examples {
            assert_eq!(
                format_windows_battery(ac_line, flags, percent).as_deref(),
                expected
            );
        }
    }
}
