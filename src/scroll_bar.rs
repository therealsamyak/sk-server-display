//! Thin bar that shows the position in a scrollable area. It appears during a
//! scroll and fades out after it.

use std::time::{Duration, Instant};

use gpui::{
    Bounds, Hsla, IntoElement, Pixels, ScrollHandle, Styled as _, Task, canvas, fill, point, px,
    size,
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

/// The last movement of one area.
struct ScrollActivity {
    offset: Pixels,
    moved: Option<Instant>,
    /// Draws again when the bar starts to fade.
    _fade: Task<()>,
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
            let activity = window.use_keyed_state(id, cx, |_, _| ScrollActivity {
                offset,
                moved: None,
                _fade: Task::ready(()),
            });
            if activity.read(cx).offset != offset {
                activity.update(cx, |activity, cx| {
                    activity.offset = offset;
                    activity.moved = Some(Instant::now());
                    activity._fade = cx.spawn(async move |activity, cx| {
                        cx.background_executor().timer(SCROLL_BAR_HOLD).await;
                        // An error means that the area is gone.
                        activity.update(cx, |_, cx| cx.notify()).ok();
                    });
                });
            }
            let Some(moved) = activity.read(cx).moved else {
                return;
            };
            let rest = moved.elapsed();
            let opacity = scroll_bar_opacity(rest);
            if opacity <= 0. {
                activity.update(cx, |activity, _| activity.moved = None);
                return;
            }
            if rest >= SCROLL_BAR_HOLD {
                window.request_animation_frame();
            }
            if let Some(bar) = shape.scroll_bar_bounds(&scroll) {
                let color = color.opacity(opacity);
                window.paint_quad(fill(bar, color).corner_radii(shape.width / 2.));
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
    fn the_bar_shows_the_visible_part_from_the_first_to_the_last_row() {
        let span = |scrolled| scroll_bar_span(px(100.), px(300.), px(scrolled), px(10.));
        assert_eq!(span(0.), Some((px(0.), px(25.))));
        assert_eq!(span(150.), Some((px(37.5), px(25.))));
        assert_eq!(span(300.), Some((px(75.), px(25.))));
    }

    #[test]
    fn a_long_list_keeps_a_visible_bar_and_a_short_one_has_none() {
        let long = scroll_bar_span(px(100.), px(99_900.), px(99_900.), px(24.));
        assert_eq!(long, Some((px(76.), px(24.))));
        assert_eq!(scroll_bar_span(px(100.), px(0.5), px(0.), px(24.)), None);
    }

    #[test]
    fn the_bar_stays_and_then_fades() {
        assert_eq!(scroll_bar_opacity(Duration::ZERO), 1.);
        assert_eq!(scroll_bar_opacity(SCROLL_BAR_HOLD), 1.);
        let half = scroll_bar_opacity(SCROLL_BAR_HOLD + SCROLL_BAR_FADE / 2);
        assert!((half - 0.5).abs() < 0.01);
        assert_eq!(scroll_bar_opacity(SCROLL_BAR_HOLD + SCROLL_BAR_FADE), 0.);
    }
}
