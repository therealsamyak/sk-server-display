//! Status display configuration: the one `config.toml` that the user, a coding
//! agent and the app's Settings edit.
//!
//! The file stays on the display machine and never goes into Git, because it
//! names private hosts. See `config.example.toml`.

mod check;
mod edit;
mod file;
#[cfg(test)]
mod tests;
mod watch;

use std::{fmt, num::NonZeroU32, path::PathBuf};

use serde::{Deserialize, Deserializer, Serialize, de::Error as _};
use toml::Spanned;
use ureq::http::Uri;

use crate::{
    metrics::agent_usage::UsageRange,
    platform::{DisplaySelector, TimeOfDay},
    wallpaper::{ImageId, PanelAppearance, PanelPlacement, PlaylistChoice, WallpaperId},
};

#[cfg(test)]
pub(crate) use check::parse_status_config;
pub(crate) use check::{check_image_name, is_reserved_image_id, slideshow_name_problem};
pub(crate) use edit::status_config_text;
pub(crate) use file::{ConfigNotice, StatusConfigFile, default_status_config_path};
pub(crate) use watch::{ConfigWatch, LOOK_INTERVAL, WatchedFiles};

/// Shortest allowed time with no person, so one missed frame cannot sleep the display.
pub(crate) const MIN_ABSENCE_TIMEOUT_SECONDS: u32 = 10;
/// Longest allowed time with no person: one day.
pub(crate) const MAX_ABSENCE_TIMEOUT_SECONDS: u32 = 24 * 60 * 60;

/// Shortest time between two reads of the Uptime Kuma status page.
const MIN_KUMA_POLL_SECONDS: u32 = 10;
/// Longest time between two reads of the Uptime Kuma status page: one day.
const MAX_KUMA_POLL_SECONDS: u32 = 24 * 60 * 60;

/// Contents of `config.toml`. Each table has its own struct below.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct StatusConfig {
    pub clock_format: ClockFormat,
    pub temperature_unit: TemperatureUnit,
    /// Connect directly to metrics URLs with no proxy or redirects.
    pub direct_metrics_http: bool,
    pub window: WindowConfig,
    pub power: PowerConfig,
    pub updates: UpdatesConfig,
    pub t3_code: T3CodeConfig,
    /// Host cards, in column order. `None`: one card for this machine.
    #[serde(rename = "host", deserialize_with = "hosts")]
    pub hosts: Option<Vec<HostConfig>>,
    pub uptime_kuma: Option<KumaConfig>,
    pub scrutiny: Option<ScrutinyConfig>,
    pub tailscale: TailscaleConfig,
    pub ai_usage: AiUsageConfig,
    pub camera_sleep: CameraSleepConfig,
    pub wallpapers: WallpapersConfig,
}

/// How the app writes the time of day.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq)]
pub(crate) enum ClockFormat {
    #[default]
    #[serde(rename = "24h")]
    Hours24,
    #[serde(rename = "12h")]
    Hours12,
}

/// Unit of the temperatures on screen. Readings stay in Celsius.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum TemperatureUnit {
    #[default]
    Celsius,
    Fahrenheit,
}

/// `[window]`: where and how the dashboard opens.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct WindowConfig {
    pub display: DisplaySelector,
    pub fullscreen: bool,
    /// Hide the Dock icon or the taskbar button. No effect on Linux.
    pub hide_app_icon: bool,
}

impl Default for WindowConfig {
    fn default() -> Self {
        Self {
            display: DisplaySelector::Last,
            fullscreen: true,
            hide_app_icon: false,
        }
    }
}

/// `[power]`
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct PowerConfig {
    /// The user's Stay awake choice, even if the system refuses the request.
    pub keep_awake: bool,
}

/// `[updates]`
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct UpdatesConfig {
    /// `false`: no checks for new versions of this app and no version button.
    pub check: bool,
    /// Offer release candidates in the update check.
    pub release_candidates: bool,
    /// Check for updates of the operating system and show their button.
    pub system: bool,
}

impl Default for UpdatesConfig {
    fn default() -> Self {
        Self {
            check: true,
            release_candidates: false,
            system: true,
        }
    }
}

/// `[t3_code]`
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct T3CodeConfig {
    /// Show the T3 Code button on a computer that can use T3 Code.
    pub enabled: bool,
}

