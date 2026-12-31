use anyhow::{Result, anyhow};
use nokhwa::{
    NokhwaError,
    utils::{ApiBackend, CameraIndex, CameraInfo},
};

use super::camera_error;

/// Comma-separated names of fake cameras, for desktop QA in debug builds.
#[cfg(any(debug_assertions, target_os = "macos"))]
pub(super) const FIXTURE: &str = "STATUS_DISPLAY_CAMERA_FIXTURE";

#[cfg(target_os = "macos")]
pub(super) const CAMERA_DENIED_TEXT: &str =
    "Camera access denied. Allow it in System Settings > Privacy & Security > Camera.";
#[cfg(target_os = "windows")]
const CAMERA_DENIED_TEXT: &str =
    "Camera access denied. Allow desktop apps in Settings > Privacy & security > Camera.";
#[cfg(target_os = "linux")]
const CAMERA_DENIED_TEXT: &str = "Camera access denied. Check the camera device permissions.";

/// Camera that the user can choose on the Sleep page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PresenceCameraChoice {
    /// Saved camera ID. It stays the same while the camera is connected.
    pub(crate) id: String,
    pub(crate) name: String,
    pub(super) index: CameraIndex,
}

pub(super) fn camera_backend() -> Result<ApiBackend> {
    nokhwa::native_api_backend().ok_or_else(|| camera_error("this platform has no camera backend"))
}

/// Lists the connected cameras. This blocks, and on Windows it needs a thread of its own.
pub(crate) fn list_presence_cameras() -> Result<Vec<PresenceCameraChoice>> {
    #[cfg(debug_assertions)]
    if let Ok(names) = std::env::var(FIXTURE) {
        return Ok(fixture_cameras(&names));
    }
    #[cfg(target_os = "windows")]
    init_camera_com_thread();
    let cameras = nokhwa::query(camera_backend()?)
        .map_err(|error| camera_failure(&error, "could not list cameras"))?;
    Ok(cameras.iter().filter_map(camera_choice).collect())
}

#[cfg(debug_assertions)]
fn fixture_cameras(names: &str) -> Vec<PresenceCameraChoice> {
    let names = names.split(',').map(str::trim);
    (1..)
        .zip(names.filter(|name| !name.is_empty()))
        .map(|(number, name)| PresenceCameraChoice {
            id: format!("fixture-camera-{number}"),
            name: name.into(),
            index: CameraIndex::Index(number),
        })
        .collect()
}

/// Windows and macOS give each camera a stable ID in `misc`.
#[cfg(not(target_os = "linux"))]
#[expect(clippy::unnecessary_wraps, reason = "Linux skips some video nodes")]
pub(super) fn camera_choice(info: &CameraInfo) -> Option<PresenceCameraChoice> {
    let misc = info.misc();
    Some(PresenceCameraChoice {
        id: if misc.is_empty() {
            info.description().to_owned()
        } else {
            misc
        },
        name: info.human_name(),
        index: info.index().clone(),
    })
}

/// Linux lists each video node. A camera can have more than one, such as a metadata node,
/// so only its first node counts, and only with the single-plane API that nokhwa uses.
///
/// The ID is the `/dev/v4l/by-id` link, which stays the same when device numbers change.
/// udev builds it from the vendor and model if a camera has no serial number, so two such
/// cameras can share one. Their ID is the device path, which names the port, and the name.
#[cfg(target_os = "linux")]
pub(super) fn camera_choice(info: &CameraInfo) -> Option<PresenceCameraChoice> {
    use std::{fs, path::PathBuf};
    use v4l::capability::Flags;

    let CameraIndex::Index(number) = info.index() else {
        return None;
    };
    let class = PathBuf::from(format!("/sys/class/video4linux/video{number}"));
    let node = PathBuf::from(format!("/dev/video{number}"));
    let node_index = fs::read_to_string(class.join("index"));
    // A node that cannot answer stays, so opening it can report the error.
    let capabilities = v4l::Device::with_path(&node).and_then(|device| device.query_caps());
    if node_index.is_ok_and(|index| index.trim() != "0")
        || capabilities.is_ok_and(|all| !all.capabilities.contains(Flags::VIDEO_CAPTURE))
    {
        return None;
    }
    let name = info.human_name();
    let device = fs::canonicalize(class.join("device")).ok();
    let has_serial = device.as_ref().is_some_and(|device| {
        fs::read_to_string(device.join("../serial")).is_ok_and(|serial| !serial.trim().is_empty())
    });
    let stable_link = has_serial
        .then(|| fs::read_dir("/dev/v4l/by-id").ok())
        .flatten()
        .into_iter()
        .flatten()
        .filter_map(|link| Some(link.ok()?.path()))
        .find(|link| fs::canonicalize(link).is_ok_and(|target| target == node));
    let id = match stable_link {
        Some(link) => link.to_string_lossy().into_owned(),
        None => format!("{}#{name}", device.unwrap_or(node).display()),
    };
    Some(PresenceCameraChoice {
        id,
        name,
        index: info.index().clone(),
    })
}

/// Text for a camera error. Denied access has its own, which tells what to change.
pub(super) fn camera_failure(error: &NokhwaError, action: &str) -> anyhow::Error {
    let text = error.to_string().to_lowercase();
    let denied = [
        "permission denied",
        "access is denied",
        "access denied",
        "0x80070005",
        "not authorized",
        "notauthorized",
    ];
    if denied.iter().any(|reason| text.contains(reason)) {
        anyhow!(CAMERA_DENIED_TEXT)
    } else {
        camera_error(format_args!("{action}: {error}"))
    }
}

/// Starts COM on this thread for Media Foundation, in the mode of nokhwa, which does it only
/// on the first thread that uses a camera. nokhwa ends COM when the last camera closes, so
/// a balancing call here could end it twice.
#[cfg(target_os = "windows")]
#[expect(
    unsafe_code,
    reason = "Media Foundation needs COM on each camera thread"
)]
fn init_camera_com_thread() {
    use windows::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx,
    };
    // SAFETY: no reserved pointer. The thread ends after its camera work.
    let result = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
    if let Err(error) = result.ok() {
        log::debug!("camera thread keeps its COM mode: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn camera_errors_separate_denied_access() {
        for (error, denied) in [
            (
                NokhwaError::OpenDeviceError("0".into(), "Permission denied (os error 13)".into()),
                true,
            ),
            (
                NokhwaError::OpenDeviceError("0".into(), "Access is denied. (0x80070005)".into()),
                true,
            ),
            (
                NokhwaError::GeneralError("AVAuthorizationStatusNotAuthorized".into()),
                true,
            ),
            (
                NokhwaError::OpenStreamError("Device or resource busy".into()),
                false,
            ),
        ] {
            let text = camera_failure(&error, "could not start the camera").to_string();
            let start = if denied {
                "Camera access denied. "
            } else {
                "Camera unavailable: could not start the camera: "
            };
            assert!(text.starts_with(start), "{text}");
        }
    }
}
