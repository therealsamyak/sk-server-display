//! Runs the camera worker while the settings, the active hours and the Advanced page need it.

use std::time::Duration;

use async_channel::Receiver;
use futures_lite::future::race;
use gpui::{BackgroundExecutor, Context};
use image::RgbImage;

use super::super::power::display_sleep_power_limit;
use super::camera::{CameraSignal, camera_error, list_presence_cameras, run_presence_camera};
use super::{CameraState, Event, StatusPresence};

const CAMERA_RETRY_DELAY: Duration = Duration::from_secs(30);
/// Longest wait for a camera frame. The display sleeps only on a checked frame, so a stalled
/// camera never reads as absence.
const FRAME_DEADLINE: Duration = Duration::from_secs(20);

/// Gives `None` after [`FRAME_DEADLINE`].
async fn next_camera_signal(
    signals: &Receiver<CameraSignal>,
    executor: &BackgroundExecutor,
) -> Option<CameraSignal> {
    let next = async {
        let signal = signals.recv().await;
        Some(signal.unwrap_or_else(|_| {
            let text = camera_error("the camera worker stopped").to_string();
            CameraSignal::Failed(text)
        }))
    };
    let deadline = async {
        executor.timer(FRAME_DEADLINE).await;
        None
    };
    race(next, deadline).await
}

impl StatusPresence {
    /// Lists the connected cameras again.
    pub(crate) fn refresh_presence_cameras(&mut self, cx: &mut Context<Self>) {
        // A short-lived thread, because Windows camera calls set up COM on their thread and
        // keep it until the thread ends.
        let (sender, list) = async_channel::bounded(1);
        std::thread::spawn(move || sender.send_blocking(list_presence_cameras()));
        self.camera_list = Some(cx.spawn(async move |presence, cx| {
            let cameras = list.recv().await.ok().and_then(Result::ok);
            let cameras = cameras.unwrap_or_default();
            presence
                .update(cx, |presence, cx| {
                    presence.cameras = cameras;
                    cx.notify();
                })
                .ok();
        }));
    }

    /// In active hours, the display stays on, and the camera runs only for the camera check
    /// on the Advanced page.
    pub(super) fn sync_session(&mut self, cx: &mut Context<Self>) {
        if self.display.quitting() {
            return;
        }
        let enabled = self.settings.enabled;
        let hours = self.settings.active_hours.filter(|_| enabled);
        let always_on = hours.is_some_and(|hours| hours.active_now());
        if std::mem::replace(&mut self.always_on, always_on) != always_on {
            let change = if always_on { "started" } else { "ended" };
            log::info!("active hours {change}");
            if always_on {
                self.display_event(Event::KeepOn, cx);
            }
            cx.notify();
        }
        let camera_needed = enabled && (!always_on || self.preview_open());
        if camera_needed && self.session.is_none() {
            self.start_session(cx);
        } else if !camera_needed && self.session.is_some() {
            self.stop_camera(CameraState::Off, cx);
        }
        // Without a camera, nothing else ends the hold of the active hours.
        if !enabled {
            self.display_event(Event::CameraStopped, cx);
        }
    }

    fn start_session(&mut self, cx: &mut Context<Self>) {
        self.session = Some(cx.spawn(async move |presence, cx| {
            while let Ok(signals) = presence.update(cx, Self::start_camera_worker) {
                loop {
                    let signal = next_camera_signal(&signals, cx.background_executor()).await;
                    let watching = presence
                        .update(cx, |presence, cx| presence.handle_camera_signal(signal, cx));
                    if !watching.unwrap_or(false) {
                        break;
                    }
                }
                drop(signals);
                cx.background_executor().timer(CAMERA_RETRY_DELAY).await;
            }
        }));
    }

    /// The worker ends when the returned receiver is dropped.
    fn start_camera_worker(&mut self, cx: &mut Context<Self>) -> Receiver<CameraSignal> {
        self.camera = CameraState::Starting;
        self.refresh_presence_cameras(cx);
        cx.notify();
        let (sender, signals) = async_channel::bounded(8);
        let camera = self.settings.camera.clone();
        let requests = self.requests.clone();
        let executor = cx.background_executor().clone();
        std::thread::spawn(move || {
            run_presence_camera(camera.as_deref(), &requests, &sender, &executor);
        });
        signals
    }

    /// Applies one worker signal, or `None` after [`FRAME_DEADLINE`]. Returns whether the
    /// camera still works.
    fn handle_camera_signal(
        &mut self,
        signal: Option<CameraSignal>,
        cx: &mut Context<Self>,
    ) -> bool {
        match signal {
            Some(CameraSignal::WaitingForPermission) => {
                self.camera = CameraState::WaitingForPermission;
            }
            Some(CameraSignal::Opened) => {
                self.camera = CameraState::Watching(None);
                self.display_event(Event::CameraOpened, cx);
            }
            Some(CameraSignal::Frame { check, preview }) => {
                log::debug!("camera sleep frame: {check:?}");
                self.camera = CameraState::Watching(Some(check));
                if let Some(preview) = preview.filter(|_| self.preview_open()) {
                    self.replace_preview(Some(&preview), cx);
                }
                self.check_absence(check.person, cx);
            }
            Some(CameraSignal::Failed(text)) => {
                self.stop_camera(CameraState::Unavailable(text), cx);
                return false;
            }
            None if matches!(self.camera, CameraState::Watching(_)) => {
                let text = camera_error("the camera stopped sending frames").to_string();
                self.stop_camera(CameraState::Unavailable(text), cx);
                return false;
            }
            None => {}
        }
        cx.notify();
        true
    }

    fn check_absence(&mut self, person: bool, cx: &mut Context<Self>) {
        // Active hours count as a person in view.
        let person = person || self.always_on;
        let left = self.display.time_until_sleep(self.started.elapsed());
        let limit = if person {
            None
        } else if left == Some(Duration::ZERO) {
            Self::display_sleep_limit(cx)
        } else if self.display.no_one_in_view() {
            display_sleep_power_limit()
        } else {
            None
        };
        let sleep_blocked = limit.is_some();
        if let Some(limit) = limit {
            log::info!("camera sleep skipped: {limit}");
            self.display_error = Some(limit);
        }
        let frame = Event::Frame {
            person,
            sleep_blocked,
        };
        self.display_event(frame, cx);
    }

    /// Outside active hours, the display then wakes, and normal idle rules apply.
    pub(super) fn stop_camera(&mut self, state: CameraState, cx: &mut Context<Self>) {
        if state == CameraState::Off {
            self.session = None;
            self.display_error = None;
        }
        self.camera = state;
        self.replace_preview(None, cx);
        if !self.always_on {
            self.display_event(Event::CameraStopped, cx);
        }
        cx.notify();
    }

    /// Shows a preview frame, and releases the one that it replaces.
    pub(super) fn replace_preview(&mut self, frame: Option<&RgbImage>, cx: &mut Context<Self>) {
        let image = frame.map(|frame| crate::render_image::from_rgb(frame, true));
        if let Some(old) = std::mem::replace(&mut self.preview_image, image) {
            cx.drop_image(old, None);
        }
    }
}
