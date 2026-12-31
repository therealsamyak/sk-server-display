use super::frame::{list_row, status_dot};
use super::layout::stacked_height;
use super::{ExpandedPanel, FeedView, PANEL_LINE_HEIGHT, PanelMode};
use crate::dashboard::elements::{
    centered_row, colored, meter_row, scroll_area, status_column, usage_meter,
};
use crate::dashboard::format::{
    format_status_uptime, format_status_usage, format_temperature, status_percent_text,
    status_rate_text, usage_fraction,
};
use crate::dashboard::graph::{cpu_graph, network_graph};
use crate::metrics::{FeedFreshness, HostMetrics, HostPresence};
use crate::platform::BatteryReading;
use gpui::{AnyElement, Div, div, prelude::*};

const DETAIL_GAP: f32 = 8.;
const LABEL_SIZE: f32 = 13.;
const METRIC_SIZE: f32 = 14.;
const CPU_GRAPH_HEIGHT: f32 = 40.;
const NETWORK_GRAPH_HEIGHT: f32 = 48.;
const CORE_ROW_GAP: f32 = 6.;

fn core_columns(host: &HostMetrics) -> usize {
    if host.core_percents.len() > 8 { 4 } else { 2 }
}

/// Height of the rows that [`host_details`] draws.
pub(super) fn host_detail_height(host: &HostMetrics, has_battery: bool) -> f32 {
    const LABEL_ROW: f32 = LABEL_SIZE * PANEL_LINE_HEIGHT;
    const METRIC_ROW: f32 = METRIC_SIZE * PANEL_LINE_HEIGHT;
    let graphs = 2. * LABEL_ROW + CPU_GRAPH_HEIGHT + NETWORK_GRAPH_HEIGHT;
    let mut height = graphs + 2. * METRIC_ROW + 5. * DETAIL_GAP;
    if has_battery {
        height += DETAIL_GAP + LABEL_ROW;
    }
    let core_rows = host.core_percents.len().div_ceil(core_columns(host));
    if core_rows > 0 {
        height += DETAIL_GAP + stacked_height(core_rows, LABEL_ROW, CORE_ROW_GAP);
    }
    height
}

pub(super) fn host_panel(view: &FeedView, host: &HostMetrics) -> Div {
    match view.mode {
        PanelMode::Card { .. } => {
            let uptime = host.uptime_seconds;
            let uptime = uptime.map(|uptime| format!("up {}", format_status_uptime(uptime)));
            view.panel_frame(None, uptime, Some(host_summary(view, host)))
        }
        PanelMode::Expanded(expanded) => {
            view.panel_frame(None, None, Some(host_details(view, host, expanded)))
        }
    }
}

/// One line with the battery or state of the host, and its three main values.
fn host_summary(view: &FeedView, host: &HostMetrics) -> AnyElement {
    let (s, values) = (view.s, view.values);
    let is_live = view.freshness == FeedFreshness::Live;
    let state = if view.battery.is_some() {
        view.battery_label()
    } else {
        is_live.then(|| {
            centered_row()
                .gap(s(10.))
                .text_color(values.text())
                .child(status_dot(s, values.ok()))
                .child("online")
        })
    };
    let percent = |usage: Option<(u64, u64)>| {
        let fraction = usage.and_then(|(used, total)| usage_fraction(used, total));
        fraction.map(|fraction| fraction * 100.)
    };
    let [memory, disk] = memory_and_disk(host).map(percent);
    let metrics =
        [("CPU", host.cpu_percent), ("Mem", memory), ("Disk", disk)].map(|(label, percent)| {
            centered_row()
                .gap(s(4.))
                .child(colored(values.muted(), label))
                .child(colored(values.text(), status_percent_text(percent)))
        });
    centered_row()
        .gap(s(8.))
        .text_size(s(13.))
        .child(div().flex_1().min_w_0().children(state))
        .child(
            centered_row()
                .flex_none()
                .gap(s(8.))
                .whitespace_nowrap()
                .children(metrics),
        )
        .into_any_element()
}

/// Host card for a host without metrics now: its Tailscale presence.
pub(super) fn presence_panel(view: &FeedView, host: &HostPresence) -> Div {
    let (s, theme, values) = (view.s, view.theme, view.values);
    let HostPresence {
        device,
        metrics_error,
    } = host;
    let row = if device.online {
        list_row(s, values.ok(), "online".into()).text_color(values.text())
    } else {
        let seen = device.last_seen;
        let state = seen.map_or_else(
            || "offline".into(),
            |at| format!("offline, seen {}", view.ago(at)),
        );
        list_row(s, theme.faint(), state).text_color(theme.muted())
    };
    let body = match (view.mode, metrics_error) {
        (PanelMode::Expanded(_), Some(error)) => status_column()
            .gap(s(6.))
            .text_size(s(14.))
            .child(row)
            .child(colored(theme.muted(), device.os.clone()))
            .child(missing_metrics_note(view, device.online, error)),
        // Keep the state and OS on one line in the collapsed host card.
        (PanelMode::Card { .. }, Some(_)) if device.online => {
            row.child(colored(theme.muted(), "No metrics").flex_none())
        }
        (PanelMode::Card { .. } | PanelMode::Expanded(_), _) => {
            row.child(colored(theme.muted(), device.os.clone()).flex_none())
        }
    };
    view.panel_frame(None, None, Some(body.into_any_element()))
}

