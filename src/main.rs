//! Server status display: a full-screen, continuously updating status board.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod config;
mod dashboard;
mod fonts;
mod metrics;
mod platform;
mod profile;
mod render_image;
mod scroll_bar;
mod startup;
mod t3_code;
mod wallpaper;

fn main() {
    #[cfg(all(windows, not(debug_assertions)))]
    #[expect(unsafe_code, reason = "AttachConsole requires a Win32 call")]
    // SAFETY: ATTACH_PARENT_PROCESS selects the parent without passing pointers.
    unsafe {
        use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
    }
    #[cfg(debug_assertions)]
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--check-camera-fixture"))
    {
        println!("camera-fixture-supported");
        return;
    }
    app::run();
}
