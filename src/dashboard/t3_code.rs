//! T3 Code window: the installed T3 Code interface in a movable and resizable
//! window inside the dashboard. See [`crate::t3_code`] for its source.

mod keys;

use std::{ops::Range, sync::Arc, time::Duration};

use gpui::{
    Animation, AnimationExt as _, App, Bounds, ClipboardEntry, ClipboardItem, Context, CursorStyle,
    DispatchPhase, DragMoveEvent, ElementInputHandler, EmptyView, Entity, EntityInputHandler,
    EventEmitter, ExternalPaths, FocusHandle, FontWeight, Hitbox, HitboxBehavior, IntoElement,
    KeyBinding, KeyDownEvent, KeyUpEvent, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, NoAction, PathPromptOptions, Pixels, Point, Render, RenderImage, Role,
    ScrollEvent, Size, Task, UTF16Selection, Window, canvas, div, ease_in_out, point, prelude::*,
    px, relative, size,
};
use serde_json::{Value, json};

use self::keys::{devtools_key_event, devtools_modifiers};
use crate::{
    dashboard::{
        elements::{centered_row, outlined_panel_button, panel_button, status_column, status_text},
        floating_frame::FloatingFrame,
        theme::{Scale, StatusLayout, StatusTheme},
    },
    t3_code::{FileRequest, T3Screen, T3ScreenEvent},
};

const T3_CODE_KEY_CONTEXT: &str = "T3Code";
const T3_CODE_MIN_SIZE: Size<Pixels> = size(px(480.), px(360.));
/// Part of the dashboard that a new T3 Code window covers.
const T3_CODE_START_FRACTION: f32 = 0.86;
/// Scroll distance of one mouse wheel line, close to that of a browser.
const WHEEL_LINE: Pixels = px(40.);
/// Time that a closed T3 Code stays ready to open again. Its browser needs
/// about 300 MB of memory.
const KEEP_CLOSED: Duration = Duration::from_secs(3 * 60);
/// Leave quick close/reopen cycles alone and let pending page actions finish.
const PAUSE_AFTER: Duration = Duration::from_secs(10);
/// Time in which the loading bar moves once to the end and back.
const LOADING_BAR_PERIOD: Duration = Duration::from_millis(2400);
/// Part of the loading track that its bar covers.
const LOADING_BAR_FRACTION: f32 = 0.3;

/// Gives the single-key shortcuts of the dashboard to T3 Code while it has focus.
pub(super) fn bind_t3_code_keys(cx: &mut App) {
    cx.bind_keys(
        ["escape", "r", "u", "d"]
            .map(|key| KeyBinding::new(key, NoAction {}, Some(T3_CODE_KEY_CONTEXT))),
    );
}

enum T3CodeState {
    /// The interface starts or loads, and the user cannot use it yet.
    Opening,
    StartingApp,
    Open,
    Stopped(String),
}

pub(super) struct T3CodeWindowView {
    focus: FocusHandle,
    /// Gets the focus back when this window closes.
    dashboard_focus: FocusHandle,
    theme: StatusTheme,
    frame: FloatingFrame,
    maximized: bool,
    state: T3CodeState,
    screen: T3Screen,
    image: Option<Arc<RenderImage>>,
    cursor: CursorStyle,
    /// Bounds of the interface in the dashboard, and the size that it last got.
    bounds: Bounds<Pixels>,
    sent_size: Option<(u32, u32)>,
    /// Button that went down on the interface. Its drag may leave the bounds.
    pressed: Option<(MouseButton, usize)>,
    file_request: Option<FileRequest>,
    /// Text that an input method composes.
    composing: Option<String>,
    _events: Task<()>,
    /// Ends T3 Code some time after the user closed it.
    _end: Option<Task<()>>,
}

pub(super) enum T3CodeWindowEvent {
    /// The user closed the T3 Code window. It stays ready for a short time.
    Closed,
    /// The closed T3 Code window is no longer ready. Drop it.
    Ended,
    /// T3 Code asks for files. Call [`T3CodeWindowView::choose_files`] once a
    /// file dialog can show in front of the dashboard.
    FilesRequested,
    /// The file dialog closed.
    FilesChosen,
}

