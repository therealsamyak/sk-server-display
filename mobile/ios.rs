use crate::{Reading, dashboard};
use gpui_mobile::{StatusBarContentStyle, ios};
use std::{
    ffi::{CStr, c_char},
    os::unix::ffi::OsStrExt,
    path::PathBuf,
};

#[derive(Default)]
#[repr(C)]
struct NativeReading {
    memory_available: i64,
    memory_total: i64,
    disk_available: i64,
    disk_total: i64,
    uptime: u64,
    offset: i32,
    battery: i32,
    charging: u8,
}

unsafe extern "C" {
    fn status_display_read_metrics(reading: *mut NativeReading);
}

pub(crate) fn reading() -> Reading {
    let mut native = NativeReading::default();
    // SAFETY: the call runs on the UIKit main thread during render. The host
    // writes the matching C struct synchronously and does not retain the pointer.
    unsafe { status_display_read_metrics(&mut native) };
    Reading {
        battery: native.battery,
        charging: native.charging != 0,
        memory: (native.memory_available, native.memory_total),
        disk: (native.disk_available, native.disk_total),
        uptime: native.uptime,
        offset: native.offset,
    }
}

/// # Safety
/// Called once on the UIKit main thread with a valid NUL-terminated path.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn status_display_launch(documents: *const c_char) {
    // SAFETY: the caller guarantees a readable C string for this call only.
    let documents = unsafe { CStr::from_ptr(documents) };
    let files = PathBuf::from(std::ffi::OsStr::from_bytes(documents.to_bytes()));
    ios::ffi::gpui_ios_set_embedded();
    ios::ffi::set_app_callback(Box::new(move |cx| {
        dashboard::launch(cx, files);
        ios::set_status_bar_style(StatusBarContentStyle::Light);
    }));
    ios::ffi::run_app();
}
