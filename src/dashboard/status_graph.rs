//! Status graphs: CPU and network history, painted as quads on a canvas.
//!
//! One canvas paints all bars of a graph, as gpui-component charts do. A
//! graph is one layout node, not one node for each bar.

use std::collections::VecDeque;

use gpui::{
    Bounds, Hsla, IntoElement, ParentElement as _, Pixels, Styled as _, Window, canvas, div, fill,
    point, px, size,
};

use crate::{
    dashboard::status_elements::status_column,
    dashboard::status_theme::{Scale, StatusTheme, threshold_color},
    metrics::{HOST_HISTORY_SAMPLES, HostHistory},
};

const CPU_SCALE_STEP: f32 = 10.0;
const NETWORK_SCALE_FLOOR: f64 = 4.0 * 1024.0;

/// Round the 90th percentile of CPU history up to the next ten-point step.
fn cpu_history_scale(samples: &VecDeque<f32>) -> f32 {
    let mut values = [0.0; HOST_HISTORY_SAMPLES];
    let mut count = 0;
    for percent in samples.iter().filter(|p| p.is_finite()).take(values.len()) {
        values[count] = percent.clamp(0.0, 100.0);
        count += 1;
    }
    if count == 0 {
        return CPU_SCALE_STEP;
    }
    let rank = count - count / 10 - 1;
    let (_, percentile, _) = values[..count].select_nth_unstable_by(rank, f32::total_cmp);
    (percentile.max(CPU_SCALE_STEP) / CPU_SCALE_STEP).ceil() * CPU_SCALE_STEP
}

/// Use one power-of-two rate scale for both directions of network history.
fn network_history_scale(history: &HostHistory) -> f64 {
    let peak = history
        .network_receive_rate
        .iter()
        .chain(&history.network_send_rate)
        .copied()
        .filter(|rate| rate.is_finite())
        .fold(NETWORK_SCALE_FLOOR, f64::max);
    let ceiling = peak.log2().ceil().exp2();
    if ceiling.is_finite() {
        ceiling.max(peak)
    } else {
        peak
    }
}

/// Opacity of the graph bars over the panel color.
pub(super) const GRAPH_BAR_OPACITY: f32 = 0.85;

/// One graph bar: its height as a part of the graph height, and its color.
type GraphBar = (f32, Hsla);

/// Positions history bars on whole device pixels, with the newest on the right.
fn history_bar_bounds(
    bounds: Bounds<Pixels>,
    gap: Pixels,
    bars: &[GraphBar],
    rising: bool,
    scale: f32,
) -> Option<impl Iterator<Item = (Bounds<Pixels>, &GraphBar)>> {
    let device = |value: Pixels| f32::from(value) * scale;
    // GPUI stores device-aligned edges as logical pixels, so scaling them back
    // can land just off a whole pixel. Do not lose a pixel to that.
    let first_pixel = |edge| (device(edge) - 0.01).ceil();
    let last_pixel = |edge| (device(edge) + 0.01).floor();
    let (left, right) = (first_pixel(bounds.origin.x), last_pixel(bounds.right()));
    let (top, bottom) = (first_pixel(bounds.origin.y), last_pixel(bounds.bottom()));
    let (width, height) = (right - left, bottom - top);
    if width < 1.0 || height < 1.0 {
        return None;
    }

    let slots = HOST_HISTORY_SAMPLES as f32;
    // Reduce the gap before sacrificing bar width. On canvases narrower than
    // the sample count, bars can share a pixel.
    let gap = device(gap).min((width - slots).max(0.0) / (slots - 1.0));
    let slot_width = (width - gap * (slots - 1.0)) / slots;
    let first_slot = HOST_HISTORY_SAMPLES.saturating_sub(bars.len());
    let logical = move |value| px(value / scale);
    Some(bars.iter().enumerate().map(move |(offset, bar)| {
        let x = left + (slot_width + gap) * (first_slot + offset) as f32;
        let bar_left = x.round().min(right - 1.0);
        let bar_right = (x + slot_width).round().clamp(bar_left + 1.0, right);
        let bar_height = (height * bar.0.clamp(0.0, 1.0)).round().clamp(1.0, height);
        let y = if rising { bottom - bar_height } else { top };
        (
            Bounds::new(
                point(logical(bar_left), logical(y)),
                size(logical(bar_right - bar_left), logical(bar_height)),
            ),
            bar,
        )
    }))
}

fn paint_history_bars(
    bounds: Bounds<Pixels>,
    gap: Pixels,
    bars: &[GraphBar],
    rising: bool,
    peak_marker: Option<Hsla>,
    window: &mut Window,
) {
    let scale = window.scale_factor();
    let Some(bars) = history_bar_bounds(bounds, gap, bars, rising, scale) else {
        return;
    };
    for (bounds, &(fraction, color)) in bars {
        window.paint_quad(fill(bounds, color));
        if let Some(marker) = peak_marker
            && fraction > 1.0
        {
            let marker_height = px(2.0 / scale).min(bounds.size.height);
            window.paint_quad(fill(
                Bounds::new(bounds.origin, size(bounds.size.width, marker_height)),
                marker,
            ));
        }
    }
}

/// Canvas that paints one set of history bars and fills its parent.
fn history_canvas(
    gap: Pixels,
    bars: Vec<GraphBar>,
    rising: bool,
    peak_marker: Option<Hsla>,
) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, (), window, _| {
            paint_history_bars(bounds, gap, &bars, rising, peak_marker, window);
        },
    )
    .flex_1()
    .min_h_0()
}

