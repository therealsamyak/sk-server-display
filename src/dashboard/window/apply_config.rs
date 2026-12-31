//! Follows `config.toml` and the presets folder, and applies what changed.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::Context as _;
use gpui::{AppContext as _, AsyncApp, Context, WeakEntity};

use super::{StatusDisplayApp, exit::RELOAD_FAILED};
use crate::{
    config::{
        ConfigNotice, ConfigWatch, LOOK_INTERVAL, StatusConfig, StatusConfigFile, WatchedFiles,
    },
    dashboard::{
        format::DisplayFormats,
        release_check::StatusReleaseCheck,
        view::{StatusUpdateDialog, StatusView},
    },
    metrics::{StatusBoard, StatusFeedSpec, build_status_feeds},
    platform::set_app_icon_hidden,
    wallpaper::{StatusStyleName, find_style_wallpapers},
};

/// A valid configuration, and what the app builds from it off the UI thread.
pub(crate) struct LoadedConfig {
    pub(super) config_file: StatusConfigFile,
    pub(super) config: StatusConfig,
    pub(super) feeds: Vec<StatusFeedSpec>,
    pub(super) presets: Option<HashMap<StatusStyleName, PathBuf>>,
}

impl LoadedConfig {
    pub(crate) fn load(mut config_file: StatusConfigFile) -> anyhow::Result<Self> {
        let config = config_file.load_status_config()?;
        let presets = config.wallpapers.presets.as_deref();
        Ok(Self {
            feeds: build_status_feeds(&config),
            presets: presets.map(find_style_wallpapers),
            config,
            config_file,
        })
    }
}

/// Why the app reads the configuration.
#[derive(Clone, Copy, PartialEq)]
pub(in crate::dashboard) enum ConfigRead {
    /// Another program changed a file.
    Edit,
    /// The user pressed R, which also polls all feeds.
    Refresh,
    /// The user pressed Reload, which also starts with a new view and window.
    Reload,
}

impl StatusDisplayApp {
    /// Reads the files now, unless `read` only waits for an edit. Then looks at
    /// them about once per second, and applies the edits of other programs.
    pub(in crate::dashboard) fn read_config(&mut self, read: ConfigRead, cx: &mut Context<Self>) {
        if read == ConfigRead::Reload && !cfg!(target_os = "linux") {
            self.restart(cx);
            return;
        }
        // This read can be in the middle of a save, so the watch starts again.
        self.config_watch = ConfigWatch::default();
        self.config_task = cx.spawn(async move |app, cx| {
            if let Err(error) = Self::follow_config_file(&app, read, cx).await {
                log::debug!("the configuration is not watched: {error:#}");
            }
        });
    }

    async fn follow_config_file(
        app: &WeakEntity<Self>,
        read: ConfigRead,
        cx: &mut AsyncApp,
    ) -> anyhow::Result<()> {
        while read != ConfigRead::Edit && !Self::use_config_file(app, read, cx).await? {}
        loop {
            let (path, presets) = app.read_with(cx, |app, cx| {
                let carousel = app.parts.carousel.read(cx);
                (
                    carousel.config_file.path().map(Path::to_owned),
                    carousel.config.wallpapers.presets.clone(),
                )
            })?;
            let path = path.context("no configuration folder")?;
            let files = cx
                .background_spawn(
                    async move { WatchedFiles::look_at_files(&path, presets.as_deref()) },
                )
                .await;
            if app.update(cx, |app, _| app.config_watch.must_read(files))? {
                Self::use_config_file(app, ConfigRead::Edit, cx).await?;
            }
            cx.background_executor().timer(LOOK_INTERVAL).await;
        }
    }

    /// Reads the file and applies it. Gives `false` if the user changed a setting
    /// after this read.
    async fn use_config_file(
        app: &WeakEntity<Self>,
        read: ConfigRead,
        cx: &mut AsyncApp,
    ) -> anyhow::Result<bool> {
        let (config_file, old) = app.read_with(cx, |app, cx| {
            let carousel = app.parts.carousel.read(cx);
            (carousel.config_file.clone(), carousel.config.clone())
        })?;
        let loaded = cx
            .background_spawn(async move { LoadedConfig::load(config_file) })
            .await;
        app.update(cx, |app, cx| {
            let current = app.parts.carousel.read(cx).config == old;
            if current {
                app.use_loaded_config(read, loaded, &old, cx);
            }
            current
        })
    }

