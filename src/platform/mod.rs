mod app_icon;
mod display;
mod display_select;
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
mod touch_pan;
pub(crate) mod update;
#[cfg(target_os = "linux")]
pub(crate) mod wayland;
#[cfg(target_os = "linux")]
pub(crate) mod wayland_touch;
mod window_front;

pub(crate) use app_icon::{
    CAN_HIDE_APP_ICON, set_app_icon_hidden, toggle_window_fullscreen, window_is_fullscreen,
};
pub(crate) use display::DisplaySelector;
pub(crate) use display_select::{DisplayChoice, StatusDisplays};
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
pub(crate) use touch_pan::send_touch_pans_as_drags;
pub(crate) use window_front::keep_window_in_front;
