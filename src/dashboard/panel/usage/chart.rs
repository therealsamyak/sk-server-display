//! Smooth daily token lines, one filled series per provider.

use std::{cell::Cell, rc::Rc};

use gpui::{
    Bounds, Div, Hsla, MouseDownEvent, MouseMoveEvent, PathBuilder, Pixels, Point, WeakEntity,
    Window, canvas, div, fill, point, prelude::*, px, relative, size,
};
use time::Duration;

use super::tokens;
use crate::dashboard::elements::{status_column, status_text};
use crate::dashboard::format::format_status_clock;
use crate::dashboard::panel::{FeedPanelView, PANEL_LINE_HEIGHT};
use crate::dashboard::theme::{Scale, StatusTheme};
use crate::metrics::ClockFormat;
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
#[derive(Clone)]
pub(super) struct Series {
    pub name: &'static str,
    pub color: Hsla,
    pub days: TokenBuckets,
}

/// Round axis steps of 1, 2, 5 or 10 times a power of ten, starting at zero.
fn axis_ticks(peak: u64) -> Vec<f64> {
    if peak == 0 {
        return vec![0.];
    }
    let raw = (peak as f64 / TICK_COUNT).max(1.);
    let magnitude = 10f64.powf(raw.log10().floor());
    let step = [1., 2., 5., 10.]
        .into_iter()
        .map(|factor| factor * magnitude)
        .find(|step| *step >= raw * (1. - 1e-9))
        .unwrap_or(10. * magnitude);
    let count = (peak as f64 / step - 1e-9).ceil() as usize;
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

/// Highest gridline of a chart, and its series with the largest first, so its
/// fill stays behind the others.
fn chart_layers(mut series: Vec<Series>) -> (Vec<f64>, Vec<Series>) {
    let peak = series
        .iter()
        .flat_map(|series| series.days.iter().copied())
        .max();
    series.sort_by_key(|series| std::cmp::Reverse(series.days.iter().max().copied()));
    (axis_ticks(peak.unwrap_or_default()), series)
}

/// Small graph for the header of the collapsed card.
pub(super) fn usage_sparkline(s: Scale, series: Vec<Series>, dim: bool) -> Div {
    let (_, layers) = chart_layers(series);
    let peak = layers
        .iter()
        .flat_map(|series| series.days.iter().copied())
        .max();
    let top = peak.unwrap_or_default() as f64;
    let width = s(1.5);
    div()
        .flex_shrink(1000.)
        .min_w(s(48.))
        .w(relative(0.42))
        .max_w(s(168.))
        .h(s(26.))
        .when(dim, |graph| graph.opacity(0.5))
        .child(
            canvas(
                |_, _, _| {},
                move |bounds, (), window, _| {
                    for series in &layers {
                        paint_series(bounds, series, top, width, window);
                    }
                },
            )
            .size_full(),
        )
}

fn bucket_label(data: &UsageSummary, index: usize, clock: ClockFormat) -> String {
    if let Some(start) = data.hourly_start {
        let at = start + Duration::hours(index as i64);
        let offset = match &data.history {
            UsageHistory::Proxy => Some(at.offset()),
            UsageHistory::T3(zone) => jiff::Timestamp::from_second(at.unix_timestamp())
                .ok()
                .and_then(|timestamp| {
                    time::UtcOffset::from_whole_seconds(zone.to_offset(timestamp).seconds()).ok()
                }),
            UsageHistory::Local | UsageHistory::NoSessions => {
                time::UtcOffset::local_offset_at(at).ok()
            }
        };
        return format_status_clock(at, offset.unwrap_or(at.offset()), clock);
    }
    let day = data.start + Duration::days(index as i64);
    format!("{} {}", &day.month().to_string()[..3], day.day())
}

/// Totals of the day under the pointer, on the side of the line with more room.
fn day_details(
    s: Scale,
    theme: StatusTheme,
    series: &[Series],
    data: &UsageSummary,
    day: usize,
    clock: ClockFormat,
) -> Div {
    let last = data.days.len() - 1;
    let position = day as f32 / last.max(1) as f32;
    let entry = |name: &'static str, count: u64| {
        div()
            .flex()
            .justify_between()
            .gap(s(16.))
            .child(div().text_color(theme.muted()).child(name))
            .child(tokens(count))
    };

    let mut background = theme.panel();
    background.a = 1.;
    status_column()
        .absolute()
        .top(s(4.))
        .map(|card| {
            if day * 2 <= last {
                card.left(relative(position)).ml(s(10.))
            } else {
                card.right(relative(1. - position)).mr(s(10.))
            }
        })
        .min_w(s(130.))
        .gap(s(3.))
        .px(s(10.))
        .py(s(8.))
        .rounded(s(8.))
        .border_1()
        .border_color(theme.panel_border())
        .bg(background)
        .shadow_lg()
        .text_size(s(AXIS_LABEL_SIZE))
        .child(
            div()
                .text_color(theme.muted())
                .child(bucket_label(data, day, clock)),
        )
        .children(
            series
                .iter()
                .map(|series| entry(series.name, series.days[day])),
        )
        .when(series.len() > 1, |card| {
            card.child(entry("Total", data.days[day]))
        })
}

