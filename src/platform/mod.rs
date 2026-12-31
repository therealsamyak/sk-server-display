mod display;
#[cfg(target_os = "windows")]
mod display_windows;
#[cfg(target_os = "macos")]
mod macos_fullscreen;
mod power;
mod presence;
pub(crate) mod release;
#[cfg(not(target_os = "linux"))]
pub(crate) mod reload;
mod system_update;
pub(crate) mod update;
#[cfg(target_os = "linux")]
pub(crate) mod wayland;
#[cfg(target_os = "linux")]
pub(crate) mod wayland_touch;
mod window;

pub(crate) use display::{DisplayChoice, DisplaySelector, StatusDisplays};
#[cfg(target_os = "macos")]
pub(crate) use macos_fullscreen::update_cover_level;
pub(crate) use power::{
    BatteryLabelChanged, BatteryReading, IdlePowerState, LocalBatteryStatus, StatusPower,
    stay_signed_in_supported,
};
pub(crate) use presence::{PresenceCameraChoice, StatusPresence, TimeOfDay};
pub(crate) use system_update::{
    SystemRestartError, SystemUpdateNotice, check_available_update, check_waiting_restart,
    open_system_update_screen, restart_for_system_update,
};
pub(crate) use window::{
    CAN_HIDE_APP_ICON, keep_window_in_front, send_touch_pans_as_drags, set_app_icon_hidden,
    toggle_window_fullscreen, window_is_fullscreen,
};
