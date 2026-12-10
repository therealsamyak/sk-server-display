//! Camera worker for presence detection.
//!
//! The worker runs on its own thread because camera APIs block. It reads one
//! frame each second, asks the person detector about it, and drops it. No
//! frame leaves this thread, and no frame is written to disk.

use std::{
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, RecvTimeoutError, TryRecvError},
    },
    time::Duration,
};

use image::{ImageFormat, RgbImage, imageops::FilterType};
use nokhwa::{
    Buffer, Camera, NokhwaError,
    pixel_format::RgbFormat,
    utils::{
        ApiBackend, CameraFormat, CameraIndex, CameraInfo, FrameFormat, RequestedFormat,
        RequestedFormatType,
    },
};

use super::presence_detector::{PERSON_SCORE_THRESHOLD, PersonDetector};

/// Time between camera frames that the detector reads.
pub(super) const PRESENCE_FRAME_INTERVAL: Duration = Duration::from_secs(1);
/// Camera resolution that the format choice tries to match.
const PREFERRED_CAMERA_WIDTH: u32 = 640;
const PREFERRED_CAMERA_HEIGHT: u32 = 480;
/// Width of the camera preview on the Advanced page, in pixels.
const PRESENCE_PREVIEW_WIDTH: u32 = 240;

/// Camera preview for the Advanced page. The worker fills it only while the
/// page is open. The frame stays in memory and is replaced by the next one.
#[derive(Debug, Default)]
pub(crate) struct PresencePreview {
    wanted: AtomicBool,
    frame: Mutex<Option<RgbImage>>,
}

impl PresencePreview {
    /// Starts or stops the camera preview.
    pub(crate) fn set_preview_wanted(&self, wanted: bool) {
        self.wanted.store(wanted, Ordering::Relaxed);
        if !wanted {
            self.take_preview_frame();
        }
    }

    /// Takes the newest preview frame, if the worker stored one.
    pub(crate) fn take_preview_frame(&self) -> Option<RgbImage> {
        self.frame
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
    }

    /// Stores a small copy of the frame while the preview is open.
    fn offer_preview_frame(&self, frame: &RgbImage) {
        if !self.wanted.load(Ordering::Relaxed) || frame.width() == 0 {
            return;
        }
        let height = (u64::from(frame.height()) * u64::from(PRESENCE_PREVIEW_WIDTH)
            / u64::from(frame.width()))
        .max(1) as u32;
        let small =
            image::imageops::resize(frame, PRESENCE_PREVIEW_WIDTH, height, FilterType::Triangle);
        *self
            .frame
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(small);
    }
}

/// Message from the camera worker to the presence controller.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PresenceSignal {
    /// The operating system shows the camera permission prompt.
    #[cfg_attr(
        not(target_os = "macos"),
        expect(
            dead_code,
            reason = "only macOS asks for camera access before the camera opens"
        )
    )]
    WaitingForPermission,
    /// The camera streams frames.
    CameraReady { name: String },
    /// The detector checked one frame. `score` is the person score in percent.
    FrameChecked { person: bool, score: u8 },
    /// Detection stopped. The controller retries later.
    Failed(PresenceFailure),
}

/// Reason that presence detection cannot run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PresenceFailure {
    /// The user or the operating system denied camera access.
    PermissionDenied,
    /// No camera is connected.
    NoCamera,
    /// The camera that the user chose is not connected.
    CameraMissing,
    /// The camera could not open, or it stopped sending frames.
    CameraError(String),
    /// The person detector could not run.
    DetectorError(String),
}

impl PresenceFailure {
    /// Text for the Advanced page of the Settings menu.
    pub(crate) fn presence_failure_text(&self) -> String {
        match self {
            Self::PermissionDenied => CAMERA_DENIED_TEXT.into(),
            Self::NoCamera => "No camera found.".into(),
            Self::CameraMissing => "The selected camera is not connected.".into(),
            Self::CameraError(error) => format!("Camera unavailable: {error}."),
            Self::DetectorError(error) => format!("Person detection unavailable: {error}."),
        }
    }
}

#[cfg(target_os = "macos")]
const CAMERA_DENIED_TEXT: &str =
    "Camera access denied. Allow it in System Settings > Privacy & Security > Camera.";