impl Default for T3CodeConfig {
    fn default() -> Self {
        Self { enabled: true }
    }
}

/// `[[host]]`: one named host card.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub(crate) struct HostConfig {
    pub name: String,
    #[serde(flatten)]
    pub source: HostSource,
}

/// Where a host card reads from, with the keys that only this source has.
#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(tag = "source", rename_all = "kebab-case")]
pub(crate) enum HostSource {
    Local {
        show_btop: bool,
    },
    Glances {
        url: MetricsUrl,
        /// Tailscale device to show when Glances does not answer.
        fallback_device: Option<String>,
        show_btop: bool,
    },
    /// Online status only.
    Tailscale {
        device: String,
    },
}

/// Serde knows only the place of the whole list, so an error names the place of its table.
fn hosts<'de, D: Deserializer<'de>>(value: D) -> Result<Option<Vec<HostConfig>>, D::Error> {
    let hosts = Vec::<Spanned<HostKeys>>::deserialize(value)?.into_iter();
    let hosts = hosts.map(|keys| {
        let start = keys.span().start;
        HostConfig::try_from(keys.into_inner())
            .map_err(|problem| D::Error::custom(format!("at {start}: {problem}")))
    });
    hosts.collect::<Result<_, _>>().map(Some)
}

/// The keys of `[[host]]` as the file has them, before `source` sorts them.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HostKeys {
    name: String,
    source: HostSourceName,
    url: Option<MetricsUrl>,
    device: Option<String>,
    fallback_device: Option<String>,
    show_btop: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
enum HostSourceName {
    Local,
    Glances,
    Tailscale,
}

impl TryFrom<HostKeys> for HostConfig {
    type Error = String;

