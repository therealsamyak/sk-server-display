//! Smooth daily token lines, one filled series per provider.

use std::{cell::Cell, cmp::Reverse, rc::Rc};

use gpui::{
    Bounds, Div, Hsla, MouseDownEvent, MouseMoveEvent, PathBuilder, Pixels, Point, Window, canvas,
    div, fill, point, prelude::*, px, relative, size,
};
use time::{Duration, UtcOffset};

use super::tokens;
use crate::config::ClockFormat;
use crate::dashboard::elements::{colored, painted, status_column, status_text};
use crate::dashboard::format::format_status_clock;
use crate::dashboard::panel::{FeedView, PANEL_LINE_HEIGHT};
use crate::metrics::FeedFreshness;
use crate::metrics::agent_usage::{TokenBuckets, UsageHistory, UsageSummary};

const TICK_COUNT: f64 = 4.;
/// Part of the plot height kept free above the highest gridline.
const TOP_INSET: f32 = 0.03;

const PLOT_HEIGHT: f32 = 120.;
const MIN_PLOT_HEIGHT: f32 = 58.;
const AXIS_WIDTH: f32 = 36.;
const AXIS_GAP: f32 = 8.;
const AXIS_LABEL_SIZE: f32 = 11.;
/// Height of the plot and its date labels, in design pixels.
const AXIS_FOOTER: f32 = AXIS_GAP + AXIS_LABEL_SIZE * PANEL_LINE_HEIGHT;
pub(super) const CHART_HEIGHT: f32 = PLOT_HEIGHT + AXIS_FOOTER;
pub(super) const MIN_CHART_HEIGHT: f32 = MIN_PLOT_HEIGHT + AXIS_FOOTER;

/// One provider with its name, line color and daily totals.
pub(super) struct Series {
    pub name: &'static str,
    pub color: Hsla,
    pub days: TokenBuckets,
}

/// Round axis steps of 1, 2, 5 or 10 times a power of ten, starting at zero.
fn axis_ticks(peak: u64) -> Vec<f64> {
    let raw = (peak as f64 / TICK_COUNT).max(1.);
    let magnitude = 10f64.powf(raw.log10().floor());
    let fits = |factor: &f64| factor * magnitude >= raw * (1. - 1e-9);
    let step = magnitude * [1., 2., 5.].into_iter().find(fits).unwrap_or(10.);
    let count = (peak as f64 / step - 1e-9).ceil().max(0.) as usize;
    (0..=count).map(|index| index as f64 * step).collect()
}

/// Slopes of a monotone cubic through evenly spaced values, so the line never
/// dips below zero or passes a day's real total.
fn monotone_slopes(values: &[f32]) -> Vec<f32> {
    let steps: Vec<f32> = values.windows(2).map(|pair| pair[1] - pair[0]).collect();
    (0..values.len())
        .map(|index| {
            let before = index.checked_sub(1).map(|index| steps[index]);
            match (before, steps.get(index).copied()) {
                (Some(before), Some(after)) if before * after > 0. => {
                    2. * before * after / (before + after)
                }
                (None, Some(only)) | (Some(only), None) => only,
                _ => 0.,
            }
        })
        .collect()
}

fn vertical_fraction(value: f64, top: f64) -> f32 {
    if top == 0. {
        return 1.;
    }
    1. - (value / top) as f32 * (1. - TOP_INSET)
}

fn paint_series(
    bounds: Bounds<Pixels>,
    series: &Series,
    top: f64,
    width: Pixels,
    window: &mut Window,
) {
    let mut heights: Vec<_> = series
        .days
        .iter()
        .map(|&count| vertical_fraction(count as f64, top))
        .collect();
    // The first hour of a day has one total. Draw it as a level line.
    if let [only] = heights[..] {
        heights.push(only);
    }
    let last = heights.len() - 1;
    let slopes = monotone_slopes(&heights);
    let at = |x: f32, y: f32| -> Point<Pixels> {
        point(
            bounds.left() + bounds.size.width * (x / last as f32),
            bounds.top() + bounds.size.height * y,
        )
    };
    let curve = |path: &mut PathBuilder| {
        path.move_to(at(0., heights[0]));
        for index in 0..last {
            let x = index as f32;
            path.cubic_bezier_to(
                at(x + 1., heights[index + 1]),
                at(x + 1. / 3., heights[index] + slopes[index] / 3.),
                at(x + 2. / 3., heights[index + 1] - slopes[index + 1] / 3.),
            );
        }
    };
    let mut area = PathBuilder::fill();
    curve(&mut area);
    area.line_to(bounds.bottom_right());
    area.line_to(bounds.bottom_left());
    area.close();
    let mut line = PathBuilder::stroke(width);
    curve(&mut line);
    for (path, color) in [(area, series.color.opacity(0.12)), (line, series.color)] {
        match path.build() {
            Ok(path) => window.paint_path(path, color),
            Err(error) => log::debug!("usage line not drawn: {error}"),
        }
    }
}

