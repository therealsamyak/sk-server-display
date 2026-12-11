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
                        let reading = platform::read_battery_status(&mut reader).await;
                        (reader, reading)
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

#[cfg(target_os = "linux")]
type BatteryReader = Option<ashpd::zbus::Connection>;
#[cfg(not(target_os = "linux"))]
#[derive(Default)]
struct BatteryReader {}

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
        let current_request = self.monitor.as_ref().map(|monitor| monitor.request);
        match idle_request(self.keep_awake, self.presence) {
            None => {
                self.monitor = None;
                self.state = IdlePowerState::Off;
            }
            Some(request) if current_request != Some(request) => {
                self.monitor = None;
                self.start_idle_inhibition(request, cx);
            }
            Some(_) => {}
        }
        cx.notify();
    }

    fn start_idle_inhibition(&mut self, request: IdleRequest, cx: &mut Context<Self>) {
        let reason = if self.keep_awake {
            IDLE_INHIBITION_REASON
        } else {
            PRESENCE_INHIBITION_REASON
        };
        #[cfg(target_os = "linux")]
        {
            self.state = IdlePowerState::Pending;
        }
        let monitor = platform::DisplayPowerMonitor::start(request, reason, cx);
        #[cfg(not(target_os = "linux"))]
        let monitor = match monitor {
            Ok(monitor) => monitor,
            Err(error) => {
                log::warn!("idle inhibition unavailable: {error:#}");
                self.state = IdlePowerState::Failed;
                return;
            }
        };
        self.monitor = Some(IdleMonitor {
            request,
            _monitor: monitor,
        });
        #[cfg(not(target_os = "linux"))]
        {
            self.state = IdlePowerState::Active;
        }
    }
}

/// Window that sends the Windows monitor command.
#[cfg(target_os = "windows")]
pub(crate) struct DisplayPowerWindow(Option<isize>);

/// Empty command argument on platforms that control power outside the window.
#[cfg(not(target_os = "windows"))]
pub(crate) struct DisplayPowerWindow;

/// Finds the window for the display power command.
#[cfg(target_os = "windows")]
pub(crate) fn display_power_window(cx: &mut gpui::App) -> DisplayPowerWindow {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    DisplayPowerWindow(cx.windows().into_iter().find_map(|handle| {
        handle
            .update(cx, |_, window, _| {
                // GPUI's own `Window::window_handle` returns its window ID.
                match HasWindowHandle::window_handle(window).ok()?.as_raw() {
                    RawWindowHandle::Win32(handle) => Some(handle.hwnd.get()),
                    _ => None,
                }
            })
            .ok()
            .flatten()
    }))
}

/// Returns the unused window argument for the display power command.
#[cfg(not(target_os = "windows"))]
pub(crate) fn display_power_window(_: &mut gpui::App) -> DisplayPowerWindow {
    DisplayPowerWindow
}

/// Why the display must stay on now, if the power state does not allow
/// display sleep. Only Windows limits it, on battery with Modern Standby.
#[cfg(target_os = "windows")]
pub(crate) use platform::display_sleep_power_limit;
#[cfg(not(target_os = "windows"))]
pub(crate) fn display_sleep_power_limit() -> Option<String> {
    None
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
pub(crate) use platform::set_display_power as set_status_display_power;
#[cfg(target_os = "macos")]
pub(crate) use platform::start_display_wake as start_status_display_wake;

#[cfg(any(target_os = "linux", target_os = "windows"))]
fn ensure_one_active_display(count: usize) -> anyhow::Result<()> {
    anyhow::ensure!(
        count == 1,
        "sleep needs one display, and {count} are active"
    );
    Ok(())
}

/// Runs a display power helper program and waits up to ten seconds for it.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn run_display_power_command(program: &str, args: &[&str]) -> anyhow::Result<()> {
    run_display_helper(program, args, false, DISPLAY_HELPER_TIMEOUT).map(drop)
}

/// Runs a display query helper program, waits up to ten seconds for it, and
/// returns its standard output.
#[cfg(target_os = "linux")]
fn run_display_query_command(program: &str, args: &[&str]) -> anyhow::Result<Vec<u8>> {
    run_display_helper(program, args, true, DISPLAY_HELPER_TIMEOUT)
}

/// Longest wait for a display helper program.
#[cfg(any(target_os = "linux", target_os = "macos"))]
const DISPLAY_HELPER_TIMEOUT: Duration = Duration::from_secs(10);

