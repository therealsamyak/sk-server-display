//! Settings above the dashboard, its wallpaper preview, and file dialogs.

use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

use gpui::{
    AnyElement, AppContext as _, AsyncApp, Context, Entity, EntityId, IntoElement, Subscription,
    WeakEntity, Window, div, prelude::*, rgb,
};

use super::{StatusView, layout::StatusControls};
use crate::{
    config::{ImportedWallpaper, StatusConfig},
    dashboard::{
        elements::centered_row,
        theme::{Scale, StatusTheme},
        window::{ConfigRead, StatusDisplayApp},
    },
    platform::set_app_icon_hidden,
    wallpaper::{StatusPicker, StatusPickerEvent, StatusStyle, WallpaperId},
};

/// Time for a new window to get the focus, so that its file dialog opens above it.
const DIALOG_FOCUS_TIMEOUT: Duration = Duration::from_secs(3);

pub(super) struct OpenSettings {
    pub(super) picker: Entity<StatusPicker>,
    /// A full-screen preview hides the picker.
    pub(super) preview: Option<WallpaperPreview>,
    _events: Subscription,
}

pub(super) struct WallpaperPreview {
    pub(super) id: WallpaperId,
    pub(super) style: StatusStyle,
    pub(super) path: Option<PathBuf>,
    /// An import or edit that is not in the configuration yet.
    draft: Option<ImportedWallpaper>,
    title: String,
    pub(super) state: PreviewState,
}

pub(super) enum PreviewState {
    Loading,
    Shown,
    /// The image cannot show.
    Failed(&'static str),
    /// The image shows, but the configuration could not take it.
    NotSaved(String),
}

impl StatusView {
    pub(super) fn preview(&self) -> Option<&WallpaperPreview> {
        self.settings.as_ref()?.preview.as_ref()
    }

    pub(super) fn preview_mut(&mut self) -> Option<&mut WallpaperPreview> {
        self.settings.as_mut()?.preview.as_mut()
    }

    pub(super) fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.page.expanded.clear();
        let carousel = self.parts.carousel.read(cx);
        let presets = carousel.presets.clone();
        let config = carousel.config.clone();
        let presence = self.parts.presence.clone();
        let shown = carousel.current;
        let picker = cx.new(|cx| StatusPicker::new(shown, presets, &config, presence, window, cx));
        self.settings = Some(OpenSettings {
            _events: cx.subscribe_in(&picker, window, Self::handle_picker_event),
            picker,
            preview: None,
        });
        self.config_notice_changed(cx);
    }

    pub(super) fn close_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings = None;
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    /// Draw the notice about the configuration file again. Open Settings
    /// cover the dashboard, so they show the notice too.
    pub(in crate::dashboard) fn config_notice_changed(&mut self, cx: &mut Context<Self>) {
        if let Some(settings) = &self.settings {
            let notice = self.parts.carousel.read(cx).config_notice.as_ref();
            let error = notice.map(|notice| format!("{}. {}", notice.title, notice.detail));
            settings
                .picker
                .update(cx, |picker, cx| picker.set_save_error(error, cx));
        }
        cx.notify();
    }

    /// Show an edit of the configuration file in open Settings.
    pub(super) fn show_config_in_settings(
        &self,
        old: &StatusConfig,
        wallpapers_changed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(settings) = &self.settings else {
            return;
        };
        let carousel = self.parts.carousel.read(cx);
        let (active, presets) = (carousel.current, carousel.presets.clone());
        let config = carousel.config.clone();
        settings.picker.update(cx, |picker, cx| {
            picker.show_changed_settings(old, &config, window, cx);
            if wallpapers_changed {
                picker.show_changed_wallpapers(active, presets, config.wallpapers, window, cx);
            }
        });
    }

