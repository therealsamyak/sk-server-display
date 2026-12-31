//! T3 Code window: the installed T3 Code interface in a movable and resizable
//! window inside the dashboard. See [`crate::t3_code`] for its source.

mod keys;

use std::{ops::Range, sync::Arc, time::Duration};

use gpui::{
    Animation, AnimationExt as _, App, Bounds, ClipboardEntry, ClipboardItem, Context, Corners,
    CursorStyle, DevicePixels, DispatchPhase, DragMoveEvent, ElementInputHandler, EmptyView,
    Entity, EntityInputHandler, EventEmitter, ExternalPaths, FocusHandle, FontWeight, Hitbox,
    HitboxBehavior, IntoElement, KeyBinding, KeyDownEvent, KeyUpEvent, Modifiers, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, NoAction, PathPromptOptions, Pixels, Point,
    Render, RenderImage, Role, ScrollEvent, Size, Task, UTF16Selection, Window, canvas, div,
    ease_in_out, point, prelude::*, px, relative, size,
};

use self::keys::{devtools_key_down, devtools_modifiers};
use crate::{
    dashboard::{
        elements::{centered_row, outlined_panel_button, panel_button, status_column, status_text},
        floating_frame::FloatingFrame,
        theme::{Scale, StatusLayout, StatusTheme},
    },
    t3_code::{
        Command, FileRequest, KeyInput, KeyInputType, MouseInput, MouseInputButton, MouseInputType,
        T3Screen, T3ScreenEvent, T3ScreenState,
    },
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

pub(super) struct T3CodeWindowView {
    focus: FocusHandle,
    /// Gets the focus back when this window closes.
    dashboard_focus: FocusHandle,
    theme: StatusTheme,
    frame: FloatingFrame,
    maximized: bool,
    state: T3ScreenState,
    screen: T3Screen,
    cursor: CursorStyle,
    /// Bounds of the interface in the dashboard.
    bounds: Bounds<Pixels>,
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
        cx.on_release(|view, cx| view.set_state(T3ScreenState::Loading, cx))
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
            state: T3ScreenState::Loading,
            screen,
            cursor: CursorStyle::Arrow,
            bounds: Bounds::default(),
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
        self.set_state(T3ScreenState::Loading, cx);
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
            view.update(cx, |_, cx| cx.emit(T3CodeWindowEvent::Ended))
                .ok();
        }));
        cx.emit(T3CodeWindowEvent::Closed);
    }

    /// Opens the window again after [`Self::close`].
    pub(super) fn reopen(&mut self, window: &Window, cx: &mut Context<Self>) {
        self._end = None;
        let scale = window.scale_factor();
        if matches!(self.state, T3ScreenState::Stopped(_)) || self.screen.scale() != scale {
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
            T3ScreenEvent::Changed(state) => self.set_state(state, cx),
            // The user can close the window again before this arrives.
            T3ScreenEvent::ServerGone if self._end.is_some() => cx.emit(T3CodeWindowEvent::Ended),
            T3ScreenEvent::ServerGone => self.retry(self.screen.scale(), cx),
            T3ScreenEvent::CursorChanged(cursor) => self.cursor = cursor,
            T3ScreenEvent::TextCopied(text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
            }
            T3ScreenEvent::LinkOpened(link) => cx.open_url(&link),
            T3ScreenEvent::FilesRequested(request) => {
                self.file_request = Some(request);
                cx.emit(T3CodeWindowEvent::FilesRequested);
            }
        }
        cx.notify();
    }

    /// Changes the state, and releases the texture of the frame that it replaces.
    fn set_state(&mut self, state: T3ScreenState, cx: &mut App) {
        if let T3ScreenState::Live(old) = std::mem::replace(&mut self.state, state) {
            cx.drop_image(old, None);
        }
    }

    /// Sends the size of the interface to T3 Code, also before it loads.
    fn place_screen(&mut self, bounds: Bounds<Pixels>) {
        self.bounds = bounds;
        let length = |length: Pixels| f32::from(length).round().max(1.) as u32;
        self.screen
            .resize((length(bounds.size.width), length(bounds.size.height)));
    }

    fn send_mouse(&self, position: Point<Pixels>, modifiers: Modifiers, input: MouseInput) {
        let position = position - self.bounds.origin;
        self.screen.send(Command::Mouse(MouseInput {
            x: position.x.into(),
            y: position.y.into(),
            modifiers: devtools_modifiers(modifiers),
            ..input
        }));
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some((button, buttons)) = devtools_button(event.button) else {
            return;
        };
        self.focus_t3_code(window, cx);
        self.pressed = Some((event.button, event.click_count));
        let input = MouseInput {
            r#type: MouseInputType::Pressed,
            button,
            buttons,
            click_count: event.click_count,
            ..MouseInput::default()
        };
        self.send_mouse(event.position, event.modifiers, input);
        cx.stop_propagation();
    }

    fn mouse_move(&self, event: &MouseMoveEvent) {
        let (button, buttons) = self
            .pressed
            .and_then(|(button, _)| devtools_button(button))
            .unwrap_or_default();
        let input = MouseInput {
            button,
            buttons,
            ..MouseInput::default()
        };
        self.send_mouse(event.position, event.modifiers, input);
    }

    fn mouse_up(&mut self, event: &MouseUpEvent) {
        let released = self.pressed.take_if(|(button, _)| *button == event.button);
        if let Some((button, click_count)) = released
            && let Some((button, _)) = devtools_button(button)
        {
            let input = MouseInput {
                r#type: MouseInputType::Released,
                button,
                click_count,
                ..MouseInput::default()
            };
            self.send_mouse(event.position, event.modifiers, input);
        }
    }

    fn scroll(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let delta = event.delta.pixel_delta(WHEEL_LINE);
        let input = MouseInput {
            r#type: MouseInputType::Wheel,
            delta_x: -f32::from(delta.x),
            delta_y: -f32::from(delta.y),
            ..MouseInput::default()
        };
        self.send_mouse(event.position, event.modifiers, input);
        cx.stop_propagation();
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        if key.key == "v" && key.modifiers.secondary(cx) && !key.modifiers.alt {
            self.paste_clipboard(cx);
        } else if let Some(input) = devtools_key_down(key, event.is_held) {
            self.screen.send(Command::Key(input));
        } else {
            // An input method may still turn this key into text.
            return;
        }
        window.prevent_default();
        cx.stop_propagation();
    }

    fn key_up(&mut self, event: &KeyUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(input) = devtools_key_down(&event.keystroke, false) {
            self.screen.send(Command::Key(KeyInput {
                r#type: KeyInputType::KeyUp,
                text: None,
                ..input
            }));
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
            view.update(cx, |view, cx| {
                match chosen {
                    Ok(Ok(Some(files))) => view.screen.attach_files(request, files),
                    Ok(Err(error)) => log::warn!("could not open the file dialog: {error:#}"),
                    // The user closed the dialog.
                    Ok(Ok(None)) | Err(_) => {}
                }
                cx.emit(T3CodeWindowEvent::FilesChosen);
            })
            .ok();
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
            ClipboardEntry::String(_) | ClipboardEntry::ExternalPaths(_) => None,
        });
        self.screen.paste(item.text().as_deref(), image);
    }

    /// The interface with its newest frame and the input that it gets, or a message
    /// until it is live.
    fn t3_code_screen(&self, s: Scale, cx: &mut Context<Self>) -> impl IntoElement {
        let frame = match &self.state {
            T3ScreenState::Live(frame) => Some(frame.clone()),
            T3ScreenState::StartingApp | T3ScreenState::Loading | T3ScreenState::Stopped(_) => None,
        };
        let view = cx.entity();
        let measured = view.clone();
        div()
            .id("t3-code-screen")
            // The keys of the dashboard need the focus here, also without the interface.
            .key_context(T3_CODE_KEY_CONTEXT)
            .track_focus(&self.focus)
            .relative()
            .flex_1()
            .min_h_0()
            .when(frame.is_some(), |screen| {
                screen
                    .on_any_mouse_down(cx.listener(Self::mouse_down))
                    .on_scroll(cx.listener(Self::scroll))
                    .on_drop(cx.listener(Self::drop_files))
                    .on_key_down(cx.listener(Self::key_down))
                    .on_key_up(cx.listener(Self::key_up))
            })
            .when(frame.is_none(), |screen| {
                screen.child(self.t3_code_message(s, cx))
            })
            .child(
                canvas(
                    move |bounds, window, cx| {
                        measured.update(cx, |view, _| view.place_screen(bounds));
                        window.insert_hitbox(bounds, HitboxBehavior::Normal)
                    },
                    move |bounds, hitbox, window, cx| {
                        if let Some(frame) = frame {
                            paint_interface(&view, frame, bounds, hitbox, window, cx);
                        }
                    },
                )
                .absolute()
                .inset_0(),
            )
    }

    fn t3_code_message(&self, s: Scale, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let message = match &self.state {
            T3ScreenState::Stopped(reason) => reason.clone(),
            T3ScreenState::StartingApp => "Starting T3 Code…".to_owned(),
            T3ScreenState::Loading | T3ScreenState::Live(_) => "Opening T3 Code…".to_owned(),
        };
        let progress = if matches!(self.state, T3ScreenState::Stopped(_)) {
            outlined_panel_button(panel_button(s, "retry-t3-code", 28.), theme, s(6.))
                .on_click(cx.listener(|view, _, window, cx| view.retry(window.scale_factor(), cx)))
                .child("Try again")
                .into_any_element()
        } else {
            loading_bar(s, theme).into_any_element()
        };
        status_column()
            .size_full()
            .justify_center()
            .items_center()
            .gap(s(16.))
            .px(s(24.))
            .child(
                status_text(s(16.), theme.muted())
                    .text_center()
                    .child(message),
            )
            .child(progress)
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

/// Draws a frame of the interface, and listens for the input that can leave its bounds.
fn paint_interface(
    view: &Entity<T3CodeWindowView>,
    image: Arc<RenderImage>,
    bounds: Bounds<Pixels>,
    hitbox: Hitbox,
    window: &mut Window,
    cx: &mut App,
) {
    let T3CodeWindowView {
        focus,
        cursor,
        screen,
        ..
    } = view.read(cx);
    let (focus, scale) = (focus.clone(), screen.scale());
    window.set_cursor_style(*cursor, &hitbox);
    window.handle_input(&focus, ElementInputHandler::new(bounds, view.clone()), cx);
    // A frame from before a resize keeps its size, so text never stretches.
    let length = |length: DevicePixels| px(i32::from(length) as f32 / scale);
    let frame = Bounds::new(bounds.origin, image.size(0).map(length));
    if let Err(error) = window.paint_image(bounds, frame, Corners::default(), image, 0, false) {
        log::warn!("could not draw T3 Code: {error:#}");
    }
    window.on_mouse_event({
        let view = view.clone();
        move |event: &MouseMoveEvent, phase, window, cx| {
            let view = view.read(cx);
            if phase == DispatchPhase::Bubble
                && !cx.has_active_drag()
                && (view.pressed.is_some() || hitbox.is_hovered(window))
            {
                view.mouse_move(event);
            }
        }
    });
    let view = view.clone();
    window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
        if phase == DispatchPhase::Bubble {
            view.update(cx, |view, _| view.mouse_up(event));
        }
    });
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
fn devtools_button(button: MouseButton) -> Option<(MouseInputButton, u8)> {
    match button {
        MouseButton::Left => Some((MouseInputButton::Left, 1)),
        MouseButton::Right => Some((MouseInputButton::Right, 2)),
        MouseButton::Middle => Some((MouseInputButton::Middle, 4)),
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
            .child(self.t3_code_screen(s, cx))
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
            self.screen.send(Command::InsertText { text });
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
        let text = text.to_owned();
        self.screen.send(Command::InsertText { text });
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
        self.screen.send(Command::ComposeText {
            text: text.to_owned(),
            selection_start: selection.start,
            selection_end: selection.end,
        });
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
        let left_fullscreen = matches!(
            self,
            Self::Choosing {
                return_to_fullscreen: true
            }
        );
        *self = if left_fullscreen {
            Self::ReturningToFullscreen
        } else {
            Self::Idle
        };
    }
}
