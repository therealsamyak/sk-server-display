use crate::{Reading, dashboard};
use gpui_mobile::{StatusBarContentStyle, ios};
use objc2_foundation::{
    NSSearchPathDirectory, NSSearchPathDomainMask, NSSearchPathForDirectoriesInDomains, NSThread,
};
use std::path::PathBuf;

#[repr(C)]
struct NativeReading {
    memory_available: i64,
    memory_total: i64,
    disk_available: i64,
    disk_total: i64,
    offset: i32,
    battery: i32,
    charging: u8,
}

// SAFETY: StatusMetrics.h declares the same scalar fields in the same order.
#[expect(unsafe_code, reason = "Native metrics declaration")]
unsafe extern "C" {
    // The host checks the UIKit thread and returns an initialized value.
    safe fn status_display_read_metrics() -> NativeReading;
}

pub(crate) fn reading() -> Reading {
    let native = status_display_read_metrics();
    Reading {
        battery: native.battery,
        charging: native.charging != 0,
        memory: (native.memory_available, native.memory_total),
        disk: (native.disk_available, native.disk_total),
        uptime: None,
        offset: native.offset,
    }
}

/// Called from the UIKit scene delegate when creating the first window.
// SAFETY: the sole definition matches the scene delegate declaration in StatusDisplay.h.
#[expect(unsafe_code, reason = "UIKit launch symbol")]
#[unsafe(no_mangle)]
extern "C" fn status_display_launch() -> bool {
    if !NSThread::isMainThread_class() {
        return false;
    }
    let paths = NSSearchPathForDirectoriesInDomains(
        NSSearchPathDirectory::DocumentDirectory,
        NSSearchPathDomainMask::UserDomainMask,
        true,
    );
    let Some(documents) = paths.firstObject() else {
        return false;
    };
    let files = PathBuf::from(documents.to_string());
    if let Err(error) = std::fs::create_dir_all(files.join("portraits")) {
        eprintln!("Could not create the portraits directory: {error}");
    }
    ios::ffi::gpui_ios_set_embedded();
    ios::ffi::set_app_callback(Box::new(move |cx| {
        dashboard::launch(cx, files);
        ios::set_status_bar_style(StatusBarContentStyle::Light);
    }));
    ios::ffi::run_app();
    true
}
