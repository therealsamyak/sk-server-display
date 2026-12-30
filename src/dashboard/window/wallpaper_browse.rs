use std::time::{Duration, Instant};

use gpui::{Context, EntityId, WeakEntity, Window};

use super::StatusDisplayApp;
use crate::dashboard::view::StatusView;
use crate::wallpaper::StatusPicker;

const WALLPAPER_CHOOSER_FOCUS_TIMEOUT: Duration = Duration::from_secs(3);

impl StatusDisplayApp {
    /// Whether the dashboard is waiting for its fullscreen wallpaper chooser.
    pub(in crate::dashboard) fn wallpaper_browse_pending(&self) -> bool {
        self.wallpaper_browse_task.is_some()
    }

    /// Keep the temporary window open until the wallpaper chooser returns.
    pub(in crate::dashboard) fn browse_wallpaper_file(
        &mut self,
        picker: WeakEntity<StatusPicker>,
        form: EntityId,
        cx: &mut Context<Self>,
    ) {
        let Some(window) = self.window else { return };
        let window = window.into();
        self.wallpaper_browse_task = Some(cx.spawn(async move |app, cx| {
            let deadline = Instant::now() + WALLPAPER_CHOOSER_FOCUS_TIMEOUT;
            let chosen = loop {
                match cx.update(|cx| {
                    anyhow::ensure!(
                        cx.windows().contains(&window),
                        "The wallpaper window closed."
                    );
                    anyhow::ensure!(
                        picker
                            .read_with(cx, |picker, _| picker.wallpaper_import_form_id())
                            .is_ok_and(|id| id == Some(form)),
                        "The wallpaper import form closed."
                    );
                    Ok((cx.active_window() == Some(window))
                        .then(|| StatusPicker::choose_wallpaper_file(cx)))
                }) {
                    Ok(Some(request)) => break request.await,
                    Err(error) => break Err(error),
                    Ok(None) if Instant::now() >= deadline => {
                        break Err(anyhow::anyhow!(
                            "The wallpaper window could not take focus."
                        ));
                    }
                    Ok(None) => {
                        cx.background_executor()
                            .timer(Duration::from_millis(25))
                            .await
                    }
                }
            };
            if let Err(error) = picker.update_in(cx, |picker, window, cx| {
                picker.apply_wallpaper_file(form, chosen, window, cx);
            }) {
                log::debug!("wallpaper picker closed: {error:#}");
            }
            if let Err(error) = app.update(cx, |app, cx| app.finish_wallpaper_browse(cx)) {
                log::debug!("dashboard closed during wallpaper selection: {error:#}");
            }
        }));
    }

    fn finish_wallpaper_browse(&mut self, cx: &mut Context<Self>) {
        self.wallpaper_browse_task = None;
        let Some(window) = self.window else { return };
        let Ok((view, focus)) =
            window.update(cx, |_, window, cx| (cx.entity(), window.focused(cx)))
        else {
            return;
        };
        if self.reopen_status_window(true, view, focus, cx) {
            let _ = window.update(cx, |_, window, _| window.remove_window());
        } else {
            let app = cx.weak_entity();
            let updated = window.update(cx, |view, window, cx| {
                self.record_window_display(view, window, cx);
                // Native Wayland fullscreen leaves the output to the compositor,
                // which reports it after this call.
                let view_entity = cx.entity().downgrade();
                window
                    .observe_window_display(move |window, cx| {
                        // A windowed dashboard can move without changing its display.
                        if !window.is_fullscreen() {
                            return;
                        }
                        let _ = app.update(cx, |app, cx| {
                            view_entity.update(cx, |view, cx| {
                                app.record_window_display(view, window, cx);
                            })
                        });
                    })
                    .detach();
                window.toggle_fullscreen();
            });
            if updated.is_ok() {
                self.fullscreen = true;
            }
        }
    }

    /// Record and label the output that holds the status window.
    fn record_window_display(
        &mut self,
        view: &mut StatusView,
        window: &Window,
        cx: &mut Context<StatusView>,
    ) {
        let displays = self.status_displays(cx);
        self.display = window
            .display(cx)
            .and_then(|display| displays.describe_display(display.id(), "current"));
        let label = self
            .display
            .as_ref()
            .map_or("Current display", |choice| choice.label.as_str());
        view.update_display_label(label, displays.count(), cx);
    }
}
