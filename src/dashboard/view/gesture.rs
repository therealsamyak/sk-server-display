//! The pressed finger or left mouse button: taps, slideshow swipes, and touch
//! scrolling for every scrollable area of the status window.
//!
//! GPUI can turn a touch into scrolling with momentum, but on Linux and Windows
//! it gets no touches: a finger arrives there as the left mouse button. So a
//! vertical drag with that button goes to GPUI as a touch. An element that needs
//! its own drags stops the press, or starts a GPUI drag.

use gpui::{
    App, ClickEvent, Context, DispatchPhase, IntoElement, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, PlatformInput, Point, ScrollEvent, ScrollSource,
    Styled as _, TouchEvent, TouchId, TouchPhase, Window, canvas, px,
};

use super::{StatusView, pages::Slide};
use crate::platform::StatusPresence;

/// Whether the pointer moved too far between press and release for a click.
pub(super) fn click_was_drag(event: &ClickEvent) -> bool {
    let ClickEvent::Mouse(click) = event else {
        return false;
    };
    classify_drag(click.up.position - click.down.position) != DragKind::Tap
}

/// Pointer movement required to classify a press as a drag.
const DRAG_SLOP: Pixels = px(12.);

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Gesture {
    Idle,
    /// Down since this position, and still a possible tap.
    Pressed(Point<Pixels>),
    Scrolling,
    /// Released after a scroll. The content can still move.
    Flung,
    /// A slide follows the pointer.
    Swiping {
        origin: Point<Pixels>,
        offset: Pixels,
    },
    /// A slide moves to its end by itself.
    Sliding(Slide),
}

impl Gesture {
    pub(super) fn is_sliding(self) -> bool {
        matches!(self, Self::Sliding(_))
    }

    /// Whether the page can change without a surprise for a finger on it.
    pub(super) fn is_idle(self) -> bool {
        matches!(self, Self::Idle | Self::Flung)
    }
}

#[derive(Debug, PartialEq)]
enum DragKind {
    Tap,
    Scroll,
    Swipe,
}

fn classify_drag(movement: Point<Pixels>) -> DragKind {
    let (horizontal, vertical) = (movement.x.abs(), movement.y.abs());
    if horizontal.max(vertical) < DRAG_SLOP {
        DragKind::Tap
    } else if vertical >= horizontal {
        DragKind::Scroll
    } else {
        DragKind::Swipe
    }
}