impl EventEmitter<T3CodeWindowEvent> for T3CodeWindowView {}

struct T3CodeMoveDrag;

struct T3CodeResizeDrag;

impl T3CodeWindowView {
    pub(super) fn new(
        theme: StatusTheme,
        dashboard_focus: FocusHandle,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (screen, events) = Self::open_screen(window.scale_factor(), cx);
        // A window keeps the texture of a drawn frame until it is dropped here.
        cx.on_release(|view, cx| {
            if let Some(image) = view.image.take() {
                cx.drop_image(image, None);
            }
        })
        .detach();
        Self {
            focus: cx.focus_handle(),
            dashboard_focus,
            theme,
            frame: FloatingFrame::centered(
                T3_CODE_START_FRACTION,
                T3_CODE_MIN_SIZE,
                window.viewport_size(),
            ),
            maximized: false,
            state: T3CodeState::Opening,
            screen,
            image: None,
            cursor: CursorStyle::Arrow,
            bounds: Bounds::default(),
            sent_size: None,
            pressed: None,
            file_request: None,
            composing: None,
            _events: events,
            _end: None,
        }
    }

    fn open_screen(scale: f32, cx: &Context<Self>) -> (T3Screen, Task<()>) {
        let (screen, events) = T3Screen::open(scale);
        let task = cx.spawn(async move |view, cx| {
            while let Ok(event) = events.recv().await {
                if view
                    .update(cx, |view, cx| view.handle_screen_event(event, cx))
                    .is_err()
                {
                    return;
                }
            }
        });
        (screen, task)
    }

    fn retry(&mut self, scale: f32, cx: &mut Context<Self>) {
        (self.screen, self._events) = Self::open_screen(scale, cx);
        self.replace_image(None, cx);
        self.state = T3CodeState::Opening;
        self.sent_size = None;
        cx.notify();
    }

