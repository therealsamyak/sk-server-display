use super::FeedView;
use super::frame::value_color;
use super::layout::{
    CORE_GRID_ROW_GAP, HOST_CPU_HISTORY_HEIGHT, HOST_DETAIL_GAP, HOST_LABEL_SIZE, HOST_METRIC_SIZE,
    HOST_NETWORK_HISTORY_HEIGHT, core_grid_columns,
};
use crate::dashboard::elements::{centered_row, end_cell, status_column, status_meter};
use crate::dashboard::format::{
    format_status_uptime, format_status_usage, format_temperature, status_percent_text,
    status_rate_text, usage_fraction,
};
use crate::dashboard::graph::{cpu_graph, network_graph};
use crate::dashboard::theme::{Scale, StatusTheme, threshold_color};
use crate::metrics::HostMetrics;
use crate::platform::BatteryReading;
use gpui::{Div, IntoElement, ScrollHandle, div, prelude::*};

fn meter(theme: StatusTheme, s: Scale, fraction: Option<f32>, height: f32, dim: bool) -> Div {
    let color = match (fraction, dim) {
        (_, true) | (None, _) => theme.faint(),
        (Some(fraction), false) => threshold_color(theme, fraction),
    };
    status_meter(theme, s(height), fraction.unwrap_or(0.0), color)
}

fn metric_row(
    theme: StatusTheme,
    s: Scale,
    label: &str,
    fraction: Option<f32>,
    value: String,
    dim: bool,
) -> Div {
    centered_row()
        .gap(s(12.))
        .text_size(s(HOST_METRIC_SIZE))
        .child(
            div()
                .w(s(48.))
                .flex_none()
                .text_color(theme.muted())
                .child(label.to_string()),
        )
        .child(meter(theme, s, fraction, 6., dim))
        .child(
            end_cell(s(152.))
                .flex_none()
                .text_color(value_color(theme, dim))
                .child(value),
        )
}

fn core_grid(theme: StatusTheme, s: Scale, cores: &[f32], dim: bool) -> Div {
    div()
        .grid()
        .grid_cols(core_grid_columns(cores) as u16)
        .gap_x(s(12.))
        .gap_y(s(CORE_GRID_ROW_GAP))
        .text_size(s(HOST_LABEL_SIZE))
        .children(cores.iter().enumerate().map(|(index, percent)| {
            centered_row()
                .gap(s(4.))
                .child(
                    div()
                        .w(s(16.))
                        .flex_none()
                        .text_color(theme.faint())
                        .child(index.to_string()),
                )
                .child(meter(theme, s, Some(percent / 100.0), 4., dim))
                .child(
                    end_cell(s(34.))
                        .flex_none()
                        .text_color(theme.muted())
                        .child(format!("{percent:.0}%")),
                )
        }))
}

fn battery_details(s: Scale, theme: StatusTheme, reading: Option<&BatteryReading>) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x(s(12.))
        .text_size(s(HOST_LABEL_SIZE))
        .child(div().text_color(theme.muted()).child("Battery"))
        .child(reading.map_or_else(|| "Unavailable".into(), |battery| battery.label.clone()))
        .children(reading.and_then(|battery| battery.net_watts).map(|watts| {
            div()
                .whitespace_nowrap()
                .child(format!("Net {watts:+.1} W"))
        }))
        .children(reading.filter(|battery| battery.on_battery).map(|battery| {
            let estimate = battery.remaining_seconds.map_or_else(
                || "Estimate unavailable".into(),
                |seconds| {
                    if seconds < 60 {
                        "<1m left".into()
                    } else {
                        format!("{} left", format_status_uptime(seconds))
                    }
                },
            );
            div().whitespace_nowrap().child(estimate)
        }))
}

pub(super) fn host_body(
    theme: StatusTheme,
    s: Scale,
    view: &FeedView,
    host: &HostMetrics,
    battery: Option<Option<&BatteryReading>>,
    scroll: &ScrollHandle,
) -> impl IntoElement {
    let dim = view.dim();
    let history = view.feed.host_history();
    let temperature_color = match host.temperature_celsius {
        _ if dim => theme.muted(),
        Some(t) if t >= 85.0 => theme.bad(),
        Some(t) if t >= 75.0 => theme.warn(),
        _ => theme.text(),
    };
    let network_header = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x(s(8.))
        .text_size(s(HOST_LABEL_SIZE))
        .child(div().text_color(theme.muted()).child("Net"))
        .child(
            div()
                .text_color(if dim { theme.muted() } else { theme.receive() })
                .child(format!("↓ {}", status_rate_text(host.network_receive_rate))),
        )
        .child(
            div()
                .text_color(if dim { theme.muted() } else { theme.send() })
                .child(format!("↑ {}", status_rate_text(host.network_send_rate))),
        );
    let cpu_header = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(s(HOST_DETAIL_GAP))
        .text_size(s(HOST_LABEL_SIZE))
        .child(div().text_color(theme.muted()).child("CPU"))
        .child(
            div()
                .text_color(value_color(theme, dim))
                .child(status_percent_text(host.cpu_percent)),
        )
        .child(div().flex_1())
        .children(host.temperature_celsius.map(|t| {
            div()
                .text_color(temperature_color)
                .child(format_temperature(t, view.formats.temperature))
        }))
        .children(host.load_1m.map(|load| {
            div()
                .text_color(theme.muted())
                .child(format!("load {load:.2}"))
        }));
    div()
        .id("host-detail-scroll")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .track_scroll(scroll)
        .flex()
        .flex_col()
        .gap(s(HOST_DETAIL_GAP))
        .child(cpu_header)
        .child(
            status_column()
                .h(s(HOST_CPU_HISTORY_HEIGHT))
                .flex_none()
                .child(cpu_graph(s, theme, &history.cpu_percent, dim)),
        )
        .child(network_header)
        .child(
            status_column()
                .h(s(HOST_NETWORK_HISTORY_HEIGHT))
                .flex_none()
                .child(network_graph(s, theme, history, dim)),
        )
        .child(
            status_column().gap(s(HOST_DETAIL_GAP)).children(
                [
                    ("Mem", host.memory_used_bytes.zip(host.memory_total_bytes)),
                    ("Disk", host.disk_used_bytes.zip(host.disk_total_bytes)),
                ]
                .map(|(label, usage)| {
                    let fraction = usage.and_then(|(used, total)| usage_fraction(used, total));
                    let text = usage.map_or_else(
                        || "—".into(),
                        |(used, total)| format_status_usage(used, total),
                    );
                    metric_row(theme, s, label, fraction, text, dim)
                }),
            ),
        )
        .children(battery.map(|reading| battery_details(s, theme, reading)))
        .when(!host.core_percents.is_empty(), |body| {
            body.child(core_grid(theme, s, &host.core_percents, dim))
        })
}
