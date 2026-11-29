mod display_select;
#[cfg(target_os = "windows")]
mod display_windows;
mod status_app_icon;
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
mod status_display;
mod status_lock;
mod status_power;
mod status_presence;
pub(crate) mod status_release;
#[cfg(not(target_os = "linux"))]
pub(crate) mod status_reload;
mod status_tray;
pub(crate) mod status_update;
#[cfg(target_os = "linux")]
pub(crate) mod status_wayland;

pub(crate) use display_select::{DisplayChoice, StatusDisplays};
pub(crate) use status_app_icon::{AppIconText, HIDE_APP_ICON_TEXT, set_app_icon_hidden};
pub(crate) use status_display::DisplaySelector;
pub(crate) use status_lock::lock_status_session;
pub(crate) use status_power::{
    BatteryLabelChanged, BatteryReading, IdlePowerState, LocalBatteryStatus, StatusPower,
};
pub(crate) use status_presence::{
    MAX_PRESENCE_TIMEOUT_SECONDS, MIN_PRESENCE_TIMEOUT_SECONDS, PresenceAwayEvent,
    PresenceCameraChoice, PresenceSettings, StatusPresence,
};
pub(crate) use status_tray::{StatusTray, StatusTrayAction, start_status_tray};
