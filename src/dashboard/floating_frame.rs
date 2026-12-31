//! Position and size of a window that floats inside the dashboard.

use gpui::{
    Context, CursorStyle, Div, DragMoveEvent, EmptyView, EntityId, Hsla, MouseButton,
    MouseDownEvent, Pixels, Point, Size, Stateful, div, point, prelude::*,
};

use super::{
    elements::{centered_row, status_column},
    theme::{Scale, StatusTheme},
};

/// A drag of a floating window. All open windows see it, so it names its own.
#[derive(Clone, Copy)]
struct FrameDrag {
    window: EntityId,
    kind: FrameDragKind,
}

#[derive(Clone, Copy)]
enum FrameDragKind {
    Move,
    Resize,
}

/// A view that floats inside the dashboard. The user can move and resize it.
pub(super) trait FloatingWindow: Sized + 'static {
    fn frame(&mut self) -> &mut FloatingFrame;

    /// Whether a drag of the title bar moves the window.
    fn can_move(&self) -> bool {
        true
    }

    /// The window at its place, without content.
    fn floating_window(
        &mut self,
        id: &'static str,
        viewport: Size<Pixels>,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let window = cx.entity_id();
        let frame = self.frame();
        frame.fit(viewport);
        status_column()
            .id(id)
            .absolute()
            .left(frame.origin.x)
            .top(frame.origin.y)
            .w(frame.size.width)
            .h(frame.size.height)
            .occlude()
            .overflow_hidden()
            .on_drag_move(
                cx.listener(move |view, event: &DragMoveEvent<FrameDrag>, _, cx| {
                    let drag = *event.drag(cx);
                    if drag.window != window {
                        return;
                    }
                    let pointer = event.event.position;
                    match drag.kind {
                        FrameDragKind::Move => view.frame().move_to(pointer, viewport),
                        FrameDragKind::Resize => view.frame().resize_to(pointer, viewport),
                    }
                    cx.notify();
                }),
            )
    }

    /// The bar that moves the window.
    fn title_bar_row(
        &self,
        id: &'static str,
        s: Scale,
        theme: StatusTheme,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let row = centered_row()
            .id(id)
            .flex_none()
            .px(s(12.))
            .border_b_1()
            .border_color(theme.panel_border())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|view, event: &MouseDownEvent, _, _| {
                    view.frame().grab_to_move(event.position);
                }),
            );
        row.when(self.can_move(), |row| {
            starts_drag(row.cursor_grab(), FrameDragKind::Move, cx)
        })
    }

    /// The corner that resizes the window.
    fn resize_grip(
        id: &'static str,
        size: Pixels,
        corner: Pixels,
        color: Hsla,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let mark = div()
            .absolute()
            .right(size / 4.)
            .bottom(size / 4.)
            .size(corner)
            .border_r_2()
            .border_b_2()
            .border_color(color);
        let grip = div()
            .id(id)
            .absolute()
            .right_0()
            .bottom_0()
            .size(size)
            .occlude()
            .cursor(CursorStyle::ResizeUpLeftDownRight)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|view, event: &MouseDownEvent, _, _| {
                    view.frame().grab_to_resize(event.position);
                }),
            )
            .child(mark);
        starts_drag(grip, FrameDragKind::Resize, cx)
    }
}

fn starts_drag<V: 'static>(
    element: Stateful<Div>,
    kind: FrameDragKind,
    cx: &Context<V>,
) -> Stateful<Div> {
    let window = cx.entity_id();
    element.on_drag(FrameDrag { window, kind }, |_, _, _, cx| {
        cx.new(|_| EmptyView)
    })
}

pub(super) struct FloatingFrame {
    /// Place and size on screen, which always fit the dashboard.
    pub(super) origin: Point<Pixels>,
    pub(super) size: Size<Pixels>,
    /// Place and size that the user chose. They return when a small dashboard
    /// grows, for example after it leaves and enters fullscreen.
    chosen: (Point<Pixels>, Size<Pixels>),
    min_size: Size<Pixels>,
    /// Pointer offset from the dragged corner when a move or resize starts.
    grab: Point<Pixels>,
}

impl FloatingFrame {
    /// Centers a frame that covers `fraction` of each side of the dashboard.
    pub(super) fn centered(fraction: f32, min_size: Size<Pixels>, viewport: Size<Pixels>) -> Self {
        let size = viewport.map(|side| side * fraction).max(&min_size);
        let size = size.min(&viewport);
        let origin = point(
            (viewport.width - size.width) / 2.,
            (viewport.height - size.height) / 2.,
        );
        Self {
            origin,
            size,
            chosen: (origin, size),
            min_size,
            grab: Point::default(),
        }
    }

    pub(super) fn grab_to_move(&mut self, pointer: Point<Pixels>) {
        self.grab = pointer - self.origin;
    }

    pub(super) fn grab_to_resize(&mut self, pointer: Point<Pixels>) {
        self.grab = pointer - self.origin - Point::from(self.size);
    }

    pub(super) fn move_to(&mut self, pointer: Point<Pixels>, viewport: Size<Pixels>) {
        self.choose(pointer - self.grab, self.size, viewport);
    }

    pub(super) fn resize_to(&mut self, pointer: Point<Pixels>, viewport: Size<Pixels>) {
        let corner = (pointer - self.grab).min(&Point::from(viewport));
        let size = corner - self.origin;
        self.choose(self.origin, Size::new(size.x, size.y), viewport);
    }

    fn choose(&mut self, origin: Point<Pixels>, size: Size<Pixels>, viewport: Size<Pixels>) {
        self.chosen = (origin, size);
        self.fit(viewport);
        self.chosen = (self.origin, self.size);
    }

    /// Keeps the frame inside a dashboard whose size may have changed.
    pub(super) fn fit(&mut self, viewport: Size<Pixels>) {
        let (origin, size) = self.chosen;
        self.size = size.max(&self.min_size).min(&viewport);
        let room = Point::from(viewport) - Point::from(self.size);
        self.origin = origin.min(&room).max(&Point::default());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{px, size};

    #[test]
    fn frame_recovers_its_minimum_size_when_the_dashboard_grows() {
        let min_size = size(px(520.), px(360.));
        let small = size(px(310.), px(210.));
        let mut frame = FloatingFrame::centered(0.5, min_size, small);
        assert_eq!(frame.size, small);
        frame.fit(size(px(1200.), px(800.)));
        assert_eq!(frame.size, min_size);
    }

    #[test]
    fn frame_returns_to_its_place_after_a_small_dashboard() {
        let large = size(px(1920.), px(1080.));
        let mut frame = FloatingFrame::centered(0.5, size(px(520.), px(360.)), large);
        frame.grab_to_move(frame.origin);
        frame.move_to(point(px(900.), px(500.)), large);
        let chosen = (frame.origin, frame.size);
        frame.fit(size(px(800.), px(500.)));
        assert_ne!((frame.origin, frame.size), chosen);
        frame.fit(large);
        assert_eq!((frame.origin, frame.size), chosen);
    }
}
