use std::time::{Duration, Instant};

use gpui::{Context, EntityId, WeakEntity};

use super::StatusDisplayApp;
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
            let display = self.status_displays(cx).choose(self.selector, cx);
            if window
                .update(cx, |view, window, cx| {
                    if let Some(display) = &display {
                        view.update_display_label(&display.label, cx);
                    }
                    window.toggle_fullscreen();
                })
                .is_ok()
            {
                self.display = display;
                self.fullscreen = true;
            }
        }
    }
}
