//! Follows `config.toml` and the presets folder, and applies what changed.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::Context as _;
use gpui::{AppContext as _, AsyncApp, Context, Task, WeakEntity};

use super::StatusDisplayApp;
use crate::{
    config::{ConfigNotice, ConfigStep, ConfigWatch, StatusConfig, StatusConfigFile, WatchedFiles},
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
    /// Looks at the configuration file and the presets folder about once per
    /// second, and applies the edits of other programs.
    pub(super) fn watch_config_file(cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            while let Ok(ConfigStep::LookAgain(delay)) = Self::follow_config_file(&this, cx).await {
                cx.background_executor().timer(delay).await;
            }
        })
    }

    /// One look at the files, and a read if one changed. An error means that the
    /// app closed.
    async fn follow_config_file(
        this: &WeakEntity<Self>,
        cx: &mut AsyncApp,
    ) -> anyhow::Result<ConfigStep> {
        let (path, presets) = this.read_with(cx, |app, cx| {
            let carousel = app.carousel.read(cx);
            (
                carousel.config_file.path().map(Path::to_owned),
                carousel.config.wallpapers.presets.clone(),
            )
        })?;
        let path = path.context("no configuration folder")?;
        let files = cx
            .background_spawn(async move { WatchedFiles::look_at_files(&path, presets.as_deref()) })
            .await;
        let step = this.update(cx, |app, _| app.config_watch.look_at(files))?;
        if step != ConfigStep::Read {
            return Ok(step);
        }
        let (config_file, old) = this.read_with(cx, |app, cx| {
            let carousel = app.carousel.read(cx);
            (carousel.config_file.clone(), carousel.config.clone())
        })?;
        let result = cx
            .background_spawn(async move { LoadedConfig::load(config_file) })
            .await;
        this.update(cx, |app, cx| {
            // The user changed a setting after this read of the file.
            if app.carousel.read(cx).config != old {
                return ConfigStep::LookAgain(Duration::ZERO);
            }
            if app.config_watch.accepts(result.as_ref().err()) {
                match result {
                    Ok(loaded) if loaded.config == old => {
                        app.show_config_notice(None, cx);
                        app.apply_wallpaper_presets(loaded.presets, &old, cx);
                    }
                    Ok(loaded) => app.apply_loaded_config(loaded, &old, cx),
                    Err(error) => app.show_config_notice(Some(&error), cx),
                }
            }
            ConfigWatch::LOOK_AGAIN
        })
    }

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
                    Ok(loaded) => {
                        app.apply_loaded_config(loaded, &old, cx);
                        app.board
                            .update(cx, |board, cx| board.refresh_all_feeds(cx));
                    }
                    Err(error) => {
                        // This read can be in the middle of a save, so the
                        // watch must read the file again.
                        app.config_watch = ConfigWatch::default();
                        app.show_config_notice(Some(&error), cx);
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

    /// Shows why the app cannot use the file, or removes the notice. The log
    /// gets the full text once.
    fn show_config_notice(&mut self, error: Option<&anyhow::Error>, cx: &mut Context<Self>) {
        let notice = error.map(ConfigNotice::from_error);
        if self.carousel.read(cx).config_notice == notice {
            return;
        }
        if let Some(error) = error {
            log::warn!("cannot use the configuration file:\n{error:#}");
        }
        self.carousel
            .update(cx, |carousel, _| carousel.config_notice = notice);
        self.update_status_view(cx, |view, _, cx| view.config_notice_changed(cx));
    }

    /// Shows images that came to the presets folder, or left it.
    fn apply_wallpaper_presets(
        &mut self,
        presets: Option<HashMap<StatusStyleName, PathBuf>>,
        config: &StatusConfig,
        cx: &mut Context<Self>,
    ) {
        let changed = self.carousel.update(cx, |carousel, _| {
            carousel.replace_wallpaper_presets(presets)
        });
        if changed {
            self.update_status_view(cx, |view, window, cx| {
                view.apply_status_profile(config, true, window, cx);
            });
        }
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
        self.show_config_notice(None, cx);

        self.board.update(cx, |board, cx| {
            board.apply_status_feeds(feeds, cx);
            if new.ai_usage.range != old.ai_usage.range {
                board.refresh_usage(cx);
            }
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
        self.system_update_check.update(cx, |check, cx| {
            check.set_system_update_checks(new.updates.system, cx);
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
            view.apply_status_profile(old, wallpapers_changed, window, cx);
            if let Some(hidden) = app_icon {
                set_app_icon_hidden(hidden, view.status_is_fullscreen(window), window, cx);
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
