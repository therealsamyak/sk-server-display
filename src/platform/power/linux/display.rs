use std::time::Duration;

use anyhow::{Context as _, Result, anyhow};
use ashpd::zbus;
use gpui::{App, AppContext as _, Task};

use super::super::{DisplayPowerError, dbus_proxy, helper::run_display_helper};

/// Desktop service that can turn the display off and on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DisplayPowerService {
    KdeWayland,
    GnomeWayland,
    GnomeX11,
    X11,
}

impl DisplayPowerService {
    fn of_session(desktop: &str, wayland: bool, x11: bool) -> Option<Self> {
        let is = |name| {
            let mut names = desktop.split(':');
            names.any(|entry| entry.eq_ignore_ascii_case(name))
        };
        match (wayland, x11) {
            (true, _) if is("GNOME") => Some(Self::GnomeWayland),
            (false, _) if is("GNOME") => Some(Self::GnomeX11),
            (true, _) if is("KDE") => Some(Self::KdeWayland),
            (false, true) => Some(Self::X11),
            (true, _) | (false, false) => None,
        }
    }

    /// Counts the lit displays where GPUI can see several cloned ones as one. The power
    /// command turns all of them off.
    fn active_display_count(self) -> Result<usize> {
        match self {
            Self::GnomeWayland => Ok(1),
            Self::KdeWayland => {
                let json = run_display_helper("kscreen-doctor", &["--json"])
                    .context("could not count displays with kscreen-doctor")?;
                kscreen_display_count(&json)
            }
            Self::GnomeX11 | Self::X11 => {
                let listing = run_display_helper("xrandr", &["--query"])
                    .context("could not count monitors with xrandr")?;
                Ok(xrandr_display_count(&String::from_utf8_lossy(&listing)))
            }
        }
    }
}

/// Turns the display off or on with the desktop's display power service.
pub(crate) fn set_display_power(
    on: bool,
    _stay_signed_in: bool,
    cx: &App,
) -> Task<Result<(), DisplayPowerError>> {
    cx.background_spawn(async move {
        let set = |name| std::env::var_os(name).is_some_and(|value| !value.is_empty());
        let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
        let service =
            DisplayPowerService::of_session(&desktop, set("WAYLAND_DISPLAY"), set("DISPLAY"))
                .ok_or_else(|| anyhow!("display sleep is not supported on this desktop"))
                .map_err(DisplayPowerError::Refused)?;
        if !on {
            let count = service
                .active_display_count()
                .map_err(DisplayPowerError::Refused)?;
            if count != 1 {
                let error = anyhow!("sleep needs one display, and {count} are active");
                return Err(DisplayPowerError::Refused(error));
            }
        }
        let mode = if on { "on" } else { "off" };
        match service {
            DisplayPowerService::KdeWayland => {
                run_display_helper("kscreen-doctor", &["--dpms", mode]).map(drop)
            }
            DisplayPowerService::GnomeWayland | DisplayPowerService::GnomeX11 => {
                set_mutter_power_save(on).await
            }
            DisplayPowerService::X11 => {
                run_display_helper("xset", &["dpms", "force", mode]).map(drop)
            }
        }
        .map_err(DisplayPowerError::Failed)
    })
}

/// Counts the outputs that are on in `kscreen-doctor --json`.
fn kscreen_display_count(json: &[u8]) -> Result<usize> {
    #[derive(serde::Deserialize)]
    struct Config {
        outputs: Vec<Output>,
    }
    #[derive(serde::Deserialize)]
    struct Output {
        #[serde(default)]
        connected: bool,
        /// KScreen omits it for an output that is always on.
        #[serde(default = "always_on")]
        enabled: bool,
    }
    fn always_on() -> bool {
        true
    }
    let config: Config =
        serde_json::from_slice(json).context("kscreen-doctor did not report the displays")?;
    let on = config.outputs.iter();
    Ok(on
        .filter(|output| output.connected && output.enabled)
        .count())
}

/// Counts the outputs that show an image in `xrandr --query`. They have a position, such as
/// `HDMI-1 connected 1920x1080+0+0`. Some drivers cannot tell whether one is connected.
fn xrandr_display_count(listing: &str) -> usize {
    let has_position = |word: &str| {
        word.starts_with(|first: char| first.is_ascii_digit())
            && word.contains('x')
            && word.contains('+')
    };
    listing
        .lines()
        .filter(|line| !line.starts_with(char::is_whitespace) && !line.starts_with("Screen "))
        .filter(|line| line.split_whitespace().skip(1).take(4).any(has_position))
        .count()
}

async fn set_mutter_power_save(on: bool) -> Result<()> {
    const MUTTER: &str = "org.gnome.Mutter.DisplayConfig";
    const POWER_SAVE_ON: i32 = 0;
    const POWER_SAVE_OFF: i32 = 3;
    let mode = if on { POWER_SAVE_ON } else { POWER_SAVE_OFF };
    // A timeout keeps a stuck Mutter from blocking later wake commands.
    let session = zbus::connection::Builder::session()?
        .method_timeout(Duration::from_secs(5))
        .build()
        .await
        .context("could not open the desktop session bus")?;
    dbus_proxy(&session, MUTTER, "/org/gnome/Mutter/DisplayConfig", MUTTER)
        .await?
        .set_property("PowerSaveMode", mode)
        .await
        .context("GNOME did not change the display power mode")
}

#[cfg(test)]
mod tests {
    use super::{DisplayPowerService, kscreen_display_count, xrandr_display_count};

    #[test]
    fn kde_counts_enabled_outputs_including_mirrors() {
        for (json, expected) in [
            (
                r#"{"outputs": [{"connected": true, "enabled": true}, {"connected": true, "enabled": true, "replicationSource": 1}, {"connected": false}]}"#,
                Some(2),
            ),
            (
                r#"{"outputs": [{"connected": true}, {"connected": true, "enabled": false}]}"#,
                Some(1),
            ),
            ("not json", None),
        ] {
            assert_eq!(kscreen_display_count(json.as_bytes()).ok(), expected);
        }
    }

    #[test]
    fn x11_counts_active_outputs_including_clones() {
        let first = "Screen 0: minimum 8 x 8, current 1920 x 1080, maximum 32767 x 32767\n\
            eDP-1 connected primary 1920x1080+0+0 (normal) 344mm x 194mm\n   1920x1080  60.00*+\n";
        for (second, expected) in [
            ("HDMI-1 connected 1920x1080+0+0 (normal) 527mm x 296mm", 2),
            ("VGA-1 unknown connection 1920x1080+0+0 (normal)", 2),
            (
                "HDMI-1 connected (normal left inverted right x axis y axis)",
                1,
            ),
            (
                "DP-1 disconnected (normal left inverted right x axis y axis)",
                1,
            ),
        ] {
            let listing = format!("{first}{second}\n");
            assert_eq!(xrandr_display_count(&listing), expected, "{second}");
        }
    }

    #[test]
    fn display_power_follows_the_desktop_session() {
        use DisplayPowerService::{GnomeWayland, GnomeX11, KdeWayland, X11};
        for (desktop, wayland, x11, expected) in [
            ("KDE", true, true, Some(KdeWayland)),
            ("KDE", false, true, Some(X11)),
            ("ubuntu:GNOME", true, false, Some(GnomeWayland)),
            ("GNOME", false, true, Some(GnomeX11)),
            ("XFCE", false, true, Some(X11)),
            ("sway", true, false, None),
            ("", false, false, None),
        ] {
            let service = DisplayPowerService::of_session(desktop, wayland, x11);
            assert_eq!(service, expected, "{desktop}");
        }
    }
}