impl StatusView {
    /// Follows the pointer. Paint it below everything else, so that it gets only
    /// the presses and drags that no other element stopped.
    pub(super) fn pointer_layer(cx: &Context<Self>) -> impl IntoElement + use<> {
        let view = cx.entity();
        canvas(
            |_, _, _| {},
            move |_, (), window, _| {
                let pressed = view.clone();
                window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                    pressed.update(cx, |view, cx| {
                        if phase == DispatchPhase::Capture {
                            view.wake_display(cx);
                        } else if event.button == MouseButton::Left {
                            view.press(event.position, window, cx);
                        }
                    });
                });
                let scrolled = view.clone();
                window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture {
                        scrolled.update(cx, |view, cx| {
                            view.wake_display(cx);
                            view.stop_fling_for_wheel(event, window, cx);
                        });
                    }
                });
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    view.update(cx, |view, cx| {
                        if phase == DispatchPhase::Bubble {
                            view.drag(event, window, cx);
                        } else if view.pointer_moved(event.position) {
                            view.wake_display(cx);
                        }
                    });
                });
            },
        )
        .absolute()
        .size_0()
    }

    /// Ends a scroll or a swipe without a click. Paint it above everything else,
    /// so that it gets the release first.
    pub(super) fn pointer_release_layer(cx: &Context<Self>) -> impl IntoElement + use<> {
        let view = cx.entity();
        canvas(
            |_, _, _| {},
            move |_, (), window, _| {
                window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble && event.button == MouseButton::Left {
                        view.update(cx, |view, cx| view.release(event.position, window, cx));
                    }
                });
            },
        )
        .absolute()
        .size_0()
    }

    /// Windows also sends moves without movement. The first one has nothing to
    /// compare with.
    fn pointer_moved(&mut self, position: Point<Pixels>) -> bool {
        let last = self.last_pointer.replace(position);
        last.is_some_and(|last| last != position)
    }

    /// Input can light a display that camera sleep turned off, without a person
    /// in view. The dashboard then continues until the next sleep.
    pub(super) fn wake_display(&self, cx: &mut Context<Self>) {
        let presence = &self.parts.presence;
        if presence.read(cx).display_asleep() {
            presence.update(cx, StatusPresence::display_lit_by_system);
        }
    }

    /// Forgets a press that is no tap, or whose release this window can miss.
    pub(super) fn cancel_press(&mut self, cx: &mut Context<Self>) {
        if matches!(self.gesture, Gesture::Pressed(_) | Gesture::Swiping { .. }) {
            self.gesture = Gesture::Idle;
        }
        cx.notify();
    }

    fn press(&mut self, position: Point<Pixels>, window: &Window, cx: &mut Context<Self>) {
        match self.gesture {
            Gesture::Sliding(_) => return,
            // A press stops content that still moves.
            Gesture::Flung => stop_fling(position, window, cx),
            Gesture::Idle | Gesture::Pressed(_) | Gesture::Scrolling | Gesture::Swiping { .. } => {}
        }
        self.gesture = Gesture::Pressed(position);
    }

    fn drag(&mut self, event: &MouseMoveEvent, window: &Window, cx: &mut Context<Self>) {
        let position = event.position;
        match self.gesture {
            Gesture::Idle | Gesture::Flung | Gesture::Sliding(_) => {}
            // The release was outside the window.
            Gesture::Swiping { offset, .. } if !event.dragging() => {
                self.end_swipe(offset, window, cx);
            }
            Gesture::Scrolling if !event.dragging() => {
                self.gesture = Gesture::Idle;
                send_touches([(TouchPhase::Cancelled, position)], window, cx);
            }
            // The user moves a window or a slideshow tile.
            Gesture::Pressed(_) if !event.dragging() || cx.has_active_drag() => {
                self.cancel_press(cx);
            }
            Gesture::Pressed(origin) => self.start_drag(origin, position, window, cx),
            Gesture::Scrolling => send_touches([(TouchPhase::Moved, position)], window, cx),
            Gesture::Swiping { origin, .. } => {
                let width = window.viewport_size().width;
                let offset = (position.x - origin.x).clamp(-width, width);
                self.gesture = Gesture::Swiping { origin, offset };
                cx.notify();
            }
        }
    }

    fn start_drag(
        &mut self,
        origin: Point<Pixels>,
        position: Point<Pixels>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        match classify_drag(position - origin) {
            DragKind::Tap => {}
            DragKind::Scroll => {
                self.gesture = Gesture::Scrolling;
                let touches = [(TouchPhase::Started, origin), (TouchPhase::Moved, position)];
                send_touches(touches, window, cx);
            }
            DragKind::Swipe if self.slideshow_is_free(cx) => {
                let offset = position.x - origin.x;
                self.gesture = Gesture::Swiping { origin, offset };
                cx.notify();
            }
            DragKind::Swipe => self.cancel_press(cx),
        }
    }

    fn release(&mut self, position: Point<Pixels>, window: &Window, cx: &mut Context<Self>) {
        match self.gesture {
            Gesture::Idle | Gesture::Flung | Gesture::Sliding(_) => return,
            Gesture::Pressed(_) => self.gesture = Gesture::Idle,
            Gesture::Scrolling => {
                self.gesture = Gesture::Flung;
                send_touches([(TouchPhase::Ended, position)], window, cx);
                cx.stop_propagation();
            }
            Gesture::Swiping { offset, .. } => {
                self.end_swipe(offset, window, cx);
                cx.stop_propagation();
            }
        }
        cx.notify();
    }

    /// The wheel stops a fling too, or they move against each other.
    fn stop_fling_for_wheel(
        &mut self,
        event: &ScrollEvent,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if self.gesture == Gesture::Flung && event.source != ScrollSource::Touch {
            self.gesture = Gesture::Idle;
            stop_fling(event.position, window, cx);
        }
    }
}

/// Stops content that still moves after a release, as a finger on it does.
fn stop_fling(position: Point<Pixels>, window: &Window, cx: &mut App) {
    let touches = [TouchPhase::Started, TouchPhase::Cancelled].map(|phase| (phase, position));
    send_touches(touches, window, cx);
}

/// Sends the touches after the current event, because GPUI cannot nest events.
fn send_touches<const COUNT: usize>(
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
    use gpui::point;

    use super::*;

    #[test]
    fn only_a_mostly_vertical_drag_scrolls() {
        for (x, y, kind) in [
            (0., 11., DragKind::Tap),
            (11., -11., DragKind::Tap),
            (0., 12., DragKind::Scroll),
            (5., -40., DragKind::Scroll),
            (12., 12., DragKind::Scroll),
            (12., 0., DragKind::Swipe),
            (-40., 39., DragKind::Swipe),
        ] {
            assert_eq!(classify_drag(point(px(x), px(y))), kind, "{x}, {y}");
        }
    }
}