/// Runs a helper program with a deadline.
///
/// The helper runs in its own process group. When it does not finish in time,
/// or a process that it started keeps its output open, the whole group is
/// killed and the helper is reaped. One hung helper then never stalls later
/// display commands, and no reader thread or pipe stays behind.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn run_display_helper(
    program: &str,
    args: &[&str],
    capture: bool,
    timeout: Duration,
) -> anyhow::Result<Vec<u8>> {
    use anyhow::{Context as _, bail, ensure};
    use rustix::process::{Pid, Signal, kill_process_group};
    use std::{
        io::Read as _,
        os::unix::process::CommandExt as _,
        process::{Command, Stdio},
        time::Instant,
    };

    /// Wait for the output reader after the group is killed.
    const READER_CLEANUP: Duration = Duration::from_millis(500);
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(if capture {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .with_context(|| format!("could not start {program}"))?;
    let group = Pid::from_child(&child);
    let stop_group = || {
        // The group is gone once every process in it has exited.
        if let Err(error) = kill_process_group(group, Signal::KILL)
            && error != rustix::io::Errno::SRCH
        {
            log::debug!("could not stop {program}: {error}");
        }
    };
    // Read the output on another thread, so a full pipe never blocks the helper.
    let (output_sender, output) = std::sync::mpsc::channel();
    if let Some(mut stdout) = child.stdout.take() {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let read = stdout.read_to_end(&mut bytes).map(|_| bytes);
            // The caller stops listening after the deadline.
            output_sender.send(read).ok();
        });
    }
    let deadline = Instant::now() + timeout;
    let status = loop {
        if let Some(status) = child
            .try_wait()
            .with_context(|| format!("could not wait for {program}"))?
        {
            break status;
        }
        if Instant::now() >= deadline {
            stop_group();
            if let Err(error) = child.wait() {
                log::debug!("could not reap {program}: {error}");
            }
            // The pipe closes with the group, so the reader ends.
            output.recv_timeout(READER_CLEANUP).ok();
            bail!("{program} did not finish");
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    if !capture {
        ensure!(status.success(), "{program} failed with {status}");
        return Ok(Vec::new());
    }
    // A process that the helper started can keep the pipe open after the
    // helper exits. Wait for the output only until the deadline.
    let read = match output.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        Ok(read) => read,
        Err(_) => {
            stop_group();
            output.recv_timeout(READER_CLEANUP).ok();
            bail!("{program} did not finish");
        }
    };
    ensure!(status.success(), "{program} failed with {status}");
    read.with_context(|| format!("could not read the output of {program}"))
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod helper_tests {
    use std::time::{Duration, Instant};

    use super::run_display_helper;

    #[test]
    fn display_helper_returns_its_output() {
        let output = run_display_helper(
            "sh",
            &["-c", "echo one display"],
            true,
            Duration::from_secs(5),
        )
        .unwrap();
        assert_eq!(output, b"one display\n");
    }

    #[test]
    fn display_helper_reports_a_failed_status() {
        let error =
            run_display_helper("sh", &["-c", "exit 3"], true, Duration::from_secs(5)).unwrap_err();
        assert!(error.to_string().contains("failed"), "{error:#}");
    }

    #[test]
    fn hung_display_helper_is_stopped_at_the_deadline() {
        let started = Instant::now();
        let error =
            run_display_helper("sleep", &["30"], true, Duration::from_millis(200)).unwrap_err();
        assert!(error.to_string().contains("did not finish"), "{error:#}");
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn helper_children_that_keep_the_pipe_open_are_stopped() {
        // The shell exits at once, but its background `sleep` keeps stdout open.
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("pid");
        let script = format!("sleep 30 & echo $! > '{}'", pid_file.display());
        let started = Instant::now();
        let error = run_display_helper("sh", &["-c", &script], true, Duration::from_millis(300))
            .unwrap_err();
        assert!(error.to_string().contains("did not finish"), "{error:#}");
        assert!(started.elapsed() < Duration::from_secs(5));
        let pid: i32 = std::fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let pid = rustix::process::Pid::from_raw(pid).unwrap();
        // The killed `sleep` is reparented and reaped soon after.
        let gone = (0..100).any(|_| {
            if rustix::process::test_kill_process(pid).is_err() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
            false
        });
        assert!(gone, "the helper's child is still running");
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