/// Put the largest series first, so its fill stays behind the others. Returns
/// its highest bucket.
fn sort_layers(series: &mut [Series]) -> u64 {
    let peak = |series: &Series| series.days.iter().copied().max().unwrap_or(0);
    series.sort_by_key(|series| Reverse(peak(series)));
    series.first().map_or(0, peak)
}

/// Small graph for the header of the collapsed card.
pub(super) fn usage_sparkline(view: &FeedView, mut series: Vec<Series>) -> Div {
    let s = view.s;
    let top = sort_layers(&mut series) as f64;
    let width = s(1.5);
    let lines = painted(move |bounds, window| {
        for series in &series {
            paint_series(bounds, series, top, width, window);
        }
    });
    let stale = view.freshness == FeedFreshness::Stale;
    div()
        .flex_shrink(1000.)
        .min_w(s(48.))
        .w(relative(0.42))
        .max_w(s(168.))
        .h(s(26.))
        .when(stale, |graph| graph.opacity(0.5))
        .child(lines.size_full())
}

fn bucket_label(data: &UsageSummary, index: usize, clock: ClockFormat) -> String {
    let Some(start) = data.hourly_start else {
        let day = data.start + Duration::days(index as i64);
        return format!("{} {}", &day.month().to_string()[..3], day.day());
    };
    let at = start + Duration::hours(index as i64);
    let offset = match &data.history {
        UsageHistory::Proxy => None,
        UsageHistory::T3(zone) => jiff::Timestamp::from_second(at.unix_timestamp())
            .ok()
            .map(|timestamp| zone.to_offset(timestamp).seconds())
            .and_then(|seconds| UtcOffset::from_whole_seconds(seconds).ok()),
        UsageHistory::Local | UsageHistory::NoSessions => UtcOffset::local_offset_at(at).ok(),
    };
    format_status_clock(at, offset.unwrap_or(at.offset()), clock)
}

/// Totals of the day under the pointer, on the side of the line with more room.
fn day_details(view: &FeedView, series: &[Series], data: &UsageSummary, day: usize) -> Div {
    let (s, theme) = (view.s, view.theme);
    let last = data.days.len() - 1;
    let position = day as f32 / last.max(1) as f32;
    let total = (series.len() > 1).then_some(("Total", data.days[day]));
    let entries = series.iter().map(|series| (series.name, series.days[day]));
    let entries = entries.chain(total).map(|(name, count)| {
        div()
            .flex()
            .justify_between()
            .gap(s(16.))
            .child(colored(theme.muted(), name))
            .child(tokens(count))
    });
    let card = status_column().absolute().top(s(4.));
    let card = if day * 2 <= last {
        card.left(relative(position)).ml(s(10.))
    } else {
        card.right(relative(1. - position)).mr(s(10.))
    };
    card.min_w(s(130.))
        .gap(s(3.))
        .px(s(10.))
        .py(s(8.))
        .rounded(s(8.))
        .border_1()
        .border_color(theme.panel_border())
        .bg(theme.panel().alpha(1.))
        .shadow_lg()
        .text_size(s(AXIS_LABEL_SIZE))
        .child(colored(
            theme.muted(),
            bucket_label(data, day, view.formats.clock),
        ))
        .children(entries)
}