/// Why the card shows no metrics. An offline host is a normal state, so its note
/// is gray. An online host whose Glances does not answer gets an amber note.
fn missing_metrics_note(view: &FeedView, online: bool, error: &str) -> Div {
    let faint = view.theme.faint();
    let note = status_column().gap((view.s)(2.)).text_size((view.s)(13.));
    if online {
        let color = view.value_text(view.theme.warn());
        note.child(colored(color, "Glances metrics unavailable."))
            .child(colored(faint, error.to_owned()).truncate())
    } else {
        note.child(colored(
            faint,
            "Metrics show again when the host is online.",
        ))
    }
}

/// Body of the expanded card. [`host_detail_height`] counts its rows.
fn host_details(view: &FeedView, host: &HostMetrics, expanded: &ExpandedPanel) -> AnyElement {
    let (s, theme, values) = (view.s, view.theme, view.values);
    let history = view.feed.host_history();
    let labels = |label: &'static str| {
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(s(DETAIL_GAP))
            .text_size(s(LABEL_SIZE))
            .child(colored(theme.muted(), label))
    };
    let cpu = labels("CPU")
        .child(colored(
            values.text(),
            status_percent_text(host.cpu_percent),
        ))
        .child(div().flex_1())
        .children(host.temperature_celsius.map(|celsius| {
            let color = match celsius {
                85.0.. => theme.bad(),
                75.0.. => theme.warn(),
                _ => theme.text(),
            };
            let text = format_temperature(celsius, view.formats.temperature);
            colored(view.value_text(color), text)
        }))
        .children(
            host.load_1m
                .map(|load| colored(theme.muted(), format!("load {load:.2}"))),
        );
    let network = labels("Net").children(network_rates(
        host,
        view.value_text(theme.receive()),
        view.value_text(theme.send()),
    ));
    let graph = |height, graph| status_column().h(s(height)).flex_none().child(graph);
    let [memory, disk] = memory_and_disk(host);
    let usage = [("Mem", memory), ("Disk", disk)].map(|(label, usage)| {
        let fraction = usage.and_then(|(used, total)| usage_fraction(used, total));
        let text = usage.map_or("—".into(), |(used, total)| {
            format_status_usage(used, total)
        });
        let meter = usage_meter(values, s(6.), fraction);
        meter_row(
            s,
            (48., colored(theme.muted(), label)),
            meter,
            (152., colored(values.text(), text)),
        )
        .gap(s(12.))
        .text_size(s(METRIC_SIZE))
    });
    let cores = host
        .core_percents
        .iter()
        .enumerate()
        .map(|(index, percent)| {
            meter_row(
                s,
                (16., colored(theme.faint(), index.to_string())),
                usage_meter(values, s(4.), Some(percent / 100.)),
                (34., colored(theme.muted(), format!("{percent:.0}%"))),
            )
            .gap(s(4.))
        });
    let core_grid = div()
        .grid()
        .grid_cols(core_columns(host) as u16)
        .gap_x(s(12.))
        .gap_y(s(CORE_ROW_GAP))
        .text_size(s(LABEL_SIZE))
        .children(cores);
    let battery = view.battery.map(|_| {
        let battery = view.battery_reading();
        labels("Battery")
            .gap_x(s(12.))
            .children(battery_texts(battery).map(|text| div().whitespace_nowrap().child(text)))
    });
    scroll_area("host-detail-scroll", &expanded.scroll)
        .flex()
        .flex_col()
        .gap(s(DETAIL_GAP))
        .child(cpu)
        .child(graph(
            CPU_GRAPH_HEIGHT,
            cpu_graph(s, values, &history.cpu_percent),
        ))
        .child(network)
        .child(graph(
            NETWORK_GRAPH_HEIGHT,
            network_graph(s, values, history),
        ))
        .children(usage)
        .children(battery)
        .when(!host.core_percents.is_empty(), |body| body.child(core_grid))
        .into_any_element()
}

/// Used and total bytes of the memory and the disk.
pub(in crate::dashboard) fn memory_and_disk(host: &HostMetrics) -> [Option<(u64, u64)>; 2] {
    [
        host.memory_used_bytes.zip(host.memory_total_bytes),
        host.disk_used_bytes.zip(host.disk_total_bytes),
    ]
}

/// Receive and send rate of a host in these colors.
pub(in crate::dashboard) fn network_rates(
    host: &HostMetrics,
    receive: gpui::Hsla,
    send: gpui::Hsla,
) -> [Div; 2] {
    [
        ("↓", host.network_receive_rate, receive),
        ("↑", host.network_send_rate, send),
    ]
    .map(|(arrow, rate, color)| colored(color, format!("{arrow} {}", status_rate_text(rate))))
}

/// Charge, power and remaining time, as far as the system reports them.
fn battery_texts(battery: Option<&BatteryReading>) -> impl Iterator<Item = String> {
    let label = battery.map_or("Unavailable".into(), |battery| battery.label.clone());
    let power = battery.and_then(|battery| battery.net_watts);
    let left = battery.filter(|battery| battery.on_battery);
    let left = left.map(|battery| match battery.remaining_seconds {
        None => "Estimate unavailable".into(),
        Some(0..60) => "<1m left".into(),
        Some(seconds) => format!("{} left", format_status_uptime(seconds)),
    });
    let power = power.map(|watts| format!("Net {watts:+.1} W"));
    [Some(label), power, left].into_iter().flatten()
}
