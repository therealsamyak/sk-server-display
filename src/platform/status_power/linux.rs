use std::{
    process::{Command, Stdio},
    time::Duration,
};

use anyhow::{Context as _, Result, bail};
use ashpd::{
    desktop::inhibit::{InhibitFlags, InhibitOptions, InhibitProxy},
    zbus::{
        self, Connection, Proxy,
        proxy::{Builder, CacheProperties},
    },
};
use futures_lite::{StreamExt as _, future::race};
use gpui::{BackgroundExecutor, Context, Task};

use super::{
    AC_ONLY_BATTERY_LABEL, BatteryPowerState, BatteryReading, DisplayPowerWindow,
    DisplaySleepRefused, IdlePowerState, IdleRequest, StatusPower, ensure_one_active_display,
    format_battery_status, run_display_power_command,
};

const UPOWER: &str = "org.freedesktop.UPower";
const UPOWER_PATH: &str = "/org/freedesktop/UPower";
const ON_BATTERY: &str = "OnBattery";

/// Reads the system battery from UPower's combined display device.
pub(super) async fn read_battery_status(
    system_bus: &mut Option<Connection>,
) -> Option<BatteryReading> {
    match read_upower_battery(system_bus).await {
        Ok(status) => status,
        Err(error) => {
            log::debug!("could not read local battery status: {error}");
            None
        }
    }
}

async fn read_upower_battery(
    system_bus: &mut Option<Connection>,
) -> zbus::Result<Option<BatteryReading>> {
    const UPOWER_CHARGING: u32 = 1;
    let connection = match system_bus {
        Some(connection) if !connection.is_closed() => connection,
        _ => system_bus.insert(
            zbus::connection::Builder::system()?
                .method_timeout(Duration::from_secs(2))
                .build()
                .await?,
        ),
    };
    let power = uncached_proxy(connection, UPOWER, UPOWER_PATH, UPOWER).await?;
    let display = uncached_proxy(
        connection,
        UPOWER,
        "/org/freedesktop/UPower/devices/DisplayDevice",
        "org.freedesktop.UPower.Device",
    )
    .await?;
    let on_battery = power.get_property::<bool>(ON_BATTERY).await?;
    if !display.get_property::<bool>("IsPresent").await? {
        return Ok((!on_battery).then(|| BatteryReading::new(AC_ONLY_BATTERY_LABEL.into())));
    }
    let percent = display.get_property::<f64>("Percentage").await?;
    let charging = display.get_property::<u32>("State").await? == UPOWER_CHARGING;
    let state = match (charging, on_battery) {
        (true, _) => BatteryPowerState::Charging,
        (false, true) => BatteryPowerState::OnBattery,
        (false, false) => BatteryPowerState::PluggedIn,
    };
    let Some(label) = format_battery_status(Some(percent), Some(state)) else {
        return Ok(None);
    };
    let mut reading = BatteryReading::new(label);
    reading.on_battery = on_battery;
    reading.net_watts = display
        .get_property::<f64>("EnergyRate")
        .await
        .ok()
        .filter(|rate| rate.is_finite() && *rate >= 0.0)
        .and_then(|rate| match state {
            BatteryPowerState::Charging => Some(rate),
            BatteryPowerState::OnBattery => Some(-rate),
            BatteryPowerState::PluggedIn => (rate == 0.0).then_some(0.0),
        });
    if on_battery {
        reading.remaining_seconds = display
            .get_property::<i64>("TimeToEmpty")
            .await
            .ok()
            .and_then(|seconds| u64::try_from(seconds).ok())
            .filter(|seconds| *seconds > 0);
    }
    Ok(Some(reading))
}

/// Owns the desktop idle inhibition request.
pub(super) struct DisplayPowerMonitor {
    _monitor: Task<()>,
}

impl DisplayPowerMonitor {
    /// Requests idle inhibition and reports its state to the toolbar.
    pub(super) fn start(
        request: IdleRequest,
        reason: &'static str,
        cx: &Context<StatusPower>,
    ) -> Self {
        let executor = cx.background_executor().clone();
        let monitor = cx.spawn(async move |power, cx| {
            let error = match request_idle_inhibition(&executor, request, reason).await {
                Ok((session, mut owner_changes)) => {
                    if power
                        .update(cx, |power, cx| {
                            power.state = IdlePowerState::Active;
                            cx.notify();
                        })
                        .is_err()
                    {
                        return;
                    }
                    race(session.closed(), async {
                        owner_changes.next().await;
                    })
                    .await;
                    anyhow::anyhow!("desktop idle inhibition connection closed")
                }
                Err(error) => error,
            };
            log::warn!("idle inhibition unavailable: {error:#}");
            if let Err(error) = power.update(cx, |power, cx| {
                power.monitor = None;
                power.state = IdlePowerState::Failed;
                cx.notify();
            }) {
                log::debug!("idle inhibition view closed: {error}");
            }
        });
        Self { _monitor: monitor }
    }
}