    fn handle_picker_event(
        &mut self,
        picker: &Entity<StatusPicker>,
        event: &StatusPickerEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let carousel = self.parts.carousel.clone();
        let saved = match event {
            StatusPickerEvent::Browse => return self.browse_wallpaper(picker, cx),
            StatusPickerEvent::Preview { wallpaper, draft } => {
                return self.open_preview(*wallpaper, draft.clone(), window, cx);
            }
            StatusPickerEvent::Reload => {
                return self.update_app(cx, |app, cx| app.read_config(ConfigRead::Reload, cx));
            }
            StatusPickerEvent::Quit => return self.update_app(cx, StatusDisplayApp::quit),
            StatusPickerEvent::Cancel => return self.close_settings(window, cx),
            StatusPickerEvent::ToggleFullscreen => {
                let fullscreen = !self.is_fullscreen(window);
                // The window changes for this run even if the save fails.
                self.set_fullscreen(fullscreen, cx);
                self.change_config(cx, |config| config.window.fullscreen = fullscreen)
            }
            StatusPickerEvent::ChangeWallpapers(change) => {
                carousel.update(cx, |carousel, _| carousel.change_wallpapers(change))
            }
            StatusPickerEvent::ChangeCameraSleep(change) => {
                let saved = carousel.update(cx, |carousel, _| carousel.change_camera_sleep(change));
                let camera_sleep = carousel.read(cx).config.camera_sleep.clone();
                self.parts.presence.update(cx, |presence, cx| {
                    presence.apply_presence_settings(camera_sleep, cx);
                });
                saved
            }
            StatusPickerEvent::SaveAppIcon { hidden } => {
                let hidden = *hidden;
                let saved = self.change_config(cx, |config| config.window.hide_app_icon = hidden);
                if saved.is_ok() {
                    set_app_icon_hidden(hidden, self.is_fullscreen(window), window, cx);
                }
                saved
            }
            StatusPickerEvent::SaveReleaseCandidates { enabled } => {
                let saved =
                    self.change_config(cx, |config| config.updates.release_candidates = *enabled);
                let updates = carousel.read(cx).config.updates.clone();
                self.parts
                    .release_check
                    .update(cx, |check, cx| check.apply_updates_config(updates, cx));
                saved
            }
            StatusPickerEvent::Play { choice, interval } => {
                let saved = carousel.update(cx, |carousel, _| {
                    carousel.play_status_playlist(choice, *interval)
                });
                if saved.is_ok() {
                    return self.close_settings(window, cx);
                }
                saved
            }
        };
        self.show_save_result(saved, picker, window, cx);
    }

    /// Shows a failed save, with the settings in use again.
    fn show_save_result(
        &self,
        saved: anyhow::Result<()>,
        picker: &Entity<StatusPicker>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let config = self.parts.carousel.read(cx).config.clone();
        picker.update(cx, |picker, cx| {
            if saved.is_err() {
                picker.show_changed_settings(&config, &config, window, cx);
                picker.show_saved_wallpapers(config.wallpapers, cx);
            }
            picker.set_save_error(saved.err().map(|error| format!("{error:#}")), cx);
        });
        cx.notify();
    }

    fn open_preview(
        &mut self,
        id: WallpaperId,
        draft: Option<ImportedWallpaper>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let carousel = self.parts.carousel.read(cx);
        let (title, style, path) = match &draft {
            Some(draft) => (
                draft.wallpaper_name().to_owned(),
                draft.wallpaper_style(),
                Some(draft.path.clone()),
            ),
            None => (
                id.wallpaper_title(&carousel.config.wallpapers.images),
                carousel.wallpaper_style(id),
                carousel.wallpaper_preview_path(id).map(Into::into),
            ),
        };
        let state = if path.is_none() && id != WallpaperId::PLAIN {
            PreviewState::Failed(
                "Wallpaper unavailable. Check the file path and try the preview again.",
            )
        } else {
            PreviewState::Loading
        };
        if let Some(settings) = &mut self.settings {
            settings.preview = Some(WallpaperPreview {
                id,
                style,
                path,
                draft,
                title,
                state,
            });
        }
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    pub(super) fn cancel_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(settings) = &mut self.settings {
            settings.preview = None;
            settings
                .picker
                .update(cx, |picker, cx| picker.focus_status_picker(window, cx));
        }
        cx.notify();
    }