    fn try_from(keys: HostKeys) -> Result<Self, String> {
        let source = match keys.source {
            HostSourceName::Local => {
                unused("url", keys.url, r#""glances""#)?;
                unused("fallback_device", keys.fallback_device, r#""glances""#)?;
                unused("device", keys.device, r#""tailscale""#)?;
                HostSource::Local {
                    show_btop: keys.show_btop.unwrap_or(true),
                }
            }
            HostSourceName::Glances => {
                unused("device", keys.device, r#""tailscale""#)?;
                HostSource::Glances {
                    url: needed("url", keys.url, r#""glances" needs a URL"#)?,
                    fallback_device: keys.fallback_device,
                    show_btop: keys.show_btop.unwrap_or(false),
                }
            }
            HostSourceName::Tailscale => {
                unused("url", keys.url, r#""glances""#)?;
                unused("fallback_device", keys.fallback_device, r#""glances""#)?;
                unused("show_btop", keys.show_btop, r#""local" or "glances""#)?;
                HostSource::Tailscale {
                    device: needed("device", keys.device, r#""tailscale" needs a device name"#)?,
                }
            }
        };
        Ok(Self {
            name: keys.name,
            source,
        })
    }
}

fn unused<T>(key: &str, value: Option<T>, sources: &str) -> Result<(), String> {
    value.map_or(Ok(()), |_| {
        Err(key_problem(key, &format!("only for source = {sources}")))
    })
}

fn needed<T>(key: &str, value: Option<T>, problem: &str) -> Result<T, String> {
    value.ok_or_else(|| key_problem(key, &format!("source = {problem}")))
}

/// An error about one key of a table. `check` moves it to the place of that key.
fn key_problem(key: &str, problem: &str) -> String {
    format!("key `{key}`: {problem}")
}

/// Base URL of Glances, Uptime Kuma or Scrutiny, without a slash at the end.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(try_from = "String")]
pub(crate) struct MetricsUrl(String);

impl TryFrom<String> for MetricsUrl {
    type Error = &'static str;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        let uri: Uri = text.parse().map_err(|_| "expected an HTTP or HTTPS URL")?;
        let has_plain_host = uri
            .authority()
            .is_some_and(|host| !host.as_str().contains('@'));
        let is_http = matches!(uri.scheme_str(), Some("http" | "https"));
        if is_http && has_plain_host && uri.query().is_none() && !text.contains('#') {
            Ok(Self(text.trim_end_matches('/').into()))
        } else {
            Err("use an HTTP or HTTPS base URL without credentials, query, or fragment")
        }
    }
}

impl fmt::Display for MetricsUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// `[uptime_kuma]`: Uptime Kuma public status page.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct KumaConfig {
    pub url: MetricsUrl,
    /// Status page slug.
    pub status_page: String,
    /// Time between two reads of the status page.
    #[serde(
        default = "default_kuma_poll_seconds",
        deserialize_with = "kuma_poll_seconds"
    )]
    pub poll_interval_seconds: NonZeroU32,
}

fn default_kuma_poll_seconds() -> NonZeroU32 {
    NonZeroU32::MIN.saturating_add(29)
}

fn kuma_poll_seconds<'de, D: Deserializer<'de>>(value: D) -> Result<NonZeroU32, D::Error> {
    whole_number(value, MIN_KUMA_POLL_SECONDS, MAX_KUMA_POLL_SECONDS)
}

/// `[scrutiny]`: Scrutiny web server.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct ScrutinyConfig {
    pub url: MetricsUrl,
    /// Glances URL of the computer with the disks, for used space.
    pub glances_url: Option<MetricsUrl>,
    /// Drives to join to one shared size.
    #[serde(default)]
    pub raid: Vec<RaidConfig>,
}

/// `[[scrutiny.raid]]`: drives in one RAID array.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct RaidConfig {
    /// RAID level: 0, 1, 4, 5, 6 or 10.
    #[serde(default = "default_raid_level")]
    pub level: u8,
    /// Name in configuration errors.
    pub name: Option<String>,
    /// Device names in Scrutiny, such as `sda`.
    pub devices: Vec<String>,
}

fn default_raid_level() -> u8 {
    1
}

/// `[tailscale]`: Tailscale device list.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct TailscaleConfig {
    pub show_devices: bool,
    /// Tailscale command name or path.
    pub command: String,
}

impl Default for TailscaleConfig {
    fn default() -> Self {
        Self {
            show_devices: false,
            command: "tailscale".into(),
        }
    }
}

/// `[ai_usage]`: the AI Usage card.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(try_from = "AiUsageKeys")]
pub(crate) struct AiUsageConfig {
    /// `false` hides the card and stops all its reads.
    pub enabled: bool,
    pub range: UsageRange,
    #[serde(flatten, skip_serializing_if = "UsageSource::is_local")]
    pub source: UsageSource,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum UsageSource {
    /// The sessions on this computer.
    Local,
    T3(T3UsageConfig),
    Proxy(UsageProxyConfig),
}

impl UsageSource {
    fn is_local(&self) -> bool {
        matches!(self, Self::Local)
    }
}

/// The keys of `[ai_usage]` as the file has them.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AiUsageKeys {
    enabled: Option<bool>,
    #[serde(default)]
    range: UsageRange,
    t3: Option<T3UsageConfig>,
    proxy: Option<UsageProxyConfig>,
}

impl TryFrom<AiUsageKeys> for AiUsageConfig {
    type Error = String;

    fn try_from(keys: AiUsageKeys) -> Result<Self, String> {
        let source = match (keys.t3, keys.proxy) {
            (None, None) => UsageSource::Local,
            (Some(t3), None) => UsageSource::T3(t3),
            (None, Some(proxy)) => UsageSource::Proxy(proxy),
            (Some(_), Some(_)) => {
                let problem = "use only one of [ai_usage.t3] and [ai_usage.proxy]";
                return Err(key_problem("proxy", problem));
            }
        };
        Ok(Self {
            enabled: keys.enabled.unwrap_or(true),
            range: keys.range,
            source,
        })
    }
}

impl Default for AiUsageConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            range: UsageRange::default(),
            source: UsageSource::Local,
        }
    }
}

/// `[ai_usage.t3]`: usage of one or more T3 Code servers.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct T3UsageConfig {
    pub time_zone: String,
    pub servers: Vec<String>,
    /// Permit unencrypted HTTP outside loopback and Tailscale.
    #[serde(default)]
    pub allow_http: bool,
}

/// `[ai_usage.proxy]`: usage totals from an HTTP endpoint.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct UsageProxyConfig {
    pub url: String,
    /// Name of the environment variable with the token.
    pub token_env: Option<String>,
    /// Permit unencrypted HTTP outside loopback and Tailscale.
    #[serde(default)]
    pub allow_http: bool,
}

