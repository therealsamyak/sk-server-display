//! Thin bar that shows the position in a scrollable area. It appears during a
//! scroll and fades out after it.

use std::time::{Duration, Instant};

use gpui::{
    Bounds, Hsla, IntoElement, Pixels, ScrollHandle, Styled as _, canvas, fill, point, px, size,
};

/// Time that the bar stays after the last movement.
const SCROLL_BAR_HOLD: Duration = Duration::from_millis(800);
/// Time for the bar to fade out after that.
const SCROLL_BAR_FADE: Duration = Duration::from_millis(250);

/// Size and place of a bar beside the right edge of its area.
#[derive(Clone, Copy)]
pub(crate) struct ScrollBarShape {
    /// From the right edge of the area to the left edge of the bar. A negative
    /// value puts the bar in the area.
    pub(crate) offset: Pixels,
    pub(crate) width: Pixels,
    pub(crate) min_height: Pixels,
}

impl ScrollBarShape {
    /// Where the bar is now, or `None` for content that fits.
    pub(crate) fn scroll_bar_bounds(self, scroll: &ScrollHandle) -> Option<Bounds<Pixels>> {
        let area = scroll.bounds();
        let (top, height) = scroll_bar_span(
            area.size.height,
            scroll.max_offset().y,
            -scroll.offset().y,
            self.min_height,
        )?;
        Some(Bounds::new(
            point(area.right() + self.offset, area.top() + top),
            size(self.width, height),
        ))
    }
}

/// Top and height of the bar in an area with this visible and hidden height.
fn scroll_bar_span(
    visible: Pixels,
    hidden: Pixels,
    scrolled: Pixels,
    min_height: Pixels,
) -> Option<(Pixels, Pixels)> {
    // Layout rounding can leave part of a pixel.
    if hidden <= px(1.) {
        return None;
    }
    let height = (visible * (visible / (visible + hidden)))
        .max(min_height)
        .min(visible);
    Some((
        (visible - height) * (scrolled / hidden).clamp(0., 1.),
        height,
    ))
}

/// How visible the bar is this long after the last movement.
fn scroll_bar_opacity(rest: Duration) -> f32 {
    let faded = rest.saturating_sub(SCROLL_BAR_HOLD).as_secs_f32() / SCROLL_BAR_FADE.as_secs_f32();
    (1. - faded).max(0.)
}

/// Bar for the area that `scroll` tracks. Add it beside the area, after it, so that
/// it reads the size of the same frame. `id` must be unique in the parent.
pub(crate) fn scroll_bar(
    id: &'static str,
    scroll: &ScrollHandle,
    shape: ScrollBarShape,
    color: Hsla,
) -> impl IntoElement {
    let scroll = scroll.clone();
    canvas(
        |_, _, _| {},
        move |_, (), window, cx| {
            let offset = scroll.offset().y;
            // The last offset, and when it changed.
            let last = window.use_keyed_state(id, cx, |_, _| (offset, None::<Instant>));
            last.update(cx, |(last, moved), _| {
                if *last != offset {
                    (*last, *moved) = (offset, Some(Instant::now()));
                }
            });
            let rest = last.read(cx).1.map(|moved| moved.elapsed());
            let opacity = rest.map_or(0., scroll_bar_opacity);
            if opacity > 0.
                && let Some(bar) = shape.scroll_bar_bounds(&scroll)
            {
                window.request_animation_frame();
                let bar = fill(bar, color.opacity(opacity));
                window.paint_quad(bar.corner_radii(shape.width / 2.));
            }
        },
    )
    .absolute()
    .size_0()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bar_shows_the_visible_part_and_has_a_minimum_height() {
        for (hidden, scrolled, expected) in [
            (300., 0., Some((0., 25.))),
            (300., 150., Some((37.5, 25.))),
            (300., 300., Some((75., 25.))),
            (99_900., 99_900., Some((76., 24.))),
            (0.5, 0., None),
        ] {
            let span = scroll_bar_span(px(100.), px(hidden), px(scrolled), px(24.));
            assert_eq!(span, expected.map(|(top, height)| (px(top), px(height))));
        }
    }

    #[test]
    fn the_bar_stays_and_then_fades() {
        let faded = SCROLL_BAR_HOLD + SCROLL_BAR_FADE;
        for (rest, opacity) in [(Duration::ZERO, 1.), (SCROLL_BAR_HOLD, 1.), (faded, 0.)] {
            assert_eq!(scroll_bar_opacity(rest), opacity);
        }
    }
}
