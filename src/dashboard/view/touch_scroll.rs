//! Touch scrolling for every scrollable area of the status window.
//!
//! GPUI can turn a touch into scrolling with momentum, but on Linux and Windows
//! it gets no touches: a finger arrives there as the left mouse button. So a
//! vertical drag with that button goes to GPUI as a touch. An element that needs
//! its own drags stops the press, or starts a GPUI drag.

use std::{cell::Cell, rc::Rc};

use gpui::{
    App, DispatchPhase, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    Pixels, PlatformInput, Point, ScrollEvent, ScrollSource, Styled as _, TouchEvent, TouchId,
    TouchPhase, Window, canvas,
};

use super::slideshow_swipe::SWIPE_SLOP;

/// What the pressed finger or left button does.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum ScrollPress {
    #[default]
    Released,
    /// Down since this position, and still a possible tap.
    Pressed(Point<Pixels>),
    Scrolling,
    /// Released after a scroll. The content can still move.
    Flung,
}

/// Whether a movement from the press is still a tap, a vertical scroll, or a
/// drag that something else handles.
#[derive(Debug, PartialEq)]
enum DragKind {
    Tap,
    Scroll,
    Other,
}

fn classify_drag(movement: Point<Pixels>) -> DragKind {
    let (horizontal, vertical) = (movement.x.abs(), movement.y.abs());
    if horizontal.max(vertical) < SWIPE_SLOP {
        DragKind::Tap
    } else if vertical >= horizontal {
        DragKind::Scroll
    } else {
        DragKind::Other
    }
}

/// Turns vertical drags in the status window into touch scrolling.
#[derive(Clone, Default)]
pub(super) struct TouchScroll(Rc<Cell<ScrollPress>>);

impl TouchScroll {
    /// Forgets the press, because a new window gets no release for it.
    pub(super) fn reset(&self) {
        self.0.take();
    }

    /// Follows presses and drags. Paint it below everything else, so that it gets
    /// only the events that no other element stopped.
    pub(super) fn touch_drag_layer(&self) -> impl IntoElement + use<> {
        let press = self.0.clone();
        canvas(
            |_, _, _| {},
            move |_, (), window, _| {
                let pressed = press.clone();
                window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble || event.button != MouseButton::Left {
                        return;
                    }
                    // A press stops content that still moves.
                    match pressed.replace(ScrollPress::Pressed(event.position)) {
                        ScrollPress::Flung => stop_fling(event.position, window, cx),
                        ScrollPress::Scrolling => send_scroll_touches(
                            [(TouchPhase::Cancelled, event.position)],
                            window,
                            cx,
                        ),
                        ScrollPress::Released | ScrollPress::Pressed(_) => {}
                    }
                });
                let flung = press.clone();
                window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
                    // The wheel stops it too, or they move against each other.
                    if phase == DispatchPhase::Capture
                        && event.source != ScrollSource::Touch
                        && flung.get() == ScrollPress::Flung
                    {
                        flung.set(ScrollPress::Released);
                        stop_fling(event.position, window, cx);
                    }
                });
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble {
                        follow_drag(&press, event, window, cx);
                    }
                });
            },
        )
        .absolute()
        .size_0()
    }

    /// Ends a scroll without a click. Paint it above everything else, so that it
    /// gets the release first.
    pub(super) fn touch_release_layer(&self) -> impl IntoElement + use<> {
        let press = self.0.clone();
        canvas(
            |_, _, _| {},
            move |_, (), window, _| {
                window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble || event.button != MouseButton::Left {
                        return;
                    }
                    if press.get() == ScrollPress::Scrolling {
                        press.set(ScrollPress::Flung);
                        send_scroll_touches([(TouchPhase::Ended, event.position)], window, cx);
                        cx.stop_propagation();
                    } else if press.get() != ScrollPress::Flung {
                        press.set(ScrollPress::Released);
                    }
                });
            },
        )
        .absolute()
        .size_0()
    }
}

fn follow_drag(
    press: &Cell<ScrollPress>,
    event: &MouseMoveEvent,
    window: &mut Window,
    cx: &mut App,
) {
    match press.get() {
        // The release was outside the window.
        ScrollPress::Pressed(_) if !event.dragging() => press.set(ScrollPress::Released),
        ScrollPress::Scrolling if !event.dragging() => {
            press.set(ScrollPress::Released);
            send_scroll_touches([(TouchPhase::Cancelled, event.position)], window, cx);
        }
        // The user moves a window or a slideshow tile.
        ScrollPress::Pressed(_) if cx.has_active_drag() => press.set(ScrollPress::Released),
        ScrollPress::Pressed(origin) => match classify_drag(event.position - origin) {
            DragKind::Tap => {}
            DragKind::Other => press.set(ScrollPress::Released),
            DragKind::Scroll => {
                press.set(ScrollPress::Scrolling);
                send_scroll_touches(
                    [
                        (TouchPhase::Started, origin),
                        (TouchPhase::Moved, event.position),
                    ],
                    window,
                    cx,
                );
            }
        },
        ScrollPress::Scrolling => {
            send_scroll_touches([(TouchPhase::Moved, event.position)], window, cx);
        }
        ScrollPress::Released | ScrollPress::Flung => {}
    }
}

/// Stops content that still moves after a release, as a finger on it does.
fn stop_fling(position: Point<Pixels>, window: &Window, cx: &mut App) {
    let touches = [TouchPhase::Started, TouchPhase::Cancelled].map(|phase| (phase, position));
    send_scroll_touches(touches, window, cx);
}

/// Sends the touches after the current event, because GPUI cannot nest events.
fn send_scroll_touches<const COUNT: usize>(
    touches: [(TouchPhase, Point<Pixels>); COUNT],
    window: &Window,
    cx: &mut App,
) {
    window.defer(cx, move |window, cx| {
        for (phase, position) in touches {
            let touch = TouchEvent {
                id: TouchId::default(),
                phase,
                position,
                ..Default::default()
            };
            window.dispatch_event(PlatformInput::Touch(touch), cx);
        }
    });
}

#[cfg(test)]
mod tests {
    use gpui::{point, px};

    use super::*;

    #[test]
    fn only_a_mostly_vertical_drag_scrolls() {
        for (x, y, kind) in [
            (0., 11., DragKind::Tap),
            (11., -11., DragKind::Tap),
            (0., 12., DragKind::Scroll),
            (5., -40., DragKind::Scroll),
            (12., 12., DragKind::Scroll),
            (12., 0., DragKind::Other),
            (-40., 39., DragKind::Other),
        ] {
            assert_eq!(classify_drag(point(px(x), px(y))), kind, "{x}, {y}");
        }
    }
}