    /// Closes the window. T3 Code stays ready, so that it opens again at once.
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dashboard_focus.focus(window, cx);
        self.pressed = None;
        self.composing = None;
        self.screen.hide();
        self._end = Some(cx.spawn(async move |view, cx| {
            cx.background_executor().timer(PAUSE_AFTER).await;
            if view
                .update(cx, |view, _| view.screen.pause_hidden_page())
                .is_err()
            {
                return;
            }
            cx.background_executor()
                .timer(KEEP_CLOSED - PAUSE_AFTER)
                .await;
            let _ = view.update(cx, |_, cx| cx.emit(T3CodeWindowEvent::Ended));
        }));
        cx.emit(T3CodeWindowEvent::Closed);
    }

    /// Opens the window again after [`Self::close`].
    pub(super) fn reopen(&mut self, window: &Window, cx: &mut Context<Self>) {
        self._end = None;
        let scale = window.scale_factor();
        if matches!(self.state, T3CodeState::Stopped(_)) || self.screen.scale() != scale {
            self.retry(scale, cx);
        } else {
            self.screen.show();
        }
    }

    pub(super) fn focus_t3_code(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
    }

    pub(super) fn set_t3_code_theme(&mut self, theme: StatusTheme, cx: &mut Context<Self>) {
        self.theme = theme;
        cx.notify();
    }

    fn handle_screen_event(&mut self, event: T3ScreenEvent, cx: &mut Context<Self>) {
        match event {
            T3ScreenEvent::AppStarting => self.state = T3CodeState::StartingApp,
            T3ScreenEvent::Loading => {
                self.replace_image(None, cx);
                self.state = T3CodeState::Opening;
            }
            // The user can close the window again before this arrives.
            T3ScreenEvent::ServerGone if self._end.is_some() => {
                cx.emit(T3CodeWindowEvent::Ended);
            }
            T3ScreenEvent::ServerGone => self.retry(self.screen.scale(), cx),
            T3ScreenEvent::FrameReady => {
                let Some(image) = self.screen.take_frame() else {
                    return;
                };
                self.replace_image(Some(image), cx);
                self.state = T3CodeState::Open;
            }
            T3ScreenEvent::CursorChanged(cursor) => self.cursor = cursor,
            T3ScreenEvent::TextCopied(text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                return;
            }
            T3ScreenEvent::LinkOpened(link) => {
                cx.open_url(&link);
                return;
            }
            T3ScreenEvent::FilesRequested(request) => {
                self.file_request = Some(request);
                cx.emit(T3CodeWindowEvent::FilesRequested);
                return;
            }
            T3ScreenEvent::Stopped(reason) => {
                self.replace_image(None, cx);
                self.state = T3CodeState::Stopped(reason);
            }
        }
        cx.notify();
    }

    /// Shows the newest frame and releases the one it replaces.
    fn replace_image(&mut self, image: Option<Arc<RenderImage>>, cx: &mut Context<Self>) {
        if let Some(old) = std::mem::replace(&mut self.image, image) {
            cx.drop_image(old, None);
        }
    }

    /// Sends a new size of the interface to T3 Code.
    fn place_screen(&mut self, bounds: Bounds<Pixels>) {
        self.bounds = bounds;
        let size = (
            f32::from(bounds.size.width).round().max(1.) as u32,
            f32::from(bounds.size.height).round().max(1.) as u32,
        );
        if self.sent_size != Some(size) {
            self.sent_size = Some(size);
            self.screen.resize(size.0, size.1);
        }
    }

    fn send_mouse(
        &self,
        kind: &str,
        position: Point<Pixels>,
        modifiers: Modifiers,
        details: Value,
    ) {
        let position = position - self.bounds.origin;
        let mut event = json!({
            "type": kind,
            "x": f32::from(position.x),
            "y": f32::from(position.y),
            "modifiers": devtools_modifiers(modifiers),
        });
        if let (Some(event), Value::Object(details)) = (event.as_object_mut(), details) {
            event.extend(details);
        }
        self.screen.send("Input.dispatchMouseEvent", event);
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some((button, buttons)) = devtools_button(event.button) else {
            return;
        };
        self.focus_t3_code(window, cx);
        self.pressed = Some((event.button, event.click_count));
        self.send_mouse(
            "mousePressed",
            event.position,
            event.modifiers,
            json!({"button": button, "buttons": buttons, "clickCount": event.click_count}),
        );
        cx.stop_propagation();
    }

    fn mouse_move(&self, event: &MouseMoveEvent) {
        let (button, buttons) = self
            .pressed
            .and_then(|(button, _)| devtools_button(button))
            .unwrap_or(("none", 0));
        self.send_mouse(
            "mouseMoved",
            event.position,
            event.modifiers,
            json!({"button": button, "buttons": buttons}),
        );
    }

    fn mouse_up(&mut self, event: &MouseUpEvent) {
        let Some((_, clicks)) = self.pressed.take_if(|(button, _)| *button == event.button) else {
            return;
        };
        if let Some((button, _)) = devtools_button(event.button) {
            self.send_mouse(
                "mouseReleased",
                event.position,
                event.modifiers,
                json!({"button": button, "buttons": 0, "clickCount": clicks}),
            );
        }
    }

    fn scroll(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let delta = event.delta.pixel_delta(WHEEL_LINE);
        self.send_mouse(
            "mouseWheel",
            event.position,
            event.modifiers,
            json!({"deltaX": -f32::from(delta.x), "deltaY": -f32::from(delta.y)}),
        );
        cx.stop_propagation();
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        if key.key == "v" && key.modifiers.secondary(cx) && !key.modifiers.alt {
            self.paste_clipboard(cx);
        } else if let Some(event) = devtools_key_event(key, event.is_held) {
            self.screen.send("Input.dispatchKeyEvent", event);
        } else {
            // An input method may still turn this key into text.
            return;
        }
        window.prevent_default();
        cx.stop_propagation();
    }

    fn key_up(&mut self, event: &KeyUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(mut event) = devtools_key_event(&event.keystroke, false) {
            event["type"] = json!("keyUp");
            if let Some(event) = event.as_object_mut() {
                event.remove("text");
            }
            self.screen.send("Input.dispatchKeyEvent", event);
        }
        cx.stop_propagation();
    }

    /// Opens the file dialog for the last request, and gives its files to T3 Code.
    pub(super) fn choose_files(&mut self, cx: &mut Context<Self>) {
        let Some(request) = self.file_request.take() else {
            return;
        };
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: request.multiple,
            prompt: None,
        });
        cx.spawn(async move |view, cx| {
            let chosen = chosen.await;
            let _ = view.update(cx, |view, cx| {
                match chosen {
                    Ok(Ok(Some(files))) => view.screen.attach_files(request, &files),
                    Ok(Err(error)) => log::warn!("could not open the file dialog: {error:#}"),
                    // The user closed the dialog.
                    _ => {}
                }
                cx.emit(T3CodeWindowEvent::FilesChosen);
            });
        })
        .detach();
    }

    fn drop_files(&mut self, files: &ExternalPaths, window: &mut Window, cx: &mut Context<Self>) {
        let position = window.mouse_position() - self.bounds.origin;
        // The files come from another window, which still has the focus.
        window.activate_window();
        self.focus_t3_code(window, cx);
        self.screen
            .drop_files(position.x.into(), position.y.into(), files.paths());
        cx.stop_propagation();
    }

    fn paste_clipboard(&self, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else {
            return;
        };
        let image = item.entries().iter().find_map(|entry| match entry {
            ClipboardEntry::Image(image) => Some((image.format.mime_type(), &image.bytes[..])),
            _ => None,
        });
        self.screen.paste(item.text(), image);
    }

    /// The interface: its newest frame, and the input that it gets.
    fn t3_code_screen(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        let focus = self.focus.clone();
        let image = self.image.clone();
        let cursor = self.cursor;
        let scale = self.screen.scale();
        let measured = view.clone();
        div()
            .id("t3-code-screen")
            .key_context(T3_CODE_KEY_CONTEXT)
            .track_focus(&self.focus)
            .flex_1()
            .min_h_0()
            .on_any_mouse_down(cx.listener(Self::mouse_down))
            .on_scroll(cx.listener(Self::scroll))
            .on_drop(cx.listener(Self::drop_files))
            .on_key_down(cx.listener(Self::key_down))
            .on_key_up(cx.listener(Self::key_up))
            .child(
                canvas(
                    move |bounds, window, cx| {
                        measured.update(cx, |view, _| view.place_screen(bounds));
                        window.insert_hitbox(bounds, HitboxBehavior::Normal)
                    },
                    move |bounds, hitbox: Hitbox, window, cx| {
                        window.handle_input(
                            &focus,
                            ElementInputHandler::new(bounds, view.clone()),
                            cx,
                        );
                        window.set_cursor_style(cursor, &hitbox);
                        if let Some(image) = image {
                            // A frame from before a resize keeps its size, so text never stretches.
                            let pixels = image.size(0);
                            let frame = Bounds::new(
                                bounds.origin,
                                size(
                                    px(i32::from(pixels.width) as f32 / scale),
                                    px(i32::from(pixels.height) as f32 / scale),
                                ),
                            );
                            if let Err(error) = window.paint_image(
                                bounds,
                                frame,
                                Default::default(),
                                image,
                                0,
                                false,
                            ) {
                                log::warn!("could not draw T3 Code: {error:#}");
                            }
                        }
                        window.on_mouse_event({
                            let view = view.clone();
                            move |event: &MouseMoveEvent, phase, window, cx| {
                                if phase == DispatchPhase::Bubble && !cx.has_active_drag() {
                                    let view = view.read(cx);
                                    if view.pressed.is_some() || hitbox.is_hovered(window) {
                                        view.mouse_move(event);
                                    }
                                }
                            }
                        });
                        window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                            if phase == DispatchPhase::Bubble {
                                view.update(cx, |view, _| view.mouse_up(event));
                            }
                        });
                    },
                )
                .size_full(),
            )
    }

    fn t3_code_message(&self, s: Scale, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let (message, stopped) = match &self.state {
            T3CodeState::Stopped(reason) => (reason.clone(), true),
            T3CodeState::StartingApp => ("Starting T3 Code…".to_owned(), false),
            _ => ("Opening T3 Code…".to_owned(), false),
        };
        let view = cx.entity();
        status_column()
            .relative()
            .flex_1()
            .justify_center()
            .items_center()
            .gap(s(16.))
            .px(s(24.))
            // The interface gets its size before it loads.
            .child(
                canvas(
                    move |bounds, _, cx| view.update(cx, |view, _| view.place_screen(bounds)),
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .child(
                status_text(s(16.), theme.muted())
                    .text_center()
                    .child(message),
            )
            .when(!stopped, |column| column.child(loading_bar(s, theme)))
            .when(stopped, |column| {
                column.child(
                    outlined_panel_button(panel_button(s, "retry-t3-code", 28.), theme, s(6.))
                        .on_click(
                            cx.listener(|view, _, window, cx| {
                                view.retry(window.scale_factor(), cx)
                            }),
                        )
                        .child("Try again"),
                )
            })
    }

    fn t3_code_title_bar(&self, s: Scale, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        centered_row()
            .id("t3-code-title-bar")
            .flex_none()
            .gap(s(8.))
            .px(s(12.))
            .py(s(6.))
            .border_b_1()
            .border_color(theme.panel_border())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|view, event: &MouseDownEvent, _, cx| {
                    view.frame.grab_to_move(event.position);
                    if event.click_count == 2 {
                        view.maximized = !view.maximized;
                        cx.notify();
                    }
                }),
            )
            .when(!self.maximized, |bar| {
                bar.cursor_grab()
                    .on_drag(T3CodeMoveDrag, |_, _, _, cx| cx.new(|_| EmptyView))
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(s(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("T3 Code"),
            )
            .child(
                outlined_panel_button(panel_button(s, "maximize-t3-code", 24.), theme, s(6.))
                    .on_click(cx.listener(|view, _, _, cx| {
                        view.maximized = !view.maximized;
                        cx.notify();
                    }))
                    .child(if self.maximized {
                        "Restore"
                    } else {
                        "Maximize"
                    }),
            )
            .child(
                outlined_panel_button(panel_button(s, "close-t3-code", 24.), theme, s(6.))
                    .on_click(cx.listener(|view, _, window, cx| view.close(window, cx)))
                    .child("Close"),
            )
    }
}

/// A short bar that moves slowly from side to side while T3 Code loads.
fn loading_bar(s: Scale, theme: StatusTheme) -> impl IntoElement {
    let height = s(3.);
    div()
        .relative()
        .w(s(120.))
        .h(height)
        .rounded(height / 2.)
        .bg(theme.track())
        .child(
            div()
                .absolute()
                .top_0()
                .h_full()
                .w(relative(LOADING_BAR_FRACTION))
                .rounded(height / 2.)
                .bg(theme.muted())
                .with_animation(
                    "t3-code-loading",
                    Animation::new(LOADING_BAR_PERIOD).repeat(),
                    |bar, progress| {
                        let position = ease_in_out(1. - (2. * progress - 1.).abs());
                        bar.left(relative(position * (1. - LOADING_BAR_FRACTION)))
                    },
                ),
        )
}

/// DevTools name of a mouse button, and its bit in the pressed buttons.
fn devtools_button(button: MouseButton) -> Option<(&'static str, u8)> {
    match button {
        MouseButton::Left => Some(("left", 1)),
        MouseButton::Right => Some(("right", 2)),
        MouseButton::Middle => Some(("middle", 4)),
        MouseButton::Navigate(_) => None,
    }
}

impl Render for T3CodeWindowView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let layout = StatusLayout::from_status_window(window);
        let s: Scale = &|value| layout.scale(value);
        let theme = self.theme;
        let viewport = window.viewport_size();
        self.frame.fit(viewport);
        let (origin, size) = if self.maximized {
            (Point::default(), viewport)
        } else {
            (self.frame.origin, self.frame.size)
        };
        let live = matches!(self.state, T3CodeState::Open);
        status_column()
            .id("t3-code-window")
            .absolute()
            .left(origin.x)
            .top(origin.y)
            .w(size.width)
            .h(size.height)
            .occlude()
            .role(Role::Dialog)
            .aria_label("T3 Code")
            .when(!self.maximized, |frame| {
                frame
                    .rounded(s(10.))
                    .border_1()
                    .border_color(theme.panel_border())
            })
            .bg(theme.background())
            .text_color(theme.text())
            .overflow_hidden()
            .on_drag_move(
                cx.listener(move |view, event: &DragMoveEvent<T3CodeMoveDrag>, _, cx| {
                    view.frame.move_to(event.event.position, viewport);
                    cx.notify();
                }),
            )
            .on_drag_move(cx.listener(
                move |view, event: &DragMoveEvent<T3CodeResizeDrag>, _, cx| {
                    view.frame.resize_to(event.event.position, viewport);
                    cx.notify();
                },
            ))
            .child(self.t3_code_title_bar(s, cx))
            .when(live, |frame| frame.child(self.t3_code_screen(cx)))
            .when(!live, |frame| {
                // Without the interface, the keys of the dashboard need the focus here.
                frame
                    .key_context(T3_CODE_KEY_CONTEXT)
                    .track_focus(&self.focus)
                    .child(self.t3_code_message(s, cx))
            })
            .when(!self.maximized, |frame| {
                frame.child(
                    div()
                        .id("t3-code-resize-grip")
                        .absolute()
                        .right_0()
                        .bottom_0()
                        .size(s(16.))
                        .occlude()
                        .cursor(CursorStyle::ResizeUpLeftDownRight)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|view, event: &MouseDownEvent, _, _| {
                                view.frame.grab_to_resize(event.position);
                            }),
                        )
                        .on_drag(T3CodeResizeDrag, |_, _, _, cx| cx.new(|_| EmptyView))
                        .child(
                            div()
                                .absolute()
                                .right(s(4.))
                                .bottom(s(4.))
                                .size(s(8.))
                                .border_r_2()
                                .border_b_2()
                                .border_color(theme.muted()),
                        ),
                )
            })
    }
}

