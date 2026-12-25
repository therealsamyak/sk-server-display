use crate::{Reading, dashboard};
use gpui_mobile::android::{host, jni as platform};
use jni::{
    EnvUnowned,
    objects::{JClass, JObject, JString},
    sys::jboolean,
};
use std::sync::{LazyLock, Mutex};

static READING: LazyLock<Mutex<Reading>> = LazyLock::new(|| Mutex::new(Reading::default()));
pub(crate) fn reading() -> Reading {
    *READING.lock().unwrap_or_else(|e| e.into_inner())
}

// android-activity links this symbol through gpui-mobile. The Java host uses
// the persistent host renderer instead of starting a NativeActivity thread.
#[expect(unsafe_code, reason = "Android native entry point")]
#[unsafe(no_mangle)]
fn android_main(_: android_activity::AndroidApp) {}

pub(crate) static CAN_GO_BACK: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

#[expect(unsafe_code, reason = "Android native entry point")]
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_therealsamyak_serverstatusdisplay_StatusActivity_start(
    mut env: EnvUnowned,
    activity: JObject,
    directory: JString,
) {
    env.with_env(|env| -> Result<(), jni::errors::Error> {
        android_logger::init_once(
            android_logger::Config::default()
                .with_max_level(log::LevelFilter::Warn)
                .with_tag("StatusDisplay"),
        );
        platform::install_panic_hook();
        if let Err(error) = platform::set_host_activity(env, &activity) {
            log::error!("Could not set GPUI host activity: {error}");
            return env.throw_new(
                jni::jni_str!("java/lang/IllegalStateException"),
                jni::jni_str!("GPUI activity unavailable"),
            );
        }
        let files = directory.try_to_string(env)?;
        host::start(move |cx| dashboard::launch(cx, files.into()));
        Ok(())
    })
    .resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[expect(unsafe_code, reason = "Android native entry point")]
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_therealsamyak_serverstatusdisplay_StatusActivity_surface(
    env: EnvUnowned,
    _: JClass,
    surface: JObject,
    density: f32,
) {
    if surface.is_null() {
        host::surface_destroyed();
    } else {
        // SAFETY: the SurfaceHolder callback supplies a live Surface on this JNI thread.
        if let Some(window) = unsafe {
            ndk::native_window::NativeWindow::from_surface(
                env.as_raw().cast(),
                surface.as_raw().cast(),
            )
        } {
            host::surface_created(window, density);
        }
    }
}

#[expect(unsafe_code, reason = "Android native entry point")]
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_therealsamyak_serverstatusdisplay_StatusActivity_active(
    _: EnvUnowned,
    _: JClass,
    active: jboolean,
) {
    if active {
        host::resumed()
    } else {
        host::paused()
    }
}

#[expect(unsafe_code, reason = "Android native entry point")]
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_therealsamyak_serverstatusdisplay_StatusActivity_touch(
    _: EnvUnowned,
    _: JClass,
    action: i32,
    x: f32,
    y: f32,
) {
    host::motion_event(action as u32, 0, &[host::Pointer { id: 0, x, y }]);
}

#[expect(unsafe_code, reason = "Android native entry point")]
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_therealsamyak_serverstatusdisplay_StatusActivity_back(
    _: EnvUnowned,
    _: JClass,
) -> jboolean {
    if !CAN_GO_BACK.load(std::sync::atomic::Ordering::Relaxed) {
        return false;
    }
    host::key(4, 0, 0);
    host::key(4, 1, 0);
    true
}

// SAFETY: the only export with this name matches the static Java method in StatusActivity.
#[expect(unsafe_code, reason = "Android native entry point")]
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_therealsamyak_serverstatusdisplay_StatusActivity_metrics(
    _: EnvUnowned,
    _: JClass,
    battery: i32,
    charging: jboolean,
    available: i64,
    total: i64,
    free: i64,
    capacity: i64,
    uptime: i64,
    offset: i32,
) {
    *READING.lock().unwrap_or_else(|e| e.into_inner()) = Reading {
        battery,
        charging,
        memory: (available, total),
        disk: (free, capacity),
        uptime: uptime.try_into().ok(),
        offset,
    };
}