pub(super) fn daily_chart(
    view: &FeedView,
    mut series: Vec<Series>,
    data: &UsageSummary,
    selected: Option<usize>,
) -> Div {
    let (s, theme) = (view.s, view.theme);
    let last = data.days.len() - 1;
    let selected = selected.filter(|&day| day <= last);
    let details = selected.map(|day| day_details(view, &series, data, day));
    let ticks = axis_ticks(sort_layers(&mut series));
    let top = ticks.last().copied().unwrap_or_default();
    let axis_label = |text: String| status_text(s(AXIS_LABEL_SIZE), theme.muted()).child(text);
    let tick_labels = ticks.iter().map(|tick| {
        axis_label(tokens(*tick as u64))
            .absolute()
            .right_0()
            .top(relative(vertical_fraction(*tick, top)))
            .mt(s(-AXIS_LABEL_SIZE * PANEL_LINE_HEIGHT / 2.))
    });
    let axis = div()
        .relative()
        .flex_none()
        .w(s(AXIS_WIDTH))
        .h_full()
        .children(tick_labels);
    let plot_bounds = Rc::new(Cell::new(Bounds::default()));
    let painted_bounds = plot_bounds.clone();
    let line_width = s(2.);
    let lines = canvas(
        move |bounds, _, _| painted_bounds.set(bounds),
        move |bounds, (), window, _| {
            let Bounds { origin, size: plot } = bounds;
            for tick in &ticks {
                let y = origin.y + plot.height * vertical_fraction(*tick, top);
                let line = Bounds::new(point(origin.x, y), size(plot.width, px(1.)));
                window.paint_quad(fill(line, theme.track()));
            }
            for series in &series {
                paint_series(bounds, series, top, line_width, window);
            }
            if let Some(day) = selected {
                let x = origin.x + plot.width * (day as f32 / last.max(1) as f32);
                let line = Bounds::new(point(x, origin.y), size(px(1.), plot.height));
                window.paint_quad(fill(line, theme.muted()));
            }
        },
    );
    let day_at = move |position: Point<Pixels>| {
        let bounds = plot_bounds.get();
        let across = (position.x - bounds.left()) / bounds.size.width.max(px(1.));
        Some((across.clamp(0., 1.) * last as f32).round() as usize)
    };
    let pressed_day = day_at.clone();
    let plot = div()
        .id("usage-chart")
        .relative()
        .flex_1()
        .min_w_0()
        .h_full()
        .child(lines.size_full())
        .children(details)
        .on_mouse_move(view.on_panel(move |panel, event: &MouseMoveEvent, cx| {
            panel.select_usage_day(day_at(event.position), cx);
        }))
        // A tap on a touch screen can arrive without a pointer move.
        .on_any_mouse_down(view.on_panel(move |panel, event: &MouseDownEvent, cx| {
            panel.select_usage_day(pressed_day(event.position), cx);
        }))
        .on_hover(view.on_panel(|panel, hovered, cx| {
            if !hovered {
                panel.select_usage_day(None, cx);
            }
        }));
    // A middle label needs a total near the middle of the plot.
    let middle = (last > 0 && (last.is_multiple_of(2) || last > 10)).then_some(last / 2);
    let labels = [Some(0), middle, (last > 0).then_some(last)];
    let labels = labels.into_iter().flatten();
    let labels = labels.map(|index| axis_label(bucket_label(data, index, view.formats.clock)));
    status_column()
        .flex_1()
        .min_h(s(MIN_CHART_HEIGHT))
        .gap(s(AXIS_GAP))
        .child(
            div()
                .flex()
                .flex_1()
                .min_h(s(MIN_PLOT_HEIGHT))
                .gap(s(AXIS_GAP))
                .child(axis)
                .child(plot),
        )
        .child(
            div()
                .flex()
                .justify_between()
                .flex_none()
                .pl(s(AXIS_WIDTH + AXIS_GAP))
                .children(labels),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn axis_uses_round_steps_that_cover_the_peak() {
        for (peak, ticks) in [
            (0, &[0.][..]),
            (1, &[0., 1.]),
            (4, &[0., 1., 2., 3., 4.]),
            (
                1_820_000,
                &[0., 500_000., 1_000_000., 1_500_000., 2_000_000.],
            ),
        ] {
            assert_eq!(axis_ticks(peak), ticks);
        }
    }

    #[test]
    fn curve_control_points_stay_between_neighboring_days() {
        let values = [0., 0., 9., 1., 1., 4., 5.];
        let slopes = monotone_slopes(&values);
        for index in 0..values.len() - 1 {
            let (from, to) = (values[index], values[index + 1]);
            for control in [from + slopes[index] / 3., to - slopes[index + 1] / 3.] {
                assert!(
                    (from.min(to)..=from.max(to)).contains(&control),
                    "{index}: {control}"
                );
            }
        }
    }
}
