use nokhwa::utils::{ApiBackend, CameraIndex, CameraInfo};

use super::{PresenceFailure, classify_camera_error};

/// Camera that the user can choose on the Sleep page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PresenceCameraChoice {
    /// Saved camera ID. It stays the same while the camera is connected.
    pub(crate) id: String,
    /// Camera name from the operating system.
    pub(crate) name: String,
    pub(super) index: CameraIndex,
}

pub(super) fn presence_camera_backend() -> Result<ApiBackend, PresenceFailure> {
    nokhwa::native_api_backend()
        .ok_or_else(|| PresenceFailure::CameraError("this platform has no camera backend".into()))
}

/// Lists the connected cameras, in the order the camera worker uses.
///
/// The list call blocks. Run it off the UI thread.
pub(crate) fn list_presence_cameras() -> Result<Vec<PresenceCameraChoice>, PresenceFailure> {
    // Debug builds accept fake camera names for native UI QA on hosts with no camera.
    #[cfg(debug_assertions)]
    if let Ok(names) = std::env::var("STATUS_DISPLAY_CAMERA_FIXTURE") {
        return Ok(fixture_presence_cameras(&names));
    }
    #[cfg(target_os = "windows")]
    init_presence_com_thread();
    let cameras = nokhwa::query(presence_camera_backend()?)
        .map_err(|error| classify_camera_error(&error, "could not list cameras"))?;
    Ok(cameras.iter().filter_map(presence_camera_choice).collect())
}

/// Fake cameras from a comma-separated name list. They never open.
#[cfg(debug_assertions)]
fn fixture_presence_cameras(names: &str) -> Vec<PresenceCameraChoice> {
    names
        .split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .zip(1..)
        .map(|(name, number)| PresenceCameraChoice {
            id: format!("fixture-camera-{number}"),
            name: name.into(),
            index: CameraIndex::String(format!("fixture-camera-{number}")),
        })
        .collect()
}

/// Picks the saved camera. With no saved camera, picks the first camera.
pub(super) fn select_presence_camera(
    cameras: Vec<PresenceCameraChoice>,
    saved: Option<&str>,
) -> Result<PresenceCameraChoice, PresenceFailure> {
    if cameras.is_empty() {
        return Err(PresenceFailure::NoCamera);
    }
    let mut cameras = cameras.into_iter();
    match saved {
        None => cameras.next().ok_or(PresenceFailure::NoCamera),
        Some(saved) => cameras
            .find(|camera| camera.id == saved)
            .ok_or(PresenceFailure::CameraMissing),
    }
}

/// Windows and macOS give each camera a stable ID in `misc`.
#[cfg(not(target_os = "linux"))]
pub(super) fn presence_camera_choice(info: &CameraInfo) -> Option<PresenceCameraChoice> {
    let misc = info.misc();
    let id = if misc.is_empty() {
        info.description().to_owned()
    } else {
        misc
    };
    Some(PresenceCameraChoice {
        id,
        name: info.human_name(),
        index: info.index().clone(),
    })
}

/// Linux lists each video node. A webcam can have more than one node, such as
/// a metadata node. Keep only the first node of each device. The ID is the
/// `/dev/v4l/by-id` link, which stays the same when device numbers change.
/// Without that link, or for a camera with no serial number, the ID is the
/// camera's sysfs device path and name.
/// The device path names the bus port, so another camera that later gets the
/// same `/dev/videoN` node has another ID, even when it is the same model.
#[cfg(target_os = "linux")]
pub(super) fn presence_camera_choice(info: &CameraInfo) -> Option<PresenceCameraChoice> {
    use std::{fs, path::PathBuf};

    let CameraIndex::Index(number) = info.index() else {
        return None;
    };
    let node_index = fs::read_to_string(format!("/sys/class/video4linux/video{number}/index")).ok();
    if !v4l_primary_node(node_index.as_deref()) || !v4l_capture_node(*number) {
        return None;
    }
    let node = PathBuf::from(format!("/dev/video{number}"));
    let stable_link = fs::read_dir("/dev/v4l/by-id").ok().and_then(|links| {
        links
            .filter_map(Result::ok)
            .map(|link| link.path())
            .find(|link| fs::canonicalize(link).is_ok_and(|target| target == node))
    });
    let name = info.human_name();
    let device = fs::canonicalize(format!("/sys/class/video4linux/video{number}/device")).ok();
    // udev builds the by-id link from the vendor and model when a camera has
    // no serial number, so two such cameras can share one link.
    let has_serial = device.as_ref().is_some_and(|device| {
        fs::read_to_string(device.join("../serial")).is_ok_and(|serial| !serial.trim().is_empty())
    });
    let id = match stable_link.filter(|_| has_serial) {
        Some(link) => link.to_string_lossy().into_owned(),
        None => format!("{}#{name}", device.unwrap_or(node).to_string_lossy()),
    };
    Some(PresenceCameraChoice {
        id,
        name,
        index: info.index().clone(),
    })
}

/// False for a node that cannot capture video, such as an idle loopback
/// output device. A node that does not open stays in the list, so the camera
/// error, such as missing permission, shows when the camera opens.
#[cfg(target_os = "linux")]
fn v4l_capture_node(number: u32) -> bool {
    use v4l::capability::Flags;

    let Ok(number) = usize::try_from(number) else {
        return true;
    };
    match v4l::Device::new(number).and_then(|device| device.query_caps()) {
        Ok(caps) => caps
            .capabilities
            .intersects(Flags::VIDEO_CAPTURE | Flags::VIDEO_CAPTURE_MPLANE),
        Err(_) => true,
    }
}

/// True for the first video node of a Linux device, or when sysfs has no index.
#[cfg(target_os = "linux")]
pub(super) fn v4l_primary_node(sysfs_index: Option<&str>) -> bool {
    sysfs_index.is_none_or(|index| index.trim() == "0")
}

/// True when the opened camera is the camera that the list chose.
///
/// The ID and the name must both match, so a different camera at the same
/// index never passes.
pub(super) fn opened_presence_camera_matches(
    opened: &CameraInfo,
    choice: &PresenceCameraChoice,
) -> bool {
    presence_camera_choice(opened)
        .is_some_and(|opened| opened.id == choice.id && opened.name == choice.name)
}

/// Initializes COM on this thread for Media Foundation.
///
/// nokhwa initializes COM only on the first thread that uses the camera
/// backend, so each camera thread does it here, in the same mode as nokhwa.
/// COM stays initialized until the thread ends: nokhwa uninitializes it when
/// the last camera closes, so a balancing call here could release it twice.
/// Only short-lived camera threads call this.
#[cfg(target_os = "windows")]
#[expect(
    unsafe_code,
    reason = "Media Foundation needs COM on each camera thread"
)]
pub(super) fn init_presence_com_thread() {
    use windows::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx,
    };
    // SAFETY: no reserved pointer. The thread ends after its camera work.
    let result = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
    if let Err(error) = result.ok() {
        log::debug!("camera thread keeps its COM mode: {error}");
    }
}
