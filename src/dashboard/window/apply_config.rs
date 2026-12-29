//! Loads the configuration again and applies the tables that changed.

use std::{collections::HashMap, path::PathBuf, time::Duration};

use gpui::{AppContext as _, Context};

use super::StatusDisplayApp;
use crate::{
    config::{StatusConfig, StatusConfigFile},
    dashboard::{format::DisplayFormats, view::ToggleFullscreen},
    metrics::{StatusFeedSpec, build_status_feeds},
    platform::set_app_icon_hidden,
    wallpaper::{StatusStyleName, find_style_wallpapers},
};

/// A valid configuration, and what the app builds from it off the UI thread.
struct LoadedConfig {
    config_file: StatusConfigFile,
    config: StatusConfig,
    feeds: Vec<StatusFeedSpec>,
    presets: Option<HashMap<StatusStyleName, PathBuf>>,
}

impl LoadedConfig {
    fn load(mut config_file: StatusConfigFile) -> anyhow::Result<Self> {
        let config = config_file.load_status_config()?;
        Ok(Self {
            feeds: build_status_feeds(&config)?,
            presets: config
                .wallpapers
                .presets
                .as_deref()
                .map(find_style_wallpapers),
            config,
            config_file,
        })
    }
}

impl StatusDisplayApp {
    /// Read the configuration again, apply it if it is valid, and poll all feeds.
    pub fn refresh_status_profile(&mut self, cx: &mut Context<Self>) {
        if self.refresh_task.is_some() {
            self.refresh_queued = true;
            return;
        }
        let carousel = self.carousel.read(cx);
        let config_file = carousel.config_file.clone();
        let old = carousel.config.clone();
        let load = cx.background_spawn(async move { LoadedConfig::load(config_file) });
        self.refresh_task = Some(cx.spawn(async move |this, cx| {
            let result = load.await;
            if let Err(error) = this.update(cx, |app, cx| {
                app.refresh_task = None;
                // The user changed a setting after this read of the file.
                let outdated = app.carousel.read(cx).config != old;
                match result {
                    _ if outdated => app.refresh_queued = true,
                    Ok(loaded) => app.apply_loaded_config(loaded, &old, cx),
                    Err(error) => {
                        log::warn!("cannot refresh status configuration: {error:#}");
                        app.update_status_view(cx, |view, _, cx| view.show_refresh_error(cx));
                    }
                }
                if std::mem::take(&mut app.refresh_queued) {
                    app.refresh_status_profile(cx);
                }
            }) {
                log::debug!("status display closed during refresh: {error:#}");
            }
        }));
    }

    fn apply_loaded_config(
        &mut self,
        loaded: LoadedConfig,
        old: &StatusConfig,
        cx: &mut Context<Self>,
    ) {
        let LoadedConfig {
            config_file,
            config,
            feeds,
            presets,
        } = loaded;
        let wallpapers_changed = self.carousel.update(cx, |carousel, _| {
            carousel.replace_config(config, config_file, presets)
        });
        let new = self.carousel.read(cx).config.clone();
        cx.set_global(DisplayFormats::from(&new));

        self.board.update(cx, |board, cx| {
            board.apply_status_feeds(feeds, cx);
            // A kept feed also keeps its range.
            board.show_usage_range(new.ai_usage.range, cx);
            board.refresh_all_feeds(cx);
        });
        if new.power != old.power {
            self.power.update(cx, |power, cx| {
                power.set_keep_awake(new.power.keep_awake, cx);
            });
        }
        if new.camera_sleep != old.camera_sleep {
            self.presence.update(cx, |presence, cx| {
                presence.apply_presence_settings(new.camera_sleep.clone(), cx);
            });
        }
        self.release_check.update(cx, |check, cx| {
            check.apply_updates_config(new.updates.clone(), cx);
        });

        // Only a changed key moves the window. It keeps what the user chose
        // with F11 or the display button for this run.
        if new.window.display != old.window.display && self.settings.display.is_none() {
            self.selector = new.window.display;
            self.schedule_display_reconcile(Duration::ZERO, cx);
        }
        let fullscreen = (new.window.fullscreen != old.window.fullscreen
            && !self.settings.windowed)
            .then_some(new.window.fullscreen);
        let app_icon = (new.window.hide_app_icon != old.window.hide_app_icon)
            .then_some(new.window.hide_app_icon);
        self.update_status_view(cx, |view, window, cx| {
            view.apply_status_profile(wallpapers_changed, window, cx);
            if let Some(hidden) = app_icon {
                set_app_icon_hidden(hidden, window, cx);
            }
            if fullscreen.is_some_and(|fullscreen| view.status_is_fullscreen(window) != fullscreen)
            {
                // The view asks this controller for a window, so wait until it is free.
                let view = cx.entity();
                window.defer(cx, move |window, cx| {
                    view.update(cx, |view, cx| {
                        view.toggle_fullscreen(&ToggleFullscreen, window, cx);
                    });
                });
            }
            // Cached panels show new titles and display formats too.
            window.refresh();
        });
    }
}
