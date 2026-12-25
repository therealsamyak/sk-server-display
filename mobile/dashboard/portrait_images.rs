//! Portrait images for the phone dashboard, decoded at the size they are drawn.
//!
//! `img(path)` keeps a full-resolution copy of every file it shows, so a
//! gallery of 48 MP photos would hold over 1 GiB of pixels. Instead, one
//! background queue decodes a single image at a time, the background first,
//! and crops and scales each image before GPUI uploads it.

use super::Dashboard;
use crate::{
    report_error,
    wallpaper_decode::{load_wallpaper_within, wallpaper_decode_target},
};
use gpui::{prelude::*, *};
use std::{collections::HashMap, path::PathBuf, sync::Arc};

/// Largest decoded source image: a 22 MP RGB photo. A progressive JPEG can
/// need as much again while it decodes, so one decode stays near 128 MiB.
const MOBILE_DECODE_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Default)]
pub(super) struct PortraitImages {
    /// `None` marks a portrait that could not be decoded.
    thumbnails: HashMap<PathBuf, Option<Arc<RenderImage>>>,
    background: Option<Decoded>,
    /// The background the screen shows now, at its physical size.
    wanted: Option<Request>,
    /// The thumbnail size while the gallery is open.
    thumbnail_target: Option<Size<u32>>,
    loading: bool,
}

#[derive(Clone, PartialEq)]
struct Request {
    path: PathBuf,
    target: Size<u32>,
}

struct Decoded {
    request: Request,
    image: Option<Arc<RenderImage>>,
}

enum Job {
    Background(Request),
    Thumbnail(Request),
}

impl PortraitImages {
    pub(super) fn thumbnail(&self, path: &PathBuf) -> Option<Arc<RenderImage>> {
        self.thumbnails.get(path).cloned().flatten()
    }

    /// The last decoded background. It stays up while the next one decodes.
    pub(super) fn background(&self) -> Option<Arc<RenderImage>> {
        self.background.as_ref()?.image.clone()
    }

    fn next_job(&self, portraits: &[PathBuf]) -> Option<Job> {
        if let Some(wanted) = &self.wanted
            && self.background.as_ref().map(|done| &done.request) != Some(wanted)
        {
            return Some(Job::Background(wanted.clone()));
        }
        let target = self.thumbnail_target?;
        let path = portraits
            .iter()
            .find(|path| !self.thumbnails.contains_key(*path))?;
        Some(Job::Thumbnail(Request {
            path: path.clone(),
            target,
        }))
    }

    fn store(&mut self, job: Job, image: Option<Arc<RenderImage>>, window: &mut Window) {
        match job {
            // A gallery closed during the decode no longer needs it.
            Job::Thumbnail(request) if self.thumbnail_target.is_some() => {
                self.thumbnails.insert(request.path, image);
            }
            Job::Thumbnail(_) => {}
            // A selection made during the decode supersedes this result.
            Job::Background(request) if self.wanted.as_ref() == Some(&request) => {
                let old = self.background.replace(Decoded { request, image });
                if let Some(old) = old.and_then(|old| old.image) {
                    // Free the GPU texture of the image it replaces.
                    _ = window.drop_image(old);
                }
            }
            Job::Background(_) => {}
        }
    }
}

impl Dashboard {
    /// The selected portrait at the window's current physical size.
    fn wanted_background(&self, window: &Window) -> Option<Request> {
        let path = self.wallpapers.portraits.get(self.wallpapers.current)?;
        Some(Request {
            path: path.clone(),
            target: wallpaper_decode_target(window.viewport_size(), window.scale_factor()),
        })
    }

    /// Records which images this frame needs and starts the decode queue.
    pub(super) fn request_portraits(
        &mut self,
        gallery: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.images.wanted = self.wanted_background(window);
        // The widest a gallery card gets, by its 112 px image height.
        self.images.thumbnail_target = gallery
            .then(|| wallpaper_decode_target(size(px(128.), px(112.)), window.scale_factor()));
        if !gallery {
            // Free the thumbnails and their GPU textures when the gallery closes.
            for image in self
                .images
                .thumbnails
                .drain()
                .filter_map(|(_, image)| image)
            {
                _ = window.drop_image(image);
            }
        }
        if self.images.loading || self.images.next_job(&self.wallpapers.portraits).is_none() {
            return;
        }
        self.images.loading = true;
        cx.spawn_in(window, async move |this, cx| {
            while let Ok(Some(job)) = this.read_with(cx, |this, _| {
                this.images.next_job(&this.wallpapers.portraits)
            }) {
                let Request { path, target } = match &job {
                    Job::Background(request) | Job::Thumbnail(request) => request.clone(),
                };
                let image = cx
                    .background_spawn(async move {
                        load_wallpaper_within(&path, target, MOBILE_DECODE_BYTES)
                            .inspect_err(|error| {
                                report_error(format_args!(
                                    "Cannot decode wallpaper {}: {error:#}",
                                    path.display()
                                ))
                            })
                            .ok()
                    })
                    .await;
                let stored = this.update_in(cx, |this, window, cx| {
                    // Compare with the live selection, not the one from the last frame.
                    this.images.wanted = this.wanted_background(window);
                    this.images.store(job, image, window);
                    cx.notify();
                });
                if stored.is_err() {
                    return;
                }
            }
            _ = this.update(cx, |this, _| this.images.loading = false);
        })
        .detach();
    }
}
