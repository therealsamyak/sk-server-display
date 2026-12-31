//! The T3 Code window, and its button on a computer that can use T3 Code.

use std::time::Duration;

use gpui::{AppContext as _, Context, Entity, Task, Window};

use super::StatusView;
use crate::{
    dashboard::{
        t3_code::{T3CodeSession, T3CodeWindowEvent, T3CodeWindowView},
        theme::StatusTheme,
    },
    t3_code::t3_code_usable,
};

/// Time between looks for T3 Code while it is not there.
const T3_CODE_CHECK_INTERVAL: Duration = Duration::from_secs(60);

pub(super) enum T3Code {
    Off,
    /// T3 Code cannot open on this computer yet, so the button does not show.
    Searching {
        _task: Task<()>,
    },
    Ready(Option<T3CodeSession>),
}

impl T3Code {
    /// The window, unless the user closed it.
    pub(super) fn shown(&self) -> Option<Entity<T3CodeWindowView>> {
        match self {
            Self::Off | Self::Searching { .. } | Self::Ready(None) => None,
            Self::Ready(Some(session)) => session.open.then(|| session.view.clone()),
        }
    }
}

impl StatusView {
    /// Starts the search for T3 Code, or removes the button and its window.
    pub(super) fn look_for_t3_code(&mut self, cx: &mut Context<Self>) {
        if !self.parts.carousel.read(cx).config.t3_code.enabled {
            // Without an open window, a file dialog can belong to Settings.
            if matches!(self.t3_code, T3Code::Ready(Some(_))) {
                self.return_to_fullscreen(cx);
            }
            self.t3_code = T3Code::Off;
        } else if matches!(self.t3_code, T3Code::Off) {
            let task = cx.spawn(async move |view, cx| {
                while !cx.background_spawn(async { t3_code_usable() }).await {
                    cx.background_executor().timer(T3_CODE_CHECK_INTERVAL).await;
                }
                if let Err(error) = view.update(cx, |view, cx| {
                    view.t3_code = T3Code::Ready(None);
                    cx.notify();
                }) {
                    log::debug!("the dashboard closed during the T3 Code check: {error:#}");
                }
            });
            self.t3_code = T3Code::Searching { _task: task };
        }
    }

    /// Opens the T3 Code window, or moves the focus to an open one.
    pub(super) fn open_t3_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let T3Code::Ready(session) = &mut self.t3_code else {
            return;
        };
        let session = session.get_or_insert_with(|| {
            let theme = StatusTheme(self.page.style.palette);
            let focus = self.focus_handle.clone();
            let view = cx.new(|cx| T3CodeWindowView::new(theme, focus, window, cx));
            T3CodeSession {
                _events: cx.subscribe(&view, |view, window, event, cx| {
                    view.handle_t3_code_event(&window, event, cx);
                }),
                view,
                open: true,
            }
        });
        let reopen = !std::mem::replace(&mut session.open, true);
        session.view.update(cx, |view, cx| {
            if reopen {
                view.reopen(window, cx);
            }
            view.focus_t3_code(window, cx);
        });
        cx.notify();
    }

    fn handle_t3_code_event(
        &mut self,
        window: &Entity<T3CodeWindowView>,
        event: &T3CodeWindowEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            T3CodeWindowEvent::Closed => {
                if let T3Code::Ready(Some(session)) = &mut self.t3_code {
                    session.open = false;
                }
            }
            T3CodeWindowEvent::Ended => {
                self.t3_code = T3Code::Ready(None);
                self.return_to_fullscreen(cx);
            }
            T3CodeWindowEvent::FilesRequested => {
                let window = window.downgrade();
                self.file_dialog = cx.spawn(async move |view, cx| {
                    let uncovered = Self::uncover_file_dialog(&view, cx).await;
                    let chosen =
                        uncovered.and_then(|()| window.update(cx, T3CodeWindowView::choose_files));
                    if let Err(error) = chosen {
                        log::debug!("T3 Code closed before its file dialog: {error:#}");
                    }
                });
            }
            T3CodeWindowEvent::FilesChosen => self.return_to_fullscreen(cx),
        }
        cx.notify();
    }
}
