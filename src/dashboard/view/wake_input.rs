//! Input on a display that camera sleep turned off.
//!
//! Input can light the display without a person in view of the camera. The
//! dashboard then continues until the next sleep.

use std::{cell::Cell, rc::Rc};

use gpui::{
    App, Context, DispatchPhase, Entity, IntoElement, MouseDownEvent, MouseMoveEvent, Pixels,
    Point, ScrollEvent, Styled as _, Subscription, canvas,
};

use super::StatusView;
use crate::platform::StatusPresence;

/// Last pointer position. Windows also sends mouse moves without movement.
#[derive(Clone, Default)]
pub(super) struct WakePointer(Rc<Cell<Option<Point<Pixels>>>>);

impl WakePointer {
    /// Whether the pointer moved since the last event. The first event has
    /// nothing to compare with.
    fn moved_to(&self, position: Point<Pixels>) -> bool {
        self.0
            .replace(Some(position))
            .is_some_and(|last| last != position)
    }
}

fn light_display(presence: &Entity<StatusPresence>, cx: &mut App) {
    if presence.read(cx).display_asleep() {
        presence.update(cx, |presence, cx| presence.display_lit_by_system(cx));
    }
}

impl StatusView {
    /// Hears pointer input before any other element can stop it.
    pub(super) fn wake_input_layer(&self) -> impl IntoElement + use<> {
        let presence = self.settings.presence.clone();
        let pointer = self.wake_pointer.clone();
        canvas(
            |_, _, _| {},
            move |_, (), window, _| {
                let moved = presence.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture && pointer.moved_to(event.position) {
                        light_display(&moved, cx);
                    }
                });
                let scrolled = presence.clone();
                window.on_mouse_event(move |_: &ScrollEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture {
                        light_display(&scrolled, cx);
                    }
                });
                window.on_mouse_event(move |_: &MouseDownEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture {
                        light_display(&presence, cx);
                    }
                });
            },
        )
        .absolute()
        .size_0()
    }

    pub(super) fn observe_wake_keys(cx: &mut Context<Self>) -> Subscription {
        cx.observe_keystrokes(|view, _, _, cx| light_display(&view.settings.presence, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, px};

    #[test]
    fn only_a_new_pointer_position_is_movement() {
        let pointer = WakePointer::default();
        let moves = [
            (5., false),
            (5., false),
            (6., true),
            (6., false),
            (5., true),
        ];
        for (x, moved) in moves {
            assert_eq!(pointer.moved_to(point(px(x), px(0.))), moved, "{x}");
        }
    }
}