#[cfg(target_os = "windows")]
const CAMERA_DENIED_TEXT: &str =
    "Camera access denied. Allow desktop apps in Settings > Privacy & security > Camera.";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const CAMERA_DENIED_TEXT: &str = "Camera access denied. Check the camera device permissions.";

/// Camera that the user can choose on the Sleep page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PresenceCameraChoice {
    /// Saved camera ID. It stays the same while the camera is connected.
    pub(crate) id: String,
    /// Camera name from the operating system.
    pub(crate) name: String,
    index: CameraIndex,
}

fn presence_camera_backend() -> Result<ApiBackend, PresenceFailure> {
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
fn select_presence_camera(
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
fn presence_camera_choice(info: &CameraInfo) -> Option<PresenceCameraChoice> {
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
fn presence_camera_choice(info: &CameraInfo) -> Option<PresenceCameraChoice> {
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
fn v4l_primary_node(sysfs_index: Option<&str>) -> bool {
    sysfs_index.is_none_or(|index| index.trim() == "0")
}

/// Source of camera frames for the detection loop.
pub(super) trait PresenceFrameSource {
    /// Reads the next frame as RGB pixels.
    fn read_presence_frame(&mut self) -> Result<RgbImage, PresenceFailure>;
}

/// Why the worker ends.
enum WorkerExit {
    /// The controller dropped its channels.
    Stopped,
    Failed(PresenceFailure),
}

impl From<PresenceFailure> for WorkerExit {
    fn from(failure: PresenceFailure) -> Self {
        Self::Failed(failure)
    }
}

/// Returns true after the controller drops the stop sender.
fn presence_stopped(stop: &Receiver<()>) -> bool {
    matches!(stop.try_recv(), Err(TryRecvError::Disconnected))
}

/// Reads, checks, and drops one frame per interval until a stop or a failure.
///
/// `send` returns false when the controller no longer listens.
pub(super) fn run_presence_loop(
    source: &mut impl PresenceFrameSource,
    detector: &PersonDetector,
    preview: &PresencePreview,
    stop: &Receiver<()>,
    interval: Duration,
    send: &mut impl FnMut(PresenceSignal) -> bool,
) {
    loop {
        let checked = source.read_presence_frame().and_then(|frame| {
            preview.offer_preview_frame(&frame);
            detector
                .person_score(&frame)
                .map_err(PresenceFailure::DetectorError)
        });
        let signal = match checked {
            Ok(score) => PresenceSignal::FrameChecked {
                person: score >= PERSON_SCORE_THRESHOLD,
                score: (score.clamp(0.0, 1.0) * 100.0).round() as u8,
            },
            Err(failure) => {
                send(PresenceSignal::Failed(failure));
                return;
            }
        };
        if !send(signal) {
            return;
        }
        match stop.recv_timeout(interval) {
            Err(RecvTimeoutError::Timeout) => {}
            Ok(()) | Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

/// Opens the saved camera, or the first camera, and reports presence until
/// the controller stops.
///
/// Drop the `stop` sender to end the worker. The worker also ends when the
/// signal receiver is dropped.
pub(super) fn run_presence_camera(
    stop: Receiver<()>,
    signals: async_channel::Sender<PresenceSignal>,
    camera: Option<String>,
    preview: &PresencePreview,
) {
    #[cfg(target_os = "windows")]
    init_presence_com_thread();
    let mut send = |signal| signals.send_blocking(signal).is_ok();
    let result = request_camera_permission(&stop, &mut send).and_then(|()| {
        // Load the detector first, so a detector failure never turns on the camera.
        let detector =
            PersonDetector::new_person_detector().map_err(PresenceFailure::DetectorError)?;
        // Detection can stop while the model loads. Do not open the camera then.
        if presence_stopped(&stop) {
            return Err(WorkerExit::Stopped);
        }
        let choice = select_presence_camera(list_presence_cameras()?, camera.as_deref())?;
        // Detection can also stop while the camera list loads.
        if presence_stopped(&stop) {
            return Err(WorkerExit::Stopped);
        }
        let (mut camera, name) = open_presence_camera(choice, &stop)?;
        if presence_stopped(&stop) || !send(PresenceSignal::CameraReady { name }) {
            return Err(WorkerExit::Stopped);
        }
        run_presence_loop(
            &mut camera,
            &detector,
            preview,
            &stop,
            PRESENCE_FRAME_INTERVAL,
            &mut send,
        );
        if let Err(error) = camera.stop_stream() {
            log::debug!("could not stop the presence camera: {error}");
        }
        Ok(())
    });
    if let Err(WorkerExit::Failed(failure)) = result {
        log::warn!("presence detection stopped: {failure:?}");
        send(PresenceSignal::Failed(failure));
    }
}

/// Asks for camera access on macOS. Other platforms check access when the
/// camera opens.
#[cfg(target_os = "macos")]
fn request_camera_permission(
    stop: &Receiver<()>,
    send: &mut impl FnMut(PresenceSignal) -> bool,
) -> Result<(), WorkerExit> {
    if nokhwa::nokhwa_check() {
        return Ok(());
    }
    if !send(PresenceSignal::WaitingForPermission) {
        return Err(WorkerExit::Stopped);
    }
    let (granted_sender, granted) = std::sync::mpsc::channel();
    nokhwa::nokhwa_initialize(move |allowed| {
        if granted_sender.send(allowed).is_err() {
            log::debug!("camera permission answer arrived after presence detection stopped");
        }
    });
    loop {
        match granted.recv_timeout(Duration::from_millis(200)) {
            Ok(true) => return Ok(()),
            Ok(false) | Err(RecvTimeoutError::Disconnected) => {
                return Err(PresenceFailure::PermissionDenied.into());
            }
            Err(RecvTimeoutError::Timeout) if presence_stopped(stop) => {
                return Err(WorkerExit::Stopped);
            }
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn request_camera_permission(
    _: &Receiver<()>,
    _: &mut impl FnMut(PresenceSignal) -> bool,
) -> Result<(), WorkerExit> {
    Ok(())
}

/// Queued frames to skip before each check, so the detector sees a new frame.
///
/// Linux V4L2 streams queue four buffers. At one check each second, the oldest
/// queued frame is seconds old. On macOS, nokhwa returns the oldest queued
/// frame and drops the rest, so one skipped read is enough. The Windows source
/// reader returns the next frame.
#[cfg(target_os = "linux")]
const STALE_CAMERA_FRAMES: usize = 4;
#[cfg(target_os = "macos")]
const STALE_CAMERA_FRAMES: usize = 1;
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
const STALE_CAMERA_FRAMES: usize = 0;

#[cfg(not(target_os = "linux"))]
impl PresenceFrameSource for Camera {
    fn read_presence_frame(&mut self) -> Result<RgbImage, PresenceFailure> {
        let mut capture = || {
            self.frame()
                .map_err(|error| classify_camera_error(&error, "the camera stopped sending frames"))
        };
        for _ in 0..STALE_CAMERA_FRAMES {
            capture()?;
        }
        decode_presence_frame(&capture()?).map_err(PresenceFailure::CameraError)
    }
}

/// Open camera that the worker reads frames from.
#[cfg(target_os = "linux")]
type PresenceCamera = LinuxPresenceStream;
#[cfg(not(target_os = "linux"))]
type PresenceCamera = Camera;

/// Opens the chosen camera. Stops before the stream starts when detection stopped.
fn open_presence_camera(
    choice: PresenceCameraChoice,
    stop: &Receiver<()>,
) -> Result<(PresenceCamera, String), WorkerExit> {
    let backend = presence_camera_backend()?;
    #[cfg(debug_assertions)]
    if choice.id.starts_with("fixture-camera-") {
        return Err(PresenceFailure::CameraError("fixture cameras do not open".into()).into());
    }
    // macOS lists both ends of each frame rate range but opens only the top
    // end, so the first listed format can fail. The highest rate always opens.
    let any_format =
        RequestedFormat::new::<RgbFormat>(RequestedFormatType::AbsoluteHighestFrameRate);
    let mut camera = Camera::with_backend(choice.index.clone(), any_format, backend)
        .map_err(|error| classify_camera_error(&error, "could not open the camera"))?;
    // The camera opens by index. If the chosen camera disconnected after the
    // list, another camera can have its index. Never watch another camera.
    if !opened_presence_camera_matches(camera.info(), &choice) {
        return Err(PresenceFailure::CameraMissing.into());
    }
    let opened = camera.camera_format();
    let listed = camera.compatible_camera_formats().unwrap_or_else(|error| {
        log::warn!("could not list camera formats: {error}");
        Vec::new()
    });
    log::debug!("camera formats: {listed:?}");
    // Try formats near 640 × 480 first. Stop at the open format: later
    // candidates are farther from that size.
    for format in presence_camera_format_candidates(listed, opened) {
        if format == opened {
            break;
        }
        let exact = RequestedFormat::new::<RgbFormat>(RequestedFormatType::Exact(format));
        match camera.set_camera_requset(exact) {
            Ok(_) => break,
            Err(error) => log::debug!("camera format {format} refused: {error}"),
        }
    }
    if presence_stopped(stop) {
        return Err(WorkerExit::Stopped);
    }
    log::info!(
        "camera sleep opened {} at {}",
        choice.name,
        camera.camera_format()
    );
    #[cfg(target_os = "linux")]
    let camera = LinuxPresenceStream::open_linux_presence_stream(camera, &choice.index)?;
    #[cfg(not(target_os = "linux"))]
    camera
        .open_stream()
        .map_err(|error| classify_camera_error(&error, "could not start the camera"))?;
    Ok((camera, choice.name))
}

/// Longest wait for one Linux camera frame.
///
/// Shorter than the controller's stop grace, so a camera that stops sending
/// frames closes before the controller calls the worker stuck.
#[cfg(target_os = "linux")]
const LINUX_CAMERA_FRAME_TIMEOUT: Duration = Duration::from_secs(3);

/// Linux camera stream with a bounded wait for each frame.
///
/// nokhwa's V4L2 stream waits for a frame without a deadline. A camera that
/// stops sending frames but stays connected would then keep the worker and
/// the camera open after detection turns off. This stream reads the camera
/// that nokhwa opened and configured, but gives up after
/// [`LINUX_CAMERA_FRAME_TIMEOUT`].
#[cfg(target_os = "linux")]
pub(super) struct LinuxPresenceStream {
    // Declared first, so the stream stops before the device handle closes.
    stream: v4l::io::mmap::Stream<'static>,
    resolution: nokhwa::utils::Resolution,
    format: FrameFormat,
    /// Holds the device that nokhwa opened and configured.
    _camera: Camera,
}

#[cfg(target_os = "linux")]
impl LinuxPresenceStream {
    fn open_linux_presence_stream(
        camera: Camera,
        index: &CameraIndex,
    ) -> Result<Self, PresenceFailure> {
        use v4l::{buffer::Type, video::Capture};

        let start_error = |error: std::io::Error| {
            classify_camera_error(
                &NokhwaError::OpenStreamError(error.to_string()),
                "could not start the camera",
            )
        };
        let number = index
            .as_index()
            .map_err(|error| classify_camera_error(&error, "could not start the camera"))?;
        let number = usize::try_from(number)
            .map_err(|_| PresenceFailure::CameraError("the camera number is too large".into()))?;
        let device = v4l::Device::new(number).map_err(start_error)?;
        let active = device.format().map_err(start_error)?;
        let format = linux_frame_format(&active.fourcc.repr).ok_or_else(|| {
            PresenceFailure::CameraError(format!(
                "the camera uses an unsupported format ({})",
                active.fourcc
            ))
        })?;
        let mut stream = v4l::io::mmap::Stream::with_buffers(&device, Type::VideoCapture, 4)
            .map_err(start_error)?;
        stream.set_timeout(LINUX_CAMERA_FRAME_TIMEOUT);
        Ok(Self {
            stream,
            resolution: nokhwa::utils::Resolution::new(active.width, active.height),
            format,
            _camera: camera,
        })
    }

    fn read_linux_frame(&mut self) -> Result<Buffer, PresenceFailure> {
        use v4l::io::traits::CaptureStream;

        let (data, meta) = self.stream.next().map_err(|error| {
            if error.kind() == std::io::ErrorKind::TimedOut {
                PresenceFailure::CameraError("the camera stopped sending frames".into())
            } else {
                classify_camera_error(
                    &NokhwaError::ReadFrameError(error.to_string()),
                    "the camera stopped sending frames",
                )
            }
        })?;
        let used = usize::try_from(meta.bytesused)
            .ok()
            .filter(|&used| used > 0 && used <= data.len())
            .unwrap_or(data.len());
        Ok(Buffer::new(self.resolution, &data[..used], self.format))
    }

    /// Stops the stream. Dropping the stream also stops it.
    fn stop_stream(self) -> Result<(), String> {
        drop(self);
        Ok(())
    }
}

#[cfg(target_os = "linux")]
impl PresenceFrameSource for LinuxPresenceStream {
    fn read_presence_frame(&mut self) -> Result<RgbImage, PresenceFailure> {
        for _ in 0..STALE_CAMERA_FRAMES {
            self.read_linux_frame()?;
        }
        decode_presence_frame(&self.read_linux_frame()?).map_err(PresenceFailure::CameraError)
    }
}

/// Maps a V4L2 pixel format to the frame format that nokhwa decodes.
#[cfg(target_os = "linux")]
fn linux_frame_format(fourcc: &[u8; 4]) -> Option<FrameFormat> {
    match fourcc {
        b"YUYV" => Some(FrameFormat::YUYV),
        b"MJPG" => Some(FrameFormat::MJPEG),
        b"GREY" | b"GRAY" => Some(FrameFormat::GRAY),
        b"RGB3" => Some(FrameFormat::RAWRGB),
        b"BGR3" => Some(FrameFormat::RAWBGR),
        b"NV12" => Some(FrameFormat::NV12),
        _ => None,
    }
}

/// True when the opened camera is the camera that the list chose.
///
/// The ID and the name must both match, so a different camera at the same
/// index never passes.
fn opened_presence_camera_matches(opened: &CameraInfo, choice: &PresenceCameraChoice) -> bool {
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
fn init_presence_com_thread() {
    use windows::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx,
    };
    // SAFETY: no reserved pointer. The thread ends after its camera work.
    let result = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
    if let Err(error) = result.ok() {
        log::debug!("camera thread keeps its COM mode: {error}");
    }
}

/// Common camera sizes to try on macOS, where nokhwa lists formats wrongly.
#[cfg(target_os = "macos")]
const MACOS_PRESENCE_CAMERA_SIZES: [(u32, u32); 3] = [(640, 480), (960, 540), (1280, 720)];

/// Formats to try, best first: near 640 × 480, then by decoder cost.
///
/// The open format is a candidate too. A small format keeps camera copies
/// and decoding light. On macOS, nokhwa lists the wrong formats, so the list
/// also has common sizes at the open format's type and frame rate.
fn presence_camera_format_candidates(
    mut formats: Vec<CameraFormat>,
    opened: CameraFormat,
) -> Vec<CameraFormat> {
    formats.push(opened);
    #[cfg(target_os = "macos")]
    formats.extend(MACOS_PRESENCE_CAMERA_SIZES.map(|(width, height)| {
        CameraFormat::new(
            nokhwa::utils::Resolution::new(width, height),
            opened.format(),
            opened.frame_rate(),
        )
    }));
    rank_presence_camera_formats(&mut formats);
    formats.dedup();
    formats
}

/// Sorts formats that the decoder reads by closeness to 640 × 480.
///
/// Each format comes first at its highest frame rate. macOS lists both ends
/// of a frame rate range, and only the top end opens.
fn rank_presence_camera_formats(formats: &mut Vec<CameraFormat>) {
    let format_rank = |format: FrameFormat| match format {
        FrameFormat::MJPEG => 0,
        FrameFormat::YUYV => 1,
        FrameFormat::NV12 => 2,
        FrameFormat::RAWRGB | FrameFormat::RAWBGR => 3,
        FrameFormat::GRAY => 4,
    };
    formats.retain(|format| format.frame_rate() > 0);
    formats.sort_by_key(|format| {
        let width = i64::from(format.width()) - i64::from(PREFERRED_CAMERA_WIDTH);
        let height = i64::from(format.height()) - i64::from(PREFERRED_CAMERA_HEIGHT);
        (
            width * width + height * height,
            format_rank(format.format()),
            std::cmp::Reverse(format.frame_rate()),
        )
    });
}

/// Converts one camera buffer to RGB pixels in memory.
fn decode_presence_frame(buffer: &Buffer) -> Result<RgbImage, String> {
    if buffer.source_frame_format() == FrameFormat::MJPEG {
        image::load_from_memory_with_format(buffer.buffer(), ImageFormat::Jpeg)
            .map(|image| image.to_rgb8())
            .map_err(|error| format!("could not decode a camera frame: {error}"))
    } else {
        buffer
            .decode_image::<RgbFormat>()
            .map_err(|error| format!("could not decode a camera frame: {error}"))
    }
}

/// Separates denied camera access from other camera errors.
fn classify_camera_error(error: &NokhwaError, action: &str) -> PresenceFailure {
    let text = error.to_string();
    let lowercase = text.to_lowercase();
    let denied = [
        "permission denied",
        "access is denied",
        "access denied",
        "0x80070005",
        "not authorized",
        "notauthorized",
    ];
    if denied.iter().any(|needle| lowercase.contains(needle)) {
        PresenceFailure::PermissionDenied
    } else {
        PresenceFailure::CameraError(format!("{action}: {text}"))
    }
}

#[cfg(test)]
mod tests {
    use std::{collections::VecDeque, sync::mpsc};

    use nokhwa::utils::Resolution;

    use super::*;

    struct FixtureCamera(VecDeque<Result<RgbImage, PresenceFailure>>);

    impl PresenceFrameSource for FixtureCamera {
        fn read_presence_frame(&mut self) -> Result<RgbImage, PresenceFailure> {
            self.0.pop_front().unwrap_or_else(|| {
                Err(PresenceFailure::CameraError(
                    "the camera stopped sending frames".into(),
                ))
            })
        }
    }

    fn fixture_frame(bytes: &[u8]) -> RgbImage {
        image::load_from_memory(bytes).unwrap().to_rgb8()
    }

    #[test]
    fn fixture_frames_report_presence_until_the_camera_disconnects() {
        let person = fixture_frame(include_bytes!("presence_fixtures/person-silhouette.jpg"));
        let empty = fixture_frame(include_bytes!("presence_fixtures/empty-room.jpg"));
        let mut camera = FixtureCamera(VecDeque::from([
            Ok(person.clone()),
            Ok(empty.clone()),
            Ok(person),
        ]));
        let detector = PersonDetector::new_person_detector().unwrap();
        let preview = PresencePreview::default();
        preview.set_preview_wanted(true);
        let (_stop_sender, stop) = mpsc::channel();
        let mut signals = Vec::new();
        run_presence_loop(
            &mut camera,
            &detector,
            &preview,
            &stop,
            Duration::ZERO,
            &mut |signal| {
                signals.push(signal);
                true
            },
        );
        let people: Vec<_> = signals
            .iter()
            .filter_map(|signal| match signal {
                PresenceSignal::FrameChecked { person, score } => {
                    assert_eq!(*person, *score >= 50, "score {score}");
                    Some(*person)
                }
                _ => None,
            })
            .collect();
        assert_eq!(people, [true, false, true]);
        assert_eq!(
            signals.last(),
            Some(&PresenceSignal::Failed(PresenceFailure::CameraError(
                "the camera stopped sending frames".into()
            )))
        );
        // The preview keeps the newest frame at the preview width.
        let frame = preview.take_preview_frame().unwrap();
        assert_eq!(frame.width(), PRESENCE_PREVIEW_WIDTH);
        assert!(preview.take_preview_frame().is_none());
    }

    #[test]
    fn dropped_stop_sender_ends_the_loop_after_one_frame() {
        let mut camera = FixtureCamera(VecDeque::from([
            Ok(RgbImage::new(64, 48)),
            Ok(RgbImage::new(64, 48)),
        ]));
        let detector = PersonDetector::new_person_detector().unwrap();
        let preview = PresencePreview::default();
        let (stop_sender, stop) = mpsc::channel::<()>();
        drop(stop_sender);
        let mut signals = Vec::new();
        run_presence_loop(
            &mut camera,
            &detector,
            &preview,
            &stop,
            Duration::from_secs(60),
            &mut |signal| {
                signals.push(signal);
                true
            },
        );
        assert_eq!(
            signals,
            [PresenceSignal::FrameChecked {
                person: false,
                score: 0
            }]
        );
        // The preview stays empty while the Advanced page is closed.
        assert!(preview.take_preview_frame().is_none());
    }

    #[test]
    fn closed_controller_ends_the_loop() {
        let mut camera = FixtureCamera(VecDeque::from([Ok(RgbImage::new(64, 48))]));
        let detector = PersonDetector::new_person_detector().unwrap();
        let (_stop_sender, stop) = mpsc::channel();
        let mut sent = 0;
        let preview = PresencePreview::default();
        run_presence_loop(
            &mut camera,
            &detector,
            &preview,
            &stop,
            Duration::ZERO,
            &mut |_| {
                sent += 1;
                false
            },
        );
        assert_eq!(sent, 1);
    }

    #[test]
    fn camera_errors_separate_denied_access() {
        let denied = [
            NokhwaError::OpenDeviceError("0".into(), "Permission denied (os error 13)".into()),
            NokhwaError::OpenDeviceError("0".into(), "Access is denied. (0x80070005)".into()),
            NokhwaError::GeneralError("AVAuthorizationStatusNotAuthorized".into()),
        ];
        for error in &denied {
            assert_eq!(
                classify_camera_error(error, "could not open the camera"),
                PresenceFailure::PermissionDenied
            );
        }
        let busy = NokhwaError::OpenStreamError("Device or resource busy".into());
        assert_eq!(
            classify_camera_error(&busy, "could not start the camera"),
            PresenceFailure::CameraError(
                "could not start the camera: Could not open device stream: Device or resource busy"
                    .into()
            )
        );
    }

    #[test]
    fn camera_format_prefers_a_small_compressed_stream() {
        let format =
            |width, height, kind, fps| CameraFormat::new(Resolution::new(width, height), kind, fps);
        let formats = [
            format(1920, 1080, FrameFormat::MJPEG, 30),
            format(640, 480, FrameFormat::YUYV, 30),
            format(640, 480, FrameFormat::MJPEG, 30),
            format(640, 480, FrameFormat::MJPEG, 15),
            format(320, 240, FrameFormat::MJPEG, 30),
        ];
        // macOS lists 15 and 30 for a 15–30 range. Only 30 opens.
        let mut ranked = formats.to_vec();
        rank_presence_camera_formats(&mut ranked);
        assert_eq!(
            ranked.first(),
            Some(&format(640, 480, FrameFormat::MJPEG, 30))
        );
        assert_eq!(
            ranked.last(),
            Some(&format(1920, 1080, FrameFormat::MJPEG, 30))
        );
        let mut empty = Vec::new();
        rank_presence_camera_formats(&mut empty);
        assert!(empty.is_empty());
        // The open format stays a candidate, after the smaller formats.
        let opened = format(1920, 1080, FrameFormat::MJPEG, 30);
        let candidates = presence_camera_format_candidates(vec![formats[0]], opened);
        assert!(candidates.contains(&opened));
        assert_eq!(
            candidates
                .iter()
                .filter(|&&format| format == opened)
                .count(),
            1
        );
    }

    #[test]
    fn opened_camera_must_be_the_chosen_camera() {
        let chosen = CameraInfo::new("Camera", "test", "camera-a", CameraIndex::Index(99));
        let choice = presence_camera_choice(&chosen).unwrap();
        assert!(opened_presence_camera_matches(&chosen, &choice));
        // Another camera took the index after the chosen one disconnected.
        let other = CameraInfo::new("Camera", "test", "camera-b", CameraIndex::Index(98));
        assert!(!opened_presence_camera_matches(&other, &choice));
        // Another camera at the same index, with the same reusable ID.
        let same_node = CameraInfo::new("Other camera", "test", "camera-a", CameraIndex::Index(99));
        assert!(!opened_presence_camera_matches(&same_node, &choice));
    }

    fn camera_choice(id: &str) -> PresenceCameraChoice {
        PresenceCameraChoice {
            id: id.into(),
            name: format!("Camera {id}"),
            index: CameraIndex::Index(0),
        }
    }

    #[test]
    fn camera_selection_uses_the_saved_camera_or_the_first_camera() {
        let cameras = || vec![camera_choice("front"), camera_choice("usb")];
        for (saved, expected) in [
            (None, Ok(camera_choice("front"))),
            (Some("usb"), Ok(camera_choice("usb"))),
            // A disconnected camera never falls back to another camera.
            (Some("gone"), Err(PresenceFailure::CameraMissing)),
        ] {
            assert_eq!(select_presence_camera(cameras(), saved), expected);
        }
        for saved in [Some("usb"), None] {
            assert_eq!(
                select_presence_camera(Vec::new(), saved),
                Err(PresenceFailure::NoCamera)
            );
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_lists_only_the_first_node_of_each_device() {
        assert!(v4l_primary_node(Some("0\n")));
        assert!(v4l_primary_node(None));
        assert!(!v4l_primary_node(Some("1\n")));
    }

    #[test]
    fn failure_text_names_the_problem() {
        assert_eq!(
            PresenceFailure::NoCamera.presence_failure_text(),
            "No camera found."
        );
        assert!(
            PresenceFailure::PermissionDenied
                .presence_failure_text()
                .starts_with("Camera access denied.")
        );
    }
}