    fn use_loaded_config(
        &mut self,
        read: ConfigRead,
        loaded: anyhow::Result<LoadedConfig>,
        old: &StatusConfig,
        cx: &mut Context<Self>,
    ) {
        match (read, loaded) {
            (ConfigRead::Edit, Ok(loaded)) => {
                // The last look did not include a new presets folder, and an image
                // there can change before the next look. So read once more.
                if loaded.config.wallpapers.presets == old.wallpapers.presets {
                    self.config_watch.mark_used();
                }
                self.apply_config(loaded, old, cx);
            }
            (ConfigRead::Refresh, Ok(loaded)) => {
                self.apply_config(loaded, old, cx);
                self.parts.board.update(cx, StatusBoard::refresh_all_feeds);
            }
            (ConfigRead::Reload, Ok(loaded)) => {
                self.apply_config_to_parts(loaded, old, cx);
                self.reload_view(cx);
                self.parts.board.update(cx, StatusBoard::refresh_all_feeds);
                let check = &self.parts.release_check;
                check.update(cx, StatusReleaseCheck::start_release_check);
            }
            (ConfigRead::Edit | ConfigRead::Refresh, Err(error)) => {
                self.show_config_notice(Some(&error), cx);
            }
            (ConfigRead::Reload, Err(error)) => self.show_reload_error(format!("{error:#}"), cx),
        }
    }

    pub(super) fn show_reload_error(&self, error: String, cx: &mut Context<Self>) {
        log::warn!("{RELOAD_FAILED}: {error}");
        let dialog = StatusUpdateDialog::Notice(RELOAD_FAILED, Some(error));
        self.show_dialog(dialog, cx);
    }

    /// Shows why the app cannot use the file, or removes the notice. The log
    /// gets the full text once.
    fn show_config_notice(&self, error: Option<&anyhow::Error>, cx: &mut Context<Self>) {
        let notice = error.map(ConfigNotice::from_error);
        let carousel = &self.parts.carousel;
        if carousel.read(cx).config_notice == notice {
            return;
        }
        if let Some(error) = error {
            log::warn!("cannot use the configuration file:\n{error:#}");
        }
        carousel.update(cx, |carousel, _| carousel.config_notice = notice);
        self.view.update(cx, StatusView::config_notice_changed);
    }

    /// Returns whether the wallpaper or its images can be different.
    fn apply_config_to_parts(
        &self,
        loaded: LoadedConfig,
        old: &StatusConfig,
        cx: &mut Context<Self>,
    ) -> bool {
        let parts = &self.parts;
        let wallpapers_changed = parts.carousel.update(cx, |carousel, _| {
            carousel.replace_config(loaded.config, loaded.config_file, loaded.presets)
        });
        let new = parts.carousel.read(cx).config.clone();
        cx.set_global(DisplayFormats::from(&new));
        self.show_config_notice(None, cx);
        parts.board.update(cx, |board, cx| {
            board.apply_status_feeds(loaded.feeds, cx);
            if new.ai_usage.range != old.ai_usage.range {
                board.refresh_usage(cx);
            }
        });
        if new.power != old.power {
            parts.power.update(cx, |power, cx| {
                power.set_keep_awake(new.power.keep_awake, cx)
            });
        }
        if new.camera_sleep != old.camera_sleep {
            parts.presence.update(cx, |presence, cx| {
                presence.apply_presence_settings(new.camera_sleep, cx);
            });
        }
        parts.system_update_check.update(cx, |check, cx| {
            check.set_system_update_checks(new.updates.system, cx);
        });
        parts
            .release_check
            .update(cx, |check, cx| check.apply_updates_config(new.updates, cx));
        wallpapers_changed
    }

    fn apply_config(&mut self, loaded: LoadedConfig, old: &StatusConfig, cx: &mut Context<Self>) {
        let wallpapers_changed = self.apply_config_to_parts(loaded, old, cx);
        let window = self.parts.carousel.read(cx).config.window.clone();
        self.update_window(cx, |view, gpui_window, cx| {
            view.config_changed(wallpapers_changed, gpui_window, cx);
            if window.hide_app_icon != old.window.hide_app_icon {
                let fullscreen = view.is_fullscreen(gpui_window);
                set_app_icon_hidden(window.hide_app_icon, fullscreen, gpui_window, cx);
            }
            // Cached panels show new titles and display formats too.
            gpui_window.refresh();
        });
        // Only a changed key moves the window. It keeps what the user chose
        // with F11 or the display button for this run.
        if window.display != old.window.display && self.settings.display.is_none() {
            self.selector = window.display;
            self.schedule_display_reconcile(Duration::ZERO, cx);
        }
        if window.fullscreen != old.window.fullscreen && !self.settings.windowed {
            self.set_fullscreen(window.fullscreen, cx);
        }
    }
}
