//! Status graphs: CPU and network history, painted as quads on one canvas.

use std::collections::VecDeque;

use gpui::{
    Bounds, Canvas, Div, Hsla, Pixels, Styled as _, div, fill, point, prelude::*, px, size,
};

use crate::{
    dashboard::elements::{painted, status_column},
    dashboard::theme::{Scale, StatusTheme, threshold_color},
    metrics::{HOST_HISTORY_SAMPLES, HostHistory},
};

const CPU_SCALE_STEP: f32 = 10.0;
const NETWORK_SCALE_FLOOR: f64 = 4.0 * 1024.0;

/// Space between two bars, in design pixels.
const BAR_GAP: f32 = 2.;

/// Opacity of the graph bars over the panel color.
pub(super) const GRAPH_BAR_OPACITY: f32 = 0.85;

/// Round the 90th percentile of CPU history up to the next ten-point step.
fn cpu_history_scale(samples: &VecDeque<f32>) -> f32 {
    let mut samples: Vec<_> = samples.iter().copied().collect();
    samples.sort_unstable_by(f32::total_cmp);
    let rank = samples.len() - samples.len() / 10;
    let percentile = rank.checked_sub(1).map_or(0., |index| samples[index]);
    (percentile.clamp(CPU_SCALE_STEP, 100.) / CPU_SCALE_STEP).ceil() * CPU_SCALE_STEP
}

/// Use one power-of-two rate scale for both directions of network history.
fn network_history_scale(history: &HostHistory) -> f64 {
    let rates = history.network_receive_rate.iter();
    let peak = rates
        .chain(&history.network_send_rate)
        .copied()
        .fold(NETWORK_SCALE_FLOOR, f64::max);
    peak.log2().ceil().exp2()
}

/// Side of the canvas where the bars start.
#[derive(Clone, Copy, PartialEq)]
enum BarBase {
    Bottom,
    Top,
}

/// Positions a bar for each height on whole device pixels, with the newest on
/// the right. The heights are parts of the canvas height.
fn history_bar_bounds(
    bounds: Bounds<Pixels>,
    gap: Pixels,
    heights: impl ExactSizeIterator<Item = f32>,
    base: BarBase,
    scale: f32,
) -> Vec<Bounds<Pixels>> {
    let device = |value: Pixels| f32::from(value) * scale;
    // GPUI stores device-aligned edges as logical pixels, so scaling them back
    // can land just off a whole pixel. Do not lose a pixel to that.
    let first_pixel = |edge| (device(edge) - 0.01).ceil();
    let last_pixel = |edge| (device(edge) + 0.01).floor();
    let (left, right) = (first_pixel(bounds.left()), last_pixel(bounds.right()));
    let (top, bottom) = (first_pixel(bounds.top()), last_pixel(bounds.bottom()));
    let (width, height) = (right - left, bottom - top);
    if width < 1.0 || height < 1.0 {
        return Vec::new();
    }

    let slots = HOST_HISTORY_SAMPLES as f32;
    // Reduce the gap before sacrificing bar width. On canvases narrower than
    // the sample count, bars can share a pixel.
    let gap = device(gap).min((width - slots).max(0.0) / (slots - 1.0));
    let slot_width = (width - gap * (slots - 1.0)) / slots;
    let first_slot = HOST_HISTORY_SAMPLES.saturating_sub(heights.len());
    let logical = |value| px(value / scale);
    heights
        .enumerate()
        .map(|(offset, part)| {
            let x = left + (slot_width + gap) * (first_slot + offset) as f32;
            let bar_left = x.round().min(right - 1.0);
            let bar_right = (x + slot_width).round().clamp(bar_left + 1.0, right);
            let bar_height = (height * part).round().clamp(1.0, height);
            let y = match base {
                BarBase::Bottom => bottom - bar_height,
                BarBase::Top => top,
            };
            Bounds::new(
                point(logical(bar_left), logical(y)),
                size(logical(bar_right - bar_left), logical(bar_height)),
            )
        })
        .collect()
}

/// Canvas with one bar for each height and color. A marker at the top shows
/// that a bar is higher than the canvas.
fn history_canvas(
    gap: Pixels,
    bars: Vec<(f32, Hsla)>,
    base: BarBase,
    marker: Option<Hsla>,
) -> Canvas<()> {
    painted(move |bounds, window| {
        let scale = window.scale_factor();
        let heights = bars.iter().map(|(height, _)| *height);
        let bounds = history_bar_bounds(bounds, gap, heights, base, scale);
        for (bounds, (height, color)) in bounds.into_iter().zip(bars) {
            window.paint_quad(fill(bounds, color.opacity(GRAPH_BAR_OPACITY)));
            if let Some(marker) = marker.filter(|_| height > 1.0) {
                let height = px(2.0 / scale).min(bounds.size.height);
                let bounds = Bounds::new(bounds.origin, size(bounds.size.width, height));
                window.paint_quad(fill(bounds, marker));
            }
        }
    })
    .flex_1()
    .min_h_0()
}