async fn request_idle_inhibition(
    executor: &BackgroundExecutor,
    request: IdleRequest,
    reason: &'static str,
) -> Result<(Connection, zbus::proxy::OwnerChangedStream<'static>)> {
    let flags = match request {
        IdleRequest::DisplayAndSystem => InhibitFlags::Idle | InhibitFlags::Suspend,
        IdleRequest::SystemOnly => InhibitFlags::Suspend.into(),
    };
    // The dedicated connection releases the request when the task is cancelled.
    let acquire = async {
        let session = Connection::session()
            .await
            .context("could not open the desktop session bus")?;
        let portal = InhibitProxy::with_connection(session.clone()).await?;
        let owner_changes = portal.receive_owner_changed().await?;
        portal
            .inhibit(None, flags, InhibitOptions::default().set_reason(reason))
            .await?
            .response()
            .context("desktop portal rejected idle inhibition")?;
        Ok((session, owner_changes))
    };
    race(acquire, async {
        executor.timer(Duration::from_secs(5)).await;
        bail!("desktop portal did not confirm idle inhibition")
    })
    .await
}

/// Desktop service that can turn the display off and on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LinuxDisplayPower {
    /// KDE Plasma on Wayland, through `kscreen-doctor --dpms`.
    KdeWayland,
    /// GNOME, through the Mutter `PowerSaveMode` D-Bus property.
    Gnome,
    /// Any X11 desktop, through `xset dpms force`.
    X11,
}

/// Selects the display power service for the current desktop session.
fn linux_display_power(desktop: &str, wayland: bool, x11: bool) -> Option<LinuxDisplayPower> {
    let has_desktop = |name: &str| {
        desktop
            .split(':')
            .any(|entry| entry.eq_ignore_ascii_case(name))
    };
    if has_desktop("GNOME") {
        Some(LinuxDisplayPower::Gnome)
    } else if wayland && has_desktop("KDE") {
        Some(LinuxDisplayPower::KdeWayland)
    } else if !wayland && x11 {
        Some(LinuxDisplayPower::X11)
    } else {
        None
    }
}

/// Turns the display off or on with the desktop's display power service.
pub(crate) async fn set_display_power(on: bool, _: DisplayPowerWindow) -> Result<()> {
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
    let x11 = std::env::var_os("DISPLAY").is_some();
    let backend = linux_display_power(&desktop, wayland, x11).ok_or_else(|| {
        DisplaySleepRefused(anyhow::anyhow!(
            "display sleep is not supported on this desktop"
        ))
    })?;
    // KWin and X11 can show several physical monitors as one output.
    // KDE DPMS, X11 DPMS, and Mutter on X11 turn them all off.
    if !on {
        check_display_sleep_scope(backend, wayland).map_err(DisplaySleepRefused)?;
    }
    let mode = if on { "on" } else { "off" };
    match backend {
        LinuxDisplayPower::KdeWayland => {
            run_display_power_command("kscreen-doctor", &["--dpms", mode])
        }
        LinuxDisplayPower::Gnome => set_mutter_power_save(on).await,
        LinuxDisplayPower::X11 => run_display_power_command("xset", &["dpms", "force", mode]),
    }
}

/// Counts connected, enabled outputs in `kscreen-doctor --json`.
///
/// KScreen omits `enabled` for outputs that cannot be disabled, and treats
/// them as enabled, so a missing field counts as enabled.
fn kde_enabled_output_count(json: &[u8]) -> Option<usize> {
    let config: serde_json::Value = serde_json::from_slice(json).ok()?;
    let outputs = config.get("outputs")?.as_array()?;
    let flag = |output: &serde_json::Value, name: &str| {
        output.get(name).and_then(serde_json::Value::as_bool)
    };
    Some(
        outputs
            .iter()
            .filter(|output| {
                flag(output, "connected") == Some(true) && flag(output, "enabled") != Some(false)
            })
            .count(),
    )
}

/// Checks the output count for display power commands that affect the whole session.
fn check_display_sleep_scope(backend: LinuxDisplayPower, wayland: bool) -> Result<()> {
    let (program, arg, start_error) = match backend {
        LinuxDisplayPower::KdeWayland => (
            "kscreen-doctor",
            "--json",
            "could not count displays with kscreen-doctor",
        ),
        LinuxDisplayPower::Gnome if wayland => return Ok(()),
        LinuxDisplayPower::Gnome | LinuxDisplayPower::X11 => {
            ("xrandr", "--query", "could not count monitors with xrandr")
        }
    };
    let output = Command::new(program)
        .arg(arg)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .context(start_error)?;
    anyhow::ensure!(
        output.status.success(),
        "{program} failed with {}",
        output.status
    );
    let count = match backend {
        LinuxDisplayPower::KdeWayland => kde_enabled_output_count(&output.stdout)
            .context("kscreen-doctor did not report the displays")?,
        LinuxDisplayPower::Gnome | LinuxDisplayPower::X11 => {
            let count = x11_active_output_count(&String::from_utf8_lossy(&output.stdout));
            anyhow::ensure!(count != 0, "xrandr reported no active display");
            count
        }
    };
    ensure_one_active_display(count)
}

