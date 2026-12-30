mod app_icon;
mod display;
mod display_select;
#[cfg(target_os = "windows")]
mod display_windows;
mod power;
mod presence;
pub(crate) mod release;
#[cfg(not(target_os = "linux"))]
pub(crate) mod reload;
mod system_update;
pub(crate) mod update;
#[cfg(target_os = "linux")]
pub(crate) mod wayland;
mod window_front;

pub(crate) use app_icon::{AppIconText, HIDE_APP_ICON_TEXT, set_app_icon_hidden};
pub(crate) use display::DisplaySelector;
pub(crate) use display_select::{DisplayChoice, StatusDisplays};
pub(crate) use power::{
    BatteryLabelChanged, BatteryReading, IdlePowerState, LocalBatteryStatus, StatusPower,
    stay_signed_in_supported,
};
pub(crate) use presence::{
    ActiveHours, MAX_PRESENCE_TIMEOUT_SECONDS, MIN_PRESENCE_TIMEOUT_SECONDS, PresenceCameraChoice,
    PresenceSettings, StatusPresence, TimeOfDay,
};
pub(crate) use system_update::{
    SystemRestartError, SystemUpdateNotice, check_available_update, check_waiting_restart,
    open_system_update_screen, restart_for_system_update, system_update_checks_enabled,
};
pub(crate) use window_front::keep_window_in_front;
