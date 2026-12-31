//! Position and size of a window that floats inside the dashboard.

use gpui::{Pixels, Point, Size, point};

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
