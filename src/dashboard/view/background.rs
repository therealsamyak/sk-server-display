//! Wallpaper loading and preview for the status window.

use std::{collections::HashMap, path::PathBuf, sync::Arc};

use gpui::{
    AppContext as _, ClickEvent, Context, Entity, IntoElement, RenderImage, Size, Subscription,
    Task, Window, div, prelude::*,
};

use super::{
    QuitStatusDisplay, StatusView, ToggleFullscreen,
    layout::{SCREEN_PADDING, side_area_width},
    slideshow_swipe::mouse_click_exceeded_slop,
};
use crate::config::{ImportedWallpaper, StatusConfig};
use crate::dashboard::theme::{StatusLayout, StatusTheme};
use crate::platform::set_app_icon_hidden;
use crate::wallpaper::{
    PLAIN_STATUS_STYLE, StatusPicker, StatusPickerEvent, StatusStyle, StyleArrangement,
    WallpaperId, load_status_wallpaper, wallpaper_decode_target,
};

pub(super) struct StatusWallpaper {
    pub(super) shown: WallpaperId,
    pub(super) style: StatusStyle,
    pub(super) image: Option<Arc<RenderImage>>,
    requested: Option<(WallpaperId, Size<u32>)>,
    ready: Option<WallpaperFrame>,
    task: Option<Task<()>>,
    slideshow: Option<SlideshowImages>,
}

struct SlideshowImages {
    target: Size<u32>,
    paths: HashMap<WallpaperId, PathBuf>,
    images: HashMap<WallpaperId, Arc<RenderImage>>,
    _loader: Task<()>,
}

pub(super) struct PickerSession {
    pub(super) view: Entity<StatusPicker>,
    original_style: WallpaperId,
    _events: Subscription,
}

struct WallpaperFrame {
    id: WallpaperId,
    style: StatusStyle,
    image: Option<Arc<RenderImage>>,
}

pub(super) struct WallpaperPreview {
    id: WallpaperId,
    draft: Option<ImportedWallpaper>,
    pub(super) title: String,
    /// The frame for the current preview request has been committed.
    pub(super) loaded: bool,
}

impl Default for StatusWallpaper {
    fn default() -> Self {
        Self {
            shown: WallpaperId::PLAIN,
            style: PLAIN_STATUS_STYLE,
            image: None,
            requested: None,
            ready: None,
            task: None,
            slideshow: None,
        }
    }
}

impl StatusWallpaper {
    /// A decoded slideshow image for the current window size.
    pub(super) fn warm_image(&self, id: WallpaperId, window: &Window) -> Option<Arc<RenderImage>> {
        let slideshow = self.slideshow.as_ref()?;
        if slideshow.target
            != wallpaper_decode_target(window.viewport_size(), window.scale_factor())
        {
            return None;
        }
        slideshow.images.get(&id).cloned()
    }
}