/// Counts outputs that show an image in `xrandr --query`: outputs with a
/// position, such as `HDMI-1 connected 1920x1080+0+0`. The connection state
/// can be `connected`, `unknown connection`, or `disconnected` while the
/// output still shows an image, so only the position counts.
fn x11_active_output_count(listing: &str) -> usize {
    let geometry = |word: &str| {
        word.starts_with(|first: char| first.is_ascii_digit())
            && word.contains('x')
            && word.contains('+')
    };
    listing
        .lines()
        .filter(|line| !line.starts_with(char::is_whitespace) && !line.starts_with("Screen "))
        .filter(|line| line.split_whitespace().skip(1).take(4).any(geometry))
        .count()
}

async fn set_mutter_power_save(on: bool) -> Result<()> {
    const POWER_SAVE_ON: i32 = 0;
    const POWER_SAVE_OFF: i32 = 3;
    // A timeout keeps a stuck Mutter from blocking later wake commands.
    let session = zbus::connection::Builder::session()?
        .method_timeout(Duration::from_secs(5))
        .build()
        .await
        .context("could not open the desktop session bus")?;
    const MUTTER: &str = "org.gnome.Mutter.DisplayConfig";
    uncached_proxy(&session, MUTTER, "/org/gnome/Mutter/DisplayConfig", MUTTER)
        .await?
        .set_property(
            "PowerSaveMode",
            if on { POWER_SAVE_ON } else { POWER_SAVE_OFF },
        )
        .await
        .context("GNOME did not change the display power mode")
}

async fn uncached_proxy(
    connection: &Connection,
    destination: &'static str,
    path: &'static str,
    interface: &'static str,
) -> zbus::Result<Proxy<'static>> {
    Builder::<Proxy<'_>>::new(connection)
        .destination(destination)?
        .path(path)?
        .interface(interface)?
        .cache_properties(CacheProperties::No)
        .build()
        .await
}

#[cfg(test)]
mod tests {
    use super::{
        LinuxDisplayPower, kde_enabled_output_count, linux_display_power, x11_active_output_count,
    };

    #[test]
    fn kde_counts_enabled_outputs_including_mirrors() {
        let mirrored = br#"{"outputs": [
            {"name": "eDP-1", "connected": true, "enabled": true, "replicationSource": 0},
            {"name": "HDMI-A-1", "connected": true, "enabled": true, "replicationSource": 1},
            {"name": "DP-1", "connected": false, "enabled": false}
        ]}"#;
        assert_eq!(kde_enabled_output_count(mirrored), Some(2));
        let one = br#"{"outputs": [
            {"name": "eDP-1", "connected": true, "enabled": true},
            {"name": "HDMI-A-1", "connected": true, "enabled": false}
        ]}"#;
        assert_eq!(kde_enabled_output_count(one), Some(1));
        // KScreen omits `enabled` for an output that cannot be disabled.
        let fixed = br#"{"outputs": [{"name": "eDP-1", "connected": true}]}"#;
        assert_eq!(kde_enabled_output_count(fixed), Some(1));
        assert_eq!(kde_enabled_output_count(b"not json"), None);
    }

    #[test]
    fn x11_counts_active_outputs_including_clones() {
        let header = "Screen 0: minimum 8 x 8, current 1920 x 1080, maximum 32767 x 32767\n";
        // Two outputs clone one image. RandR shows one monitor, but both screens light up.
        let cloned = format!(
            "{header}eDP-1 connected primary 1920x1080+0+0 (normal) 344mm x 194mm\n   1920x1080     60.00*+\nHDMI-1 connected 1920x1080+0+0 (normal) 527mm x 296mm\n   1920x1080     60.00*+\nDP-1 disconnected (normal left inverted right x axis y axis)\n"
        );
        assert_eq!(x11_active_output_count(&cloned), 2);
        // A connected output with no mode shows no image.
        let one = format!(
            "{header}eDP-1 connected primary 1920x1080+0+0 (normal) 344mm x 194mm\nHDMI-1 connected (normal left inverted right x axis y axis)\n"
        );
        assert_eq!(x11_active_output_count(&one), 1);
        // Hardware that cannot detect the connection still shows an image.
        let unknown = format!(
            "{header}eDP-1 connected primary 1920x1080+0+0 (normal)\nVGA-1 unknown connection 1920x1080+0+0 (normal)\n"
        );
        assert_eq!(x11_active_output_count(&unknown), 2);
        assert_eq!(x11_active_output_count("garbage"), 0);
    }

    #[test]
    fn display_power_follows_the_desktop_session() {
        let examples = [
            ("KDE", true, true, Some(LinuxDisplayPower::KdeWayland)),
            ("KDE", false, true, Some(LinuxDisplayPower::X11)),
            ("ubuntu:GNOME", true, false, Some(LinuxDisplayPower::Gnome)),
            ("GNOME", false, true, Some(LinuxDisplayPower::Gnome)),
            ("XFCE", false, true, Some(LinuxDisplayPower::X11)),
            ("sway", true, false, None),
            ("", false, false, None),
        ];
        for (desktop, wayland, x11, expected) in examples {
            assert_eq!(
                linux_display_power(desktop, wayland, x11),
                expected,
                "{desktop}"
            );
        }
    }
}
