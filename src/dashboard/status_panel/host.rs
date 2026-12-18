use super::FeedView;
use super::frame::{compact_poll_error, empty_body, feed_panel, list_row, status_dot, value_color};
use super::metrics::host_body;
use crate::dashboard::status_elements::{centered_row, status_column};
use crate::dashboard::status_format::{format_status_uptime, status_percent_text};
use crate::dashboard::status_theme::{Scale, StatusTheme};
use crate::metrics::{FeedData, FeedFreshness, HostMetrics, HostPresence, TailnetDevice};
use crate::platform::BatteryReading;
use gpui::{Div, div, prelude::*};

pub(super) fn host_panel(
    s: Scale,
    view: &FeedView,
    battery: Option<Option<&BatteryReading>>,
) -> Div {
    let detail = view.detail_scroll.is_some();
    let theme = StatusTheme(view.style.palette);
    let battery_label = battery
        .flatten()
        .filter(|_| !detail)
        .map(|reading| host_battery_label(s, theme, reading));
    let host = match view.reading() {
        Some(FeedData::Host(host)) => host,
        Some(FeedData::HostPresence(_)) => return presence_panel(s, view, !detail),
        _ => {
            let (body, empty) = match (detail, battery_label) {
                (true, _) => (empty_body(s, view, false), false),
                (false, Some(label)) => (label.into_any_element(), false),
                (false, None) => match compact_poll_error(s, view) {
                    Some(error) => (error.into_any_element(), false),
                    None => (div().into_any_element(), true),
                },
            };
            return feed_panel(s, view, None, body, !detail)
                .when(empty, |panel| panel.justify_center().gap_0());
        }
    };
    if let Some(scroll) = view.detail_scroll {
        let body = host_body(
            theme,
            s,
            host,
            view.feed.host_history(),
            view.dim(),
            battery,
            scroll,
        );
        return feed_panel(s, view, None, body.into_any_element(), false);
    }
    let HostSummary { uptime, values } = HostSummary::from_metrics(host);
    let status = if battery.is_some() {
        battery_label
    } else {
        (view.freshness == FeedFreshness::Live).then(|| {
            centered_row()
                .gap(s(10.))
                .text_color(theme.text())
                .child(status_dot(s, theme.ok()))
                .child("online")
        })
    };
    let body = host_summary(theme, s, status, values, view.dim());
    feed_panel(s, view, uptime, body.into_any_element(), true)
}

fn host_battery_label(s: Scale, theme: StatusTheme, reading: &BatteryReading) -> Div {
    div()
        .truncate()
        .text_size(s(13.))
        .text_color(theme.text())
        .child(reading.label.clone())
}

/// Text shown by the compact host card, independent of its full metric history.
#[derive(PartialEq, Eq)]
pub(super) struct HostSummary {
    uptime: Option<String>,
    values: [String; 3],
}

impl HostSummary {
    pub(super) fn from_metrics(host: &HostMetrics) -> Self {
        let percent = |part: Option<u64>, total: Option<u64>| {
            part.zip(total).filter(|(_, total)| *total > 0).map_or_else(
                || "—".into(),
                |(part, total)| format!("{:.0}%", part as f64 / total as f64 * 100.),
            )
        };
        Self {
            uptime: host
                .uptime_seconds
                .map(|up| format!("up {}", format_status_uptime(up))),
            values: [
                status_percent_text(host.cpu_percent),
                percent(host.memory_used_bytes, host.memory_total_bytes),
                percent(host.disk_used_bytes, host.disk_total_bytes),
            ],
        }
    }
}

fn host_summary(
    theme: StatusTheme,
    s: Scale,
    status: Option<Div>,
    values: [String; 3],
    dim: bool,
) -> Div {
    centered_row()
        .gap(s(8.))
        .text_size(s(13.))
        .child(div().flex_1().min_w_0().children(status))
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(s(8.))
                .whitespace_nowrap()
                .children(
                    ["CPU", "Mem", "Disk"]
                        .into_iter()
                        .zip(values)
                        .map(|(label, value)| {
                            centered_row()
                                .gap(s(4.))
                                .child(div().text_color(theme.muted()).child(label))
                                .child(div().text_color(value_color(theme, dim)).child(value))
                        }),
                ),
        )
}

/// Host card for a host without metrics now: its Tailscale presence.
pub(super) fn presence_panel(s: Scale, view: &FeedView, compact: bool) -> Div {
    let theme = StatusTheme(view.style.palette);
    let Some(FeedData::HostPresence(HostPresence {
        device,
        metrics_error,
    })) = view.reading()
    else {
        return feed_panel(s, view, None, empty_body(s, view, compact), compact);
    };
    let dim = view.dim();
    let (dot, state) = if device.online {
        (theme.ok(), "online".to_string())
    } else {
        let seen = device
            .last_seen
            .map(|at| format!("offline, seen {}", view.ago(at)))
            .unwrap_or_else(|| "offline".into());
        (theme.faint(), seen)
    };
    let dot = if dim { theme.faint() } else { dot };
    let state_color = if device.online && !dim {
        theme.text()
    } else {
        theme.muted()
    };
    let state_row = list_row(s, dot, state, Some(state_color));
    let Some(error) = metrics_error.as_ref().filter(|_| !compact) else {
        // Keep the state and OS on one line in the collapsed host card.
        let row = state_row.child(div().flex_none().text_color(theme.muted()).child(
            if device.online && metrics_error.is_some() {
                "No metrics".into()
            } else {
                device.os.clone()
            },
        ));
        return feed_panel(s, view, None, row.into_any_element(), true);
    };
    let body = status_column()
        .gap(s(6.))
        .text_size(s(14.))
        .child(state_row)
        .child(div().text_color(theme.muted()).child(device.os.clone()))
        .child(presence_note(theme, s, device, error, dim));
    feed_panel(s, view, None, body.into_any_element(), compact)
}

/// Note under the presence card of a Glances host: why the card shows no
/// metrics. A host that is offline is a normal state, so its note is gray.
/// An online host whose Glances does not answer gets an amber note with the
/// error.
fn presence_note(
    theme: StatusTheme,
    s: Scale,
    device: &TailnetDevice,
    metrics_error: &str,
    dim: bool,
) -> Div {
    let note = status_column().gap(s(2.)).text_size(s(13.));
    match metrics_error {
        _ if !device.online => note
            .text_color(theme.faint())
            .child("Metrics show again when the host is online."),
        error => note
            .child(
                div()
                    .text_color(if dim { theme.muted() } else { theme.warn() })
                    .child("Glances does not answer."),
            )
            .child(
                div()
                    .text_color(theme.faint())
                    .truncate()
                    .child(error.to_string()),
            ),
    }
}