impl StatusView {
    /// Request fresh wallpaper images after the presets or wallpaper settings change.
    pub(super) fn reload_wallpapers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(picker) = &mut self.picker {
            picker.original_style = self.carousel.read(cx).current;
        }
        self.wallpaper.requested = None;
        self.wallpaper.ready = None;
        self.wallpaper.task = None;
        self.warm_slideshow(window, cx);
    }

    /// Show an edit of the configuration file in the open picker.
    pub(super) fn show_config_in_picker(
        &self,
        old: &StatusConfig,
        wallpapers_changed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(picker) = &self.picker else { return };
        let carousel = self.carousel.read(cx);
        let config = carousel.config.clone();
        let wallpapers = wallpapers_changed.then(|| (carousel.current, carousel.presets.clone()));
        picker.view.update(cx, |picker, cx| {
            picker.show_changed_settings(old, &config, window, cx);
            if let Some((active, presets)) = wallpapers {
                picker.show_changed_wallpapers(active, presets, config.wallpapers, window, cx);
            }
        });
    }

    /// Wallpaper tap area behind each side column and window margin.
    pub(super) fn slideshow_side_hitbox(
        &self,
        layout: StatusLayout,
        forward: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let column_width = match self.wallpaper.style.arrangement {
            StyleArrangement::Band => 0.,
            StyleArrangement::Sides { left, right } => {
                side_area_width(layout, if forward { right } else { left })
            }
        };
        div()
            .id(if forward {
                "slideshow-next-edge"
            } else {
                "slideshow-previous-edge"
            })
            .absolute()
            .top_0()
            .bottom_0()
            .when(forward, |edge| edge.right_0())
            .when(!forward, |edge| edge.left_0())
            .w(layout.scale(SCREEN_PADDING + column_width))
            .on_click(cx.listener(move |view, event: &ClickEvent, _, cx| {
                if view.swipe_consumed || view.swipe_in_motion() || mouse_click_exceeded_slop(event)
                {
                    return;
                }
                view.carousel
                    .update(cx, |carousel, _| carousel.step_slideshow(forward));
                cx.notify();
            }))
    }

    /// Decode the active playlist in the background, starting with both neighbors.
    pub(super) fn warm_slideshow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.picker.is_some() || self.wallpaper.task.is_some() {
            return;
        }
        let carousel = self.carousel.read(cx);
        let target = wallpaper_decode_target(window.viewport_size(), window.scale_factor());
        let adjacent = || {
            (
                carousel.adjacent_slide(true),
                carousel.adjacent_slide(false),
            )
        };
        let all_neighbors = carousel.playing_all().then(adjacent);
        let transition =
            all_neighbors.map(|(next, previous)| [Some(carousel.current), next, previous]);
        // All can span the full preset gallery. Keep only the images used by the current transition.
        let entries = carousel
            .playing_playlist()
            .into_iter()
            .flat_map(|playlist| playlist.items)
            .filter(|&&id| transition.is_none_or(|neighbors| neighbors.contains(&Some(id))))
            .filter_map(|&id| Some((id, carousel.wallpaper_path(id)?)));
        if self.wallpaper.slideshow.as_ref().is_some_and(|cache| {
            cache.target == target
                && cache.paths.len() == entries.clone().count()
                && entries
                    .clone()
                    .all(|(id, path)| cache.paths.get(&id).map(PathBuf::as_path) == Some(path))
        }) {
            return;
        }
        let paths: HashMap<_, _> = entries.map(|(id, path)| (id, path.to_owned())).collect();
        let mut images = HashMap::new();
        if let Some(cache) = self.wallpaper.slideshow.take() {
            for (id, image) in cache.images {
                if cache.target == target && paths.get(&id) == cache.paths.get(&id) {
                    images.insert(id, image);
                } else if self
                    .wallpaper
                    .image
                    .as_ref()
                    .is_none_or(|shown| !Arc::ptr_eq(shown, &image))
                    && let Err(error) = window.drop_image(image)
                {
                    log::debug!("cannot release cached wallpaper: {error:#}");
                }
            }
        }
        if paths.is_empty() {
            return;
        }
        if self.wallpaper.ready.is_none()
            && let Some((id, size)) = self.wallpaper.requested
            && size == target
            && id == self.wallpaper.shown
            && paths.contains_key(&id)
            && let Some(image) = &self.wallpaper.image
        {
            images.entry(id).or_insert_with(|| image.clone());
        }

        let mut queue: Vec<_> = paths
            .iter()
            .filter(|(id, _)| !images.contains_key(id))
            .map(|(&id, path)| (id, path.clone()))
            .collect();
        let (next, previous) = all_neighbors.unwrap_or_else(adjacent);
        queue.sort_by_key(|(id, _)| (Some(*id) != next, Some(*id) != previous));
        let loader = cx.spawn(async move |view, cx| {
            for (id, path) in queue {
                let result = cx
                    .background_spawn(async move { load_status_wallpaper(&path, target) })
                    .await;
                if view
                    .update(cx, |view, cx| {
                        match result {
                            Ok(image) => {
                                if let Some(cache) = view.wallpaper.slideshow.as_mut() {
                                    cache.images.entry(id).or_insert(image);
                                }
                            }
                            Err(error) => {
                                if let Some(cache) = &mut view.wallpaper.slideshow {
                                    cache.paths.remove(&id);
                                }
                                log::warn!(
                                    "cannot preload wallpaper for {}: {error:#}",
                                    id.wallpaper_key()
                                );
                                view.carousel
                                    .update(cx, |carousel, _| carousel.skip_failed_wallpaper(id));
                            }
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        self.wallpaper.slideshow = Some(SlideshowImages {
            target,
            paths,
            images,
            _loader: loader,
        });
    }

    // Commit the image and the layout together. A ready image waits for the
    // current tap to end before it can move the cards.
    pub(super) fn update_wallpaper(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let carousel = self.carousel.read(cx);
        let id = self
            .preview
            .as_ref()
            .map(|preview| preview.id)
            .or_else(|| self.picker.as_ref().map(|picker| picker.original_style))
            .unwrap_or(carousel.current);
        let target = wallpaper_decode_target(window.viewport_size(), window.scale_factor());
        if self.wallpaper.requested != Some((id, target)) {
            self.wallpaper.requested = Some((id, target));
            if let Some(preview) = &mut self.preview {
                preview.loaded = false;
                self.preview_error = None;
            }
            self.wallpaper.task = None;
            self.wallpaper.ready = None;
            let draft = self
                .preview
                .as_ref()
                .and_then(|preview| preview.draft.as_ref());
            let style = draft.map_or_else(
                || carousel.wallpaper_style(id),
                ImportedWallpaper::wallpaper_style,
            );
            let path = if let Some(draft) = draft {
                Some(draft.path.as_path())
            } else if self.preview.is_some() {
                carousel.wallpaper_preview_path(id)
            } else {
                carousel.wallpaper_path(id)
            };
            let cached = self.wallpaper.slideshow.as_ref().and_then(|cache| {
                (draft.is_none()
                    && cache.target == target
                    && path == cache.paths.get(&id).map(PathBuf::as_path))
                .then(|| cache.images.get(&id).cloned())
                .flatten()
            });
            if let Some(image) = cached {
                self.wallpaper.ready = Some(WallpaperFrame {
                    id,
                    style,
                    image: Some(image),
                });
            } else if let Some(path) = path.map(ToOwned::to_owned) {
                let load = cx.background_spawn(async move { load_status_wallpaper(&path, target) });
                self.wallpaper.task = Some(cx.spawn(async move |this, cx| {
                    let result = load.await;
                    if let Err(error) = this.update(cx, |view, cx| {
                        view.wallpaper.task = None;
                        match result {
                            Ok(image) => {
                                view.wallpaper.ready = Some(WallpaperFrame {
                                    id,
                                    style,
                                    image: Some(image),
                                })
                            }
                            Err(error) => {
                                log::warn!(
                                    "cannot load wallpaper for {}: {error:#}",
                                    id.wallpaper_key()
                                );
                                if view.preview.is_some() {
                                    view.preview_error =
                                        Some("Could not read the image. Check the file path and choose a valid PNG or JPEG.".into());
                                } else {
                                    view.carousel.update(cx, |carousel, _| {
                                        carousel.skip_failed_wallpaper(id);
                                    });
                                    view.wallpaper.requested = None;
                                }
                            }
                        }
                        cx.notify();
                    }) {
                        log::debug!("status window closed before wallpaper loaded: {error:#}");
                    }
                }));
            } else if self.preview.is_some() && id != WallpaperId::PLAIN {
                self.preview_error = Some(
                    "Wallpaper unavailable. Check the file path and try the preview again.".into(),
                );
            } else {
                self.wallpaper.ready = Some(WallpaperFrame {
                    id,
                    style,
                    image: None,
                });
            }
        }
        if !self.pointer_pressed
            && !self.swipe_in_motion()
            && let Some(frame) = self.wallpaper.ready.take()
        {
            if let Some(preview) = &mut self.preview {
                preview.loaded = frame.id == preview.id;
            }
            if let Some(old) = std::mem::replace(&mut self.wallpaper.image, frame.image)
                && self
                    .wallpaper
                    .image
                    .as_ref()
                    .is_none_or(|shown| !Arc::ptr_eq(shown, &old))
                && self.wallpaper.slideshow.as_ref().is_none_or(|cache| {
                    !cache
                        .images
                        .get(&self.wallpaper.shown)
                        .is_some_and(|cached| Arc::ptr_eq(cached, &old))
                })
                && let Err(error) = window.drop_image(old)
            {
                log::debug!("cannot release previous wallpaper: {error:#}");
            }
            self.wallpaper.shown = frame.id;
            self.wallpaper.style = frame.style;
            for panel in &self.panels {
                panel.update(cx, |panel, cx| panel.set_panel_style(frame.style, cx));
            }
            for details in self.details.sessions() {
                details
                    .panel
                    .update(cx, |panel, cx| panel.set_panel_style(frame.style, cx));
            }
            if let Some(btop) = &self.btop {
                btop.view
                    .update(cx, |btop, cx| btop.set_btop_style(frame.style, cx));
            }
            if let Some(t3_code) = &self.t3_code {
                let theme = StatusTheme(frame.style.palette);
                t3_code
                    .view
                    .update(cx, |view, cx| view.set_t3_code_theme(theme, cx));
            }
        }
    }

    pub(super) fn open_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.details.collapse_all_feed_cards();
        self.incoming_panels = None;
        let carousel = self.carousel.read(cx);
        let active = self.wallpaper.shown;
        let presets = carousel.presets.clone();
        let config = carousel.config.clone();
        let presence = self.settings.presence.clone();
        let picker = cx.new(|cx| StatusPicker::new(active, presets, &config, presence, window, cx));
        let subscription = cx.subscribe_in(&picker, window, Self::handle_picker_event);
        self.picker = Some(PickerSession {
            view: picker,
            original_style: active,
            _events: subscription,
        });
        self.config_notice_changed(cx);
    }

    pub(super) fn reattach_picker_events(&mut self, window: &Window, cx: &mut Context<Self>) {
        if let Some(picker) = &mut self.picker {
            picker._events = cx.subscribe_in(&picker.view, window, Self::handle_picker_event);
        }
    }

    fn handle_picker_event(
        &mut self,
        picker: &Entity<StatusPicker>,
        event: &StatusPickerEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let result = match event {
            StatusPickerEvent::Browse => {
                if self.wallpaper_browse_pending(cx) {
                    return;
                }
                if self.settings.layer_fullscreen {
                    if let Some(form) = picker.read(cx).wallpaper_import_form_id() {
                        self.replace_wayland_window(
                            false,
                            Some((picker.downgrade(), form)),
                            window,
                            cx,
                        );
                    }
                } else {
                    picker.update(cx, |picker, cx| picker.prompt_wallpaper_file(cx));
                }
                return;
            }
            StatusPickerEvent::Preview { wallpaper, draft } => {
                let title = draft.as_ref().map_or_else(
                    || wallpaper.wallpaper_title(&self.carousel.read(cx).config.wallpapers.images),
                    |entry| entry.wallpaper_name().to_owned(),
                );
                self.preview = Some(WallpaperPreview {
                    id: *wallpaper,
                    draft: draft.clone(),
                    title,
                    loaded: false,
                });
                self.wallpaper.requested = None;
                self.preview_error = None;
                self.focus_handle.focus(window, cx);
                cx.notify();
                return;
            }
            StatusPickerEvent::ToggleFullscreen => {
                if self.wallpaper_browse_pending(cx) {
                    return;
                }
                let fullscreen = !self.status_is_fullscreen(window);
                let result = self.change_config(cx, |config| config.window.fullscreen = fullscreen);
                // The window changes for this run even if the save fails.
                self.toggle_fullscreen(&ToggleFullscreen, window, cx);
                result
            }
            StatusPickerEvent::Reload => {
                self.reload_app(cx);
                return;
            }
            StatusPickerEvent::Quit => {
                self.quit(&QuitStatusDisplay, window, cx);
                return;
            }
            StatusPickerEvent::Cancel => {
                self.close_picker(window, cx);
                return;
            }
            StatusPickerEvent::ChangeWallpapers(change) => {
                let result = self
                    .carousel
                    .update(cx, |carousel, _| carousel.change_wallpapers(change));
                if result.is_err() {
                    let saved = self.carousel.read(cx).config.wallpapers.clone();
                    picker.update(cx, |picker, cx| picker.show_saved_wallpapers(saved, cx));
                }
                result
            }
            StatusPickerEvent::ChangeCameraSleep(change) => {
                let (result, settings) = self.carousel.update(cx, |carousel, _| {
                    let result = carousel.change_camera_sleep(change);
                    (result, carousel.config.camera_sleep.clone())
                });
                self.settings.presence.update(cx, |presence, cx| {
                    presence.apply_presence_settings(settings, cx)
                });
                result
            }
            StatusPickerEvent::SaveAppIcon { hidden } => {
                let hidden = *hidden;
                let result = self.change_config(cx, |config| config.window.hide_app_icon = hidden);
                if result.is_ok() {
                    set_app_icon_hidden(hidden, self.status_is_fullscreen(window), window, cx);
                } else {
                    picker.update(cx, |picker, cx| picker.show_app_icon_hidden(!hidden, cx));
                }
                result
            }
            StatusPickerEvent::SaveReleaseCandidates { enabled } => {
                let enabled = *enabled;
                let result =
                    self.change_config(cx, |config| config.updates.release_candidates = enabled);
                if result.is_ok() {
                    let updates = self.carousel.read(cx).config.updates.clone();
                    self.settings.release_check.update(cx, |check, cx| {
                        check.apply_updates_config(updates, cx);
                    });
                } else {
                    picker.update(cx, |picker, cx| {
                        picker.show_release_candidates(!enabled, cx);
                    });
                }
                result
            }
            StatusPickerEvent::Play { choice, interval } => {
                let result = self.carousel.update(cx, |carousel, _| {
                    carousel.play_status_playlist(choice, *interval)
                });
                if result.is_ok() {
                    self.close_picker(window, cx);
                    return;
                }
                result
            }
        };
        picker.update(cx, |picker, cx| {
            picker.set_save_error(result.err().map(|error| format!("{error:#}")), cx)
        });
        cx.notify();
    }

    pub(super) fn close_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.preview = None;
        self.preview_error = None;
        self.picker = None;
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    pub(super) fn cancel_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.preview = None;
        self.wallpaper.requested = None;
        self.preview_error = None;
        if let Some(picker) = &self.picker {
            picker
                .view
                .update(cx, |picker, cx| picker.focus_status_picker(window, cx));
        }
        cx.notify();
    }

    pub(super) fn apply_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(preview) = &self.preview else { return };
        if !preview.loaded {
            return;
        }
        let id = preview.id;
        let draft = preview.draft.clone();
        match self.carousel.update(cx, |carousel, _| match draft {
            Some(draft) => carousel.apply_imported_wallpaper(draft),
            None => carousel.apply_saved_wallpaper(id),
        }) {
            Ok(()) => self.close_picker(window, cx),
            Err(error) => {
                self.preview_error = Some(format!("{error:#}"));
                cx.notify();
            }
        }
    }
}