/// CPU history graph: one bar for each sample, newest on the right.
pub fn cpu_graph(s: Scale, theme: StatusTheme, samples: &VecDeque<f32>) -> Div {
    let ceiling = cpu_history_scale(samples);
    let bars = samples
        .iter()
        .map(|percent| {
            let percent = percent.clamp(0.0, 100.0);
            (percent / ceiling, threshold_color(theme, percent / 100.0))
        })
        .collect();
    div()
        .flex_1()
        .min_h_0()
        .flex()
        .border_b_1()
        .border_color(theme.track())
        .child(history_canvas(
            s(BAR_GAP),
            bars,
            BarBase::Bottom,
            Some(theme.text()),
        ))
}

/// Network history graph: receive bars rise from the middle line and send
/// bars fall from it. Both directions use the same rate ceiling.
pub fn network_graph(s: Scale, theme: StatusTheme, history: &HostHistory) -> Div {
    let ceiling = network_history_scale(history);
    let canvas = |samples: &VecDeque<f64>, color, base| {
        let bars = samples.iter().map(|rate| ((rate / ceiling) as f32, color));
        history_canvas(s(BAR_GAP), bars.collect(), base, None)
    };
    status_column()
        .flex_1()
        .min_h_0()
        .child(canvas(
            &history.network_receive_rate,
            theme.receive(),
            BarBase::Bottom,
        ))
        .child(div().h(px(1.)).bg(theme.track()))
        .child(canvas(
            &history.network_send_rate,
            theme.send(),
            BarBase::Top,
        ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_bars_stay_in_narrow_canvases_and_keep_the_newest_slot() {
        let bars = |canvas, base, scale| {
            history_bar_bounds(canvas, px(2.), [0.0, 1.5].into_iter(), base, scale)
        };
        for (origin, scale, base) in [(0.0, 1.0, BarBase::Bottom), (0.2, 1.25, BarBase::Top)] {
            let canvas = Bounds::new(point(px(origin), px(origin)), size(px(100.), px(6.)));
            let bounds = bars(canvas, base, scale);
            let right = (f32::from(canvas.right()) * scale).floor() / scale;
            assert_eq!(bounds[1].right(), px(right));
            assert!(bounds[0].origin.x > px(95.));
            for bar in bounds {
                assert!(bar.top() >= canvas.top() && bar.bottom() <= canvas.bottom());
                assert!(bar.size.width >= px(1.0 / scale));
            }
        }

        // Edges on device pixels 3 and 236 at scale 1.25.
        let aligned = Bounds::new(point(px(3. / 1.25), px(0.)), size(px(233. / 1.25), px(8.)));
        let newest = bars(aligned, BarBase::Bottom, 1.25)[1];
        assert_eq!((f32::from(newest.right()) * 1.25).round(), 236.);

        let too_short = Bounds::new(point(px(0.), px(0.)), size(px(100.), px(0.5)));
        assert!(bars(too_short, BarBase::Bottom, 1.).is_empty());
    }

    #[test]
    fn cpu_scale_ignores_short_spikes() {
        for (samples, expected) in [
            (vec![], 10.0),
            (vec![0.0, 2.0], 10.0),
            (vec![2.0, 23.0, 5.0], 30.0),
            (
                vec![2.0, 4.0, 6.0, 2.0, 3.0, 100.0, 5.0, 7.0, 4.0, 3.0],
                10.0,
            ),
            (vec![95.0; HOST_HISTORY_SAMPLES], 100.0),
            (vec![105.0], 100.0),
        ] {
            assert_eq!(cpu_history_scale(&samples.into()), expected);
        }
    }

    #[test]
    fn network_scale_fits_the_peak_from_either_direction() {
        for (receive, send, expected) in [
            (97., 1_000., 4_096.),
            (4_000., 17_000., 32_768.),
            (17_000., 4_000., 32_768.),
        ] {
            let history = HostHistory {
                network_receive_rate: [receive].into(),
                network_send_rate: [send].into(),
                ..HostHistory::default()
            };
            assert_eq!(network_history_scale(&history), expected);
        }
    }
}