fn select_usage_day(panel: &WeakEntity<FeedPanelView>, day: Option<usize>, cx: &mut gpui::App) {
    let selected = panel.update(cx, |panel, cx| {
        if panel.usage_day != day {
            panel.usage_day = day;
            cx.notify();
        }
    });
    if let Err(error) = selected {
        log::debug!("usage card already closed: {error:#}");
    }
}

pub(super) fn daily_chart(
    s: Scale,
    theme: StatusTheme,
    series: Vec<Series>,
    data: &UsageSummary,
    selected: Option<usize>,
    panel: &WeakEntity<FeedPanelView>,
    clock: ClockFormat,
) -> Div {
    let last = data.days.len() - 1;
    let selected = selected.filter(|&day| day <= last);
    let details = selected.map(|day| day_details(s, theme, &series, data, day, clock));
    let (ticks, layers) = chart_layers(series);
    let top = ticks.last().copied().unwrap_or_default();
    let axis_label = |text: String| status_text(s(AXIS_LABEL_SIZE), theme.muted()).child(text);
    let axis = div()
        .relative()
        .flex_none()
        .w(s(AXIS_WIDTH))
        .h_full()
        .children(ticks.iter().map(|tick| {
            axis_label(tokens(*tick as u64))
                .absolute()
                .right_0()
                .top(relative(vertical_fraction(*tick, top)))
                .mt(s(-AXIS_LABEL_SIZE * PANEL_LINE_HEIGHT / 2.))
        }));
    let plot_bounds = Rc::new(Cell::new(Bounds::default()));
    let painted_bounds = plot_bounds.clone();
    let line_width = s(2.);
    let lines = canvas(
        move |bounds, _, _| painted_bounds.set(bounds),
        move |bounds, (), window, _| {
            for tick in &ticks {
                let y = bounds.top() + bounds.size.height * vertical_fraction(*tick, top);
                window.paint_quad(fill(
                    Bounds::new(point(bounds.left(), y), size(bounds.size.width, px(1.))),
                    theme.track(),
                ));
            }
            for series in &layers {
                paint_series(bounds, series, top, line_width, window);
            }
            if let Some(day) = selected {
                let x = bounds.left() + bounds.size.width * (day as f32 / last.max(1) as f32);
                window.paint_quad(fill(
                    Bounds::new(point(x, bounds.top()), size(px(1.), bounds.size.height)),
                    theme.muted(),
                ));
            }
        },
    )
    .size_full();
    let day_at = move |position: Point<Pixels>| {
        let bounds = plot_bounds.get();
        (bounds.size.width > px(0.)).then(|| {
            let across = ((position.x - bounds.left()) / bounds.size.width).clamp(0., 1.);
            (across * last as f32).round() as usize
        })
    };
    let [moved, pressed, left] = std::array::from_fn(|_| panel.clone());
    let pressed_day = day_at.clone();
    let plot = div()
        .id("usage-chart")
        .relative()
        .flex_1()
        .min_w_0()
        .h_full()
        .child(lines)
        .children(details)
        .on_mouse_move(move |event: &MouseMoveEvent, _, cx| {
            select_usage_day(&moved, day_at(event.position), cx);
        })
        // A tap on a touch screen can arrive without a pointer move.
        .on_any_mouse_down(move |event: &MouseDownEvent, _, cx| {
            select_usage_day(&pressed, pressed_day(event.position), cx);
        })
        .on_hover(move |hovered, _, cx| {
            if !hovered {
                select_usage_day(&left, None, cx);
            }
        });
    // A middle label needs a total near the middle of the plot.
    let middle = (last > 0 && (last.is_multiple_of(2) || last > 10)).then_some(last / 2);
    let labels = [Some(0), middle, (last > 0).then_some(last)];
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
                .children(
                    labels
                        .into_iter()
                        .flatten()
                        .map(|index| axis_label(bucket_label(data, index, clock))),
                ),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn axis_uses_round_steps_that_cover_the_peak() {
        assert_eq!(axis_ticks(0), [0.]);
        assert_eq!(axis_ticks(1), [0., 1.]);
        assert_eq!(axis_ticks(2), [0., 1., 2.]);
        assert_eq!(axis_ticks(4), [0., 1., 2., 3., 4.]);
        assert_eq!(
            axis_ticks(1_820_000),
            [0., 500_000., 1_000_000., 1_500_000., 2_000_000.]
        );
    }

    #[test]
    fn curve_control_points_stay_between_neighboring_days() {
        let values = [0., 0., 9., 1., 1., 4., 5.];
        let slopes = monotone_slopes(&values);
        for index in 0..values.len() - 1 {
            let (low, high) = (
                values[index].min(values[index + 1]),
                values[index].max(values[index + 1]),
            );
            for control in [
                values[index] + slopes[index] / 3.,
                values[index + 1] - slopes[index + 1] / 3.,
            ] {
                assert!((low..=high).contains(&control), "{index}: {control}");
            }
        }
    }
}