    fn apply_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(preview) = self.preview() else {
            return;
        };
        let (id, draft) = (preview.id, preview.draft.clone());
        let saved = self.parts.carousel.update(cx, |carousel, _| match draft {
            Some(draft) => carousel.apply_imported_wallpaper(draft),
            None => carousel.apply_saved_wallpaper(id),
        });
        match saved {
            Ok(()) => self.close_settings(window, cx),
            Err(error) => {
                if let Some(preview) = self.preview_mut() {
                    preview.state = PreviewState::NotSaved(format!("{error:#}"));
                }
                cx.notify();
            }
        }
    }

    pub(super) fn preview_bar(
        &self,
        s: Scale,
        preview: &WallpaperPreview,
        cx: &Context<Self>,
    ) -> AnyElement {
        let controls = StatusControls {
            s,
            theme: StatusTheme(self.page.style.palette),
            button_width: None,
        };
        let (message, usable) = match &preview.state {
            PreviewState::Loading => ("Loading preview…".to_owned(), false),
            PreviewState::Shown => (preview.title.clone(), true),
            PreviewState::Failed(error) => ((*error).to_owned(), false),
            PreviewState::NotSaved(error) => (error.clone(), true),
        };
        let back = cx.listener(|view, _, window, cx| view.cancel_preview(window, cx));
        let apply = cx.listener(|view, _, window, cx| view.apply_preview(window, cx));
        div()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .justify_center()
            .items_end()
            .pb(s(10.))
            .child(
                centered_row()
                    .gap(s(12.))
                    .max_w_full()
                    .flex_wrap()
                    .p(s(8.))
                    .rounded(s(8.))
                    .bg(rgb(0x1e2630))
                    .text_color(rgb(0xf3f5f7))
                    .child(
                        div()
                            .px(s(6.))
                            .text_size(s(14.))
                            .max_w(s(520.))
                            .child(message),
                    )
                    .child(controls.control_button("cancel-wallpaper-preview", "Back", back))
                    .when(usable, |bar| {
                        let id = "apply-wallpaper-preview";
                        bar.child(controls.control_button(id, "Use wallpaper", apply))
                    }),
            )
            .into_any_element()
    }

    fn browse_wallpaper(&mut self, picker: &Entity<StatusPicker>, cx: &mut Context<Self>) {
        let Some(form) = picker.read(cx).wallpaper_import_form_id() else {
            return;
        };
        let picker = picker.downgrade();
        self.file_dialog = cx.spawn(async move |view, cx| {
            if let Err(error) = Self::choose_wallpaper(&view, &picker, form, cx).await {
                log::debug!("the wallpaper form closed: {error:#}");
            }
            if let Err(error) = view.update(cx, Self::return_to_fullscreen) {
                log::debug!("the dashboard closed during a file dialog: {error:#}");
            }
        });
    }

    async fn choose_wallpaper(
        view: &WeakEntity<Self>,
        picker: &WeakEntity<StatusPicker>,
        form: EntityId,
        cx: &mut AsyncApp,
    ) -> anyhow::Result<()> {
        Self::uncover_file_dialog(view, cx).await?;
        let chosen = cx
            .update(|cx| StatusPicker::choose_wallpaper_file(cx))
            .await;
        picker.update_in(cx, |picker, window, cx| {
            picker.apply_wallpaper_file(form, chosen, window, cx);
        })
    }

    /// A Wayland layer surface covers every file dialog, so the dashboard leaves
    /// fullscreen for it. End the dialog with [`Self::return_to_fullscreen`].
    pub(super) async fn uncover_file_dialog(
        view: &WeakEntity<Self>,
        cx: &mut AsyncApp,
    ) -> anyhow::Result<()> {
        view.update(cx, |view, cx| {
            if view.layer_fullscreen {
                view.left_fullscreen = true;
                view.set_fullscreen(false, cx);
            }
        })?;
        let deadline = Instant::now() + DIALOG_FOCUS_TIMEOUT;
        while Instant::now() < deadline
            && !view.update_in(cx, |view, window, _| {
                !view.layer_fullscreen && window.is_window_active()
            })?
        {
            let wait = Duration::from_millis(25);
            cx.background_executor().timer(wait).await;
        }
        Ok(())
    }

    pub(super) fn return_to_fullscreen(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.left_fullscreen) {
            self.set_fullscreen(true, cx);
        }
    }
}
