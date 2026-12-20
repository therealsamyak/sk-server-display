//! Portrait images for the phone dashboard, decoded at the size they are drawn.
//!
//! `img(path)` keeps a full-resolution copy of every file it shows, so a
//! gallery of 48 MP photos would hold over 1 GiB of pixels. Instead, decode
//! one image at a time on a background thread and scale it down first.

use super::Dashboard;
use crate::wallpaper_decode::load_status_wallpaper;
use gpui::{prelude::*, *};
use std::{collections::HashMap, path::PathBuf, sync::Arc};

#[derive(Default)]
pub(super) struct PortraitImages {
    /// `None` marks a portrait that could not be decoded.
    thumbnails: HashMap<PathBuf, Option<Arc<RenderImage>>>,
    loading_thumbnails: bool,
    background: Option<Background>,
    pending: Option<(PathBuf, Size<u32>, Task<()>)>,
}

struct Background {
    path: PathBuf,
    target: Size<u32>,
    image: Option<Arc<RenderImage>>,
}

impl PortraitImages {
    pub(super) fn thumbnail(&self, path: &PathBuf) -> Option<Arc<RenderImage>> {
        self.thumbnails.get(path).cloned().flatten()
    }

    /// The last decoded background. It stays up while the next one decodes.
    pub(super) fn background(&self) -> Option<Arc<RenderImage>> {
        self.background.as_ref()?.image.clone()
    }
}

impl Dashboard {
    /// Decodes gallery thumbnails one at a time until every portrait has one.
    pub(super) fn load_thumbnails(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.images.loading_thumbnails {
            return;
        }
        // The widest a gallery card gets, by its 112 px image height.
        let target = physical_size(window, size(px(128.), px(112.)));
        self.images.loading_thumbnails = true;
        cx.spawn(async move |this, cx| {
            while let Ok(Some(path)) = this.read_with(cx, |this, _| {
                let images = &this.images.thumbnails;
                let mut portraits = this.wallpapers.portraits.iter();
                portraits.find(|path| !images.contains_key(*path)).cloned()
            }) {
                let image = cx
                    .background_spawn({
                        let path = path.clone();
                        async move { load_status_wallpaper(&path, target).ok() }
                    })
                    .await;
                let stored = this.update(cx, |this, cx| {
                    this.images.thumbnails.insert(path, image);
                    cx.notify();
                });
                if stored.is_err() {
                    return;
                }
            }
            _ = this.update(cx, |this, _| this.images.loading_thumbnails = false);
        })
        .detach();
    }

    /// Starts decoding the current portrait when it or the window size changes.
    pub(super) fn update_background(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(path) = self.wallpapers.portraits.get(self.wallpapers.current) else {
            return;
        };
        let target = physical_size(window, window.viewport_size());
        let images = &self.images;
        let matches = |p: &PathBuf, t: Size<u32>| p == path && t == target;
        if images
            .background
            .as_ref()
            .is_some_and(|b| matches(&b.path, b.target))
            || images
                .pending
                .as_ref()
                .is_some_and(|(p, t, _)| matches(p, *t))
        {
            return;
        }
        let path = path.clone();
        let load = cx.background_spawn({
            let path = path.clone();
            async move { load_status_wallpaper(&path, target).ok() }
        });
        let task = cx.spawn_in(window, {
            let path = path.clone();
            async move |this, cx| {
                let image = load.await;
                _ = this.update_in(cx, |this, window, cx| {
                    this.images.pending = None;
                    let next = Background {
                        path,
                        target,
                        image,
                    };
                    let old = this.images.background.replace(next);
                    if let Some(old) = old.and_then(|old| old.image) {
                        // Free the GPU texture of the image it replaces.
                        _ = window.drop_image(old);
                    }
                    cx.notify();
                });
            }
        });
        self.images.pending = Some((path, target, task));
    }
}

fn physical_size(window: &Window, logical: Size<Pixels>) -> Size<u32> {
    let scale = window.scale_factor();
    Size::new(
        (f32::from(logical.width) * scale).ceil() as u32,
        (f32::from(logical.height) * scale).ceil() as u32,
    )
}
