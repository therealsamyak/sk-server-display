//! Shared phone dashboard with a native entry point for each operating system.

#[cfg(any(test, target_os = "android", target_os = "ios"))]
#[allow(dead_code)]
#[path = "../src/dashboard/status_format.rs"]
#[forbid(unsafe_code)]
mod status_format;

#[cfg(any(test, target_os = "android", target_os = "ios"))]
#[forbid(unsafe_code)]
mod shared;

#[cfg(any(target_os = "android", target_os = "ios"))]
#[forbid(unsafe_code)]
mod dashboard;
#[cfg(any(target_os = "android", target_os = "ios"))]
#[path = "../src/wallpaper/wallpaper_decode.rs"]
#[forbid(unsafe_code)]
mod wallpaper_decode;
#[cfg(any(target_os = "android", target_os = "ios"))]
use shared::Reading;

#[cfg(target_os = "android")]
mod android;
#[cfg(target_os = "android")]
use android::reading;

#[cfg(target_os = "ios")]
mod ios;
#[cfg(target_os = "ios")]
use ios::reading;

// Exercise the same file-backed preferences on hosts without a mobile SDK.
#[cfg(all(test, not(any(target_os = "android", target_os = "ios"))))]
#[path = "dashboard/wallpapers.rs"]
#[forbid(unsafe_code)]
mod wallpapers;

#[cfg(any(test, target_os = "android", target_os = "ios"))]
fn report_error(message: std::fmt::Arguments<'_>) {
    #[cfg(target_os = "android")]
    log::error!("{message}");
    #[cfg(not(target_os = "android"))]
    eprintln!("{message}");
}
