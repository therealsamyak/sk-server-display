//! Sends touches on Wayland to the status window as the left mouse button, as
//! Windows does by itself. `view/touch_scroll.rs` turns its drags into scrolling.

use gpui::{
    AnyWindowHandle, App, Context, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, PlatformInput, Point, Subscription, Task, point, px,
};

use super::StatusDisplayApp;
use crate::platform::wayland_touch::{
    TouchSurface, WaylandTouch, WaylandTouchThread, read_wayland_touches,
};

/// Reads touches until it is dropped.
pub(super) struct TouchInput {
    _thread: WaylandTouchThread,
    _task: Task<()>,
    _quit: Subscription,
}

impl StatusDisplayApp {
    /// Starts to read touches with the first window. Later windows share it.
    pub(super) fn start_touch_input(&mut self, window: AnyWindowHandle, cx: &mut Context<Self>) {
        if self.touch_input.is_some() {
            return;
        }
        let reader = window.update(cx, |_, window, _| read_wayland_touches(window));
        let (thread, touches) = match reader.and_then(|reader| reader) {
            Ok(Some(reader)) => reader,
            Ok(None) => return,
            Err(error) => {
                log::warn!("cannot read touches: {error:#}");
                return;
            }
        };
        self.touch_input = Some(TouchInput {
            _thread: thread,
            _task: cx.spawn(async move |_, cx| {
                let mut pointer = TouchPointer::default();
                while let Ok(touch) = touches.recv().await {
                    cx.update(|cx| pointer.follow_touch(touch, cx));
                }
            }),
            // GPUI closes its connection after this.
            _quit: cx.on_app_quit(|app, _| {
                app.touch_input = None;
                async {}
            }),
        });
    }
}

/// The first finger on the window. Others do nothing until it is up.
#[derive(Default)]
struct TouchPointer(Option<PressedFinger>);

#[derive(Clone, Copy)]
struct PressedFinger {
    finger: i32,
    window: AnyWindowHandle,
    position: Point<Pixels>,
}

impl TouchPointer {
    fn follow_touch(&mut self, touch: WaylandTouch, cx: &mut App) {
        match touch {
            WaylandTouch::Down {
                surface,
                finger,
                position,
            } => {
                if self.0.is_some() {
                    return;
                }
                let Some(window) = window_of_surface(surface, cx) else {
                    return;
                };
                self.0 = Some(PressedFinger {
                    finger,
                    window,
                    position,
                });
                let press = PlatformInput::MouseDown(MouseDownEvent {
                    button: MouseButton::Left,
                    position,
                    modifiers: Modifiers::default(),
                    click_count: 1,
                    first_mouse: false,
                });
                send_input(window, [pointer_move(position, None), press], cx);
            }
            WaylandTouch::Motion { finger, position } => {
                if let Some(pressed) = self.0.as_mut().filter(|pressed| pressed.finger == finger) {
                    pressed.position = position;
                    let drag = pointer_move(position, Some(MouseButton::Left));
                    send_input(pressed.window, [drag], cx);
                }
            }
            WaylandTouch::Up { finger } => {
                if let Some(pressed) = self.0.take_if(|pressed| pressed.finger == finger) {
                    send_input(pressed.window, [release(pressed.position)], cx);
                }
            }
            WaylandTouch::Cancel => {
                if let Some(pressed) = self.0.take() {
                    // A release outside the window selects nothing.
                    let outside = point(px(-1.), px(-1.));
                    let events = [pointer_move(outside, None), release(outside)];
                    send_input(pressed.window, events, cx);
                }
            }
        }
    }
}

fn window_of_surface(surface: TouchSurface, cx: &mut App) -> Option<AnyWindowHandle> {
    cx.windows().into_iter().find(|window| {
        let found = window.update(cx, |_, window, _| TouchSurface::of_window(window));
        found.is_ok_and(|found| found == Some(surface))
    })
}

fn pointer_move(position: Point<Pixels>, pressed_button: Option<MouseButton>) -> PlatformInput {
    PlatformInput::MouseMove(MouseMoveEvent {
        position,
        pressed_button,
        modifiers: Modifiers::default(),
    })
}

fn release(position: Point<Pixels>) -> PlatformInput {
    PlatformInput::MouseUp(MouseUpEvent {
        button: MouseButton::Left,
        position,
        modifiers: Modifiers::default(),
        click_count: 1,
    })
}

fn send_input<const COUNT: usize>(
    window: AnyWindowHandle,
    events: [PlatformInput; COUNT],
    cx: &mut App,
) {
    for event in events {
        // One update for each event, so that GPUI handles its effects before the next one.
        let sent = window.update(cx, |_, window, cx| {
            window.dispatch_event(event, cx);
        });
        if let Err(error) = sent {
            log::debug!("the window closed during a touch: {error:#}");
            return;
        }
    }
}