/// CPU history graph: one bar for each sample, newest on the right.
pub fn cpu_graph(
    s: Scale,
    theme: StatusTheme,
    samples: &VecDeque<f32>,
    dim: bool,
) -> impl IntoElement {
    let ceiling = cpu_history_scale(samples);
    let bars = samples
        .iter()
        .map(|percent| {
            let percent = if percent.is_finite() {
                percent.clamp(0.0, 100.0)
            } else {
                0.0
            };
            let color = if dim {
                theme.faint()
            } else {
                threshold_color(theme, percent / 100.0)
            };
            (percent / ceiling, color.opacity(GRAPH_BAR_OPACITY))
        })
        .collect();
    div()
        .flex_1()
        .min_h_0()
        .flex()
        .border_b_1()
        .border_color(theme.track())
        .child(history_canvas(
            s(2.),
            bars,
            true,
            Some(if dim { theme.faint() } else { theme.text() }),
        ))
}

/// Network history graph: receive bars rise from the middle line and send
/// bars fall from it. Both directions use the same rate ceiling.
pub fn network_graph(
    s: Scale,
    theme: StatusTheme,
    history: &HostHistory,
    dim: bool,
) -> impl IntoElement {
    let ceiling = network_history_scale(history);
    let bars = |samples: &VecDeque<f64>, color: Hsla| {
        let color = if dim { theme.faint() } else { color }.opacity(GRAPH_BAR_OPACITY);
        samples
            .iter()
            .map(|rate| {
                let rate = if rate.is_finite() { *rate } else { 0.0 };
                ((rate / ceiling) as f32, color)
            })
            .collect()
    };
    status_column()
        .flex_1()
        .min_h_0()
        .child(history_canvas(
            s(2.),
            bars(&history.network_receive_rate, theme.receive()),
            true,
            None,
        ))
        .child(div().h(px(1.)).bg(theme.track()))
        .child(history_canvas(
            s(2.),
            bars(&history.network_send_rate, theme.send()),
            false,
            None,
        ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_bars_stay_in_narrow_canvases_and_keep_the_newest_slot() {
        let bars = [(0.0, gpui::white()), (1.5, gpui::white())];
        for (origin, scale, rising) in [(0.0, 1.0, true), (0.2, 1.25, false)] {
            let canvas = Bounds::new(point(px(origin), px(origin)), size(px(100.), px(6.)));
            let bounds: Vec<_> = history_bar_bounds(canvas, px(2.), &bars, rising, scale)
                .unwrap()
                .map(|(bounds, _)| bounds)
                .collect();
            let right = (f32::from(canvas.right()) * scale).floor() / scale;
            assert_eq!(bounds[1].right(), px(right));
            assert!(bounds[0].origin.x > px(95.));
            for bar in bounds {
                assert!(bar.origin.y >= canvas.origin.y);
                assert!(bar.bottom() <= canvas.bottom());
                assert!(bar.size.width >= px(1.0 / scale));
            }
        }

        // Edges on device pixels 3 and 236 at scale 1.25.
        let aligned = Bounds::new(point(px(3. / 1.25), px(0.)), size(px(233. / 1.25), px(8.)));
        let newest = history_bar_bounds(aligned, px(2.), &bars, true, 1.25)
            .unwrap()
            .last()
            .unwrap()
            .0;
        assert_eq!((f32::from(newest.right()) * 1.25).round(), 236.);

        let too_short = Bounds::new(point(px(0.), px(0.)), size(px(100.), px(0.5)));
        assert!(history_bar_bounds(too_short, px(2.), &bars, true, 1.).is_none());
    }

    #[test]
    fn cpu_scale_handles_idle_short_spiky_sustained_and_overfull_histories() {
        let saturated = [95.0; HOST_HISTORY_SAMPLES];
        let overfull = VecDeque::from_iter(
            [f32::NAN]
                .into_iter()
                .chain([15.0; HOST_HISTORY_SAMPLES])
                .chain([100.0; HOST_HISTORY_SAMPLES]),
        );
        assert_eq!(cpu_history_scale(&overfull), 20.0);

        for (label, samples, expected) in [
            ("empty", &[][..], 10.0),
            ("idle", &[0.0, -1.0, f32::NAN, f32::INFINITY][..], 10.0),
            ("short", &[2.0, 23.0, 5.0][..], 30.0),
            (
                "isolated spike",
                &[2.0, 4.0, 6.0, 2.0, 3.0, 100.0, 5.0, 7.0, 4.0, 3.0][..],
                10.0,
            ),
            ("sustained", &saturated[..], 100.0),
            ("above 100 percent", &[105.0][..], 100.0),
        ] {
            let samples = VecDeque::from(samples.to_vec());
            assert!(
                (cpu_history_scale(&samples) - expected).abs() < f32::EPSILON,
                "{label}"
            );
        }
    }

    #[test]
    fn network_scale_keeps_idle_history_on_a_valid_axis() {
        let history = HostHistory {
            network_receive_rate: VecDeque::from([f64::NAN, 97.0]),
            network_send_rate: VecDeque::from([f64::INFINITY, 1000.0]),
            ..HostHistory::default()
        };
        assert!((network_history_scale(&history) - 4096.0).abs() < f64::EPSILON);
    }

    #[test]
    fn network_scale_includes_the_peak_from_either_direction() {
        let mut history = HostHistory {
            network_receive_rate: VecDeque::from([4_000.0]),
            network_send_rate: VecDeque::from([17_000.0]),
            ..HostHistory::default()
        };
        assert!((network_history_scale(&history) - 32768.0).abs() < f64::EPSILON);
        std::mem::swap(
            &mut history.network_receive_rate,
            &mut history.network_send_rate,
        );
        assert!((network_history_scale(&history) - 32768.0).abs() < f64::EPSILON);
    }
}