/// `[camera_sleep]`
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct CameraSleepConfig {
    /// The user turned on camera sleep. Off by default.
    pub enabled: bool,
    /// Time with no person before the display sleeps.
    #[serde(deserialize_with = "absence_timeout_seconds")]
    pub absence_timeout_seconds: NonZeroU32,
    /// ID of the chosen camera. `None` uses the first camera.
    pub camera: Option<String>,
    /// The computer does not lock while the camera has the display off. Off by
    /// default, because anyone in view can then use the computer.
    pub stay_signed_in: bool,
    /// Time of day when the display stays on without the camera. `None`: never.
    pub active_hours: Option<ActiveHours>,
}

impl Default for CameraSleepConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            absence_timeout_seconds: NonZeroU32::MIN.saturating_add(299),
            camera: None,
            stay_signed_in: false,
            active_hours: None,
        }
    }
}

/// `active_hours` in `[camera_sleep]`. They apply only while camera detection is on.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct ActiveHours {
    /// First minute with the display always on.
    pub start: TimeOfDay,
    /// First minute after `start` when the camera decides again. An earlier
    /// time than `start` is on the next day.
    pub end: TimeOfDay,
}

impl Default for ActiveHours {
    fn default() -> Self {
        Self {
            start: TimeOfDay::from_hour(8),
            end: TimeOfDay::from_hour(22),
        }
    }
}

/// `[wallpapers]`: the wallpaper on screen and the user's collection.
/// Without `show` and `play`, the plain background shows.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct WallpapersConfig {
    /// Folder with one wallpaper file for each status style, named after
    /// the style, such as `cyrene-bow.png`. JPEG and PNG files work.
    /// If omitted, the preset gallery stays hidden.
    pub presets: Option<PathBuf>,
    /// One fixed wallpaper.
    pub show: Option<WallpaperId>,
    /// The slideshow to play.
    pub play: Option<PlaylistChoice>,
    pub favorites: Vec<WallpaperId>,
    /// Time per slide of the All and Favorites slideshows.
    #[serde(deserialize_with = "interval_minutes")]
    pub interval_minutes: NonZeroU32,
    pub images: Vec<ImportedWallpaper>,
    pub slideshows: Vec<StatusPlaylist>,
}

impl Default for WallpapersConfig {
    fn default() -> Self {
        Self {
            presets: None,
            show: None,
            play: None,
            favorites: Vec::new(),
            interval_minutes: default_interval_minutes(),
            images: Vec::new(),
            slideshows: Vec::new(),
        }
    }
}

/// `[[wallpapers.images]]`: a user-owned file and the layout that follows it
/// through slideshows.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct ImportedWallpaper {
    pub id: ImageId,
    /// Name in Settings. `None` shows the ID.
    pub name: Option<String>,
    pub path: PathBuf,
    #[serde(default)]
    pub placement: PanelPlacement,
    #[serde(default)]
    pub appearance: PanelAppearance,
}

/// `[[wallpapers.slideshows]]`: one ordered set of wallpapers and its time per slide.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct StatusPlaylist {
    pub name: String,
    #[serde(default)]
    pub items: Vec<WallpaperId>,
    #[serde(
        default = "default_interval_minutes",
        deserialize_with = "interval_minutes"
    )]
    pub interval_minutes: NonZeroU32,
}

pub(crate) fn default_interval_minutes() -> NonZeroU32 {
    NonZeroU32::MIN.saturating_add(59)
}

fn interval_minutes<'de, D: Deserializer<'de>>(value: D) -> Result<NonZeroU32, D::Error> {
    whole_number(value, 1, u32::MAX)
}

fn absence_timeout_seconds<'de, D: Deserializer<'de>>(value: D) -> Result<NonZeroU32, D::Error> {
    whole_number(
        value,
        MIN_ABSENCE_TIMEOUT_SECONDS,
        MAX_ABSENCE_TIMEOUT_SECONDS,
    )
}

/// Reads a number, and names the allowed range in the error.
fn whole_number<'de, D: Deserializer<'de>>(
    value: D,
    min: u32,
    max: u32,
) -> Result<NonZeroU32, D::Error> {
    let number = i64::deserialize(value)?;
    u32::try_from(number)
        .ok()
        .filter(|number| (min..=max).contains(number))
        .and_then(NonZeroU32::new)
        .ok_or_else(|| {
            D::Error::custom(format!(
                "{number} is not allowed, use a whole number from {min} to {max}"
            ))
        })
}