/// Text from input methods. T3 Code keeps the text itself, so this has none to read.
impl EntityInputHandler for T3CodeWindowView {
    fn text_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        None
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: 0..0,
            reversed: false,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.composing
            .as_ref()
            .map(|text| 0..text.encode_utf16().count())
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        if let Some(text) = self.composing.take() {
            self.screen.send("Input.insertText", json!({"text": text}));
        }
    }

    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        _: &mut Context<Self>,
    ) {
        self.composing = None;
        self.screen.send("Input.insertText", json!({"text": text}));
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        selection: Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) {
        let end = text.encode_utf16().count();
        let selection = selection.unwrap_or(end..end);
        self.composing = (!text.is_empty()).then(|| text.to_owned());
        self.screen.send(
            "Input.imeSetComposition",
            json!({
                "text": text,
                "selectionStart": selection.start,
                "selectionEnd": selection.end,
            }),
        );
    }

    /// The composer of T3 Code is at the bottom, so candidates open near it.
    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        Some(Bounds::new(
            point(bounds.center().x, bounds.bottom() - px(120.)),
            size(px(1.), px(20.)),
        ))
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

/// The T3 Code window of a dashboard.
pub(super) struct T3CodeSession {
    pub(super) view: Entity<T3CodeWindowView>,
    /// Whether the window shows. A closed one stays ready for a short time.
    pub(super) open: bool,
    pub(super) _events: gpui::Subscription,
}

/// Progress of a file dialog for T3 Code.
#[derive(Clone, Copy, Default)]
pub(super) enum T3CodeFiles {
    #[default]
    Idle,
    Requested,
    LeavingFullscreen,
    Choosing {
        return_to_fullscreen: bool,
    },
    ReturningToFullscreen,
}

impl T3CodeFiles {
    pub(super) fn finish(&mut self) {
        *self = match self {
            Self::Choosing {
                return_to_fullscreen: true,
            } => Self::ReturningToFullscreen,
            _ => Self::Idle,
        };
    }
}
