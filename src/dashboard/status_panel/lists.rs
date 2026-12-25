use super::frame::{empty_body, feed_panel, list_row};
use super::{CardedTailnetDevices, FeedView};
use crate::dashboard::status_elements::{end_cell, status_column};
use crate::dashboard::status_format::format_status_bytes;
use crate::dashboard::status_service_history::{service_history_strip, service_state_color};
use crate::dashboard::status_theme::{Scale, StatusTheme};
use crate::metrics::{DiskHealth, DiskState, FeedData, ServiceHealth, ServiceState};
use gpui::{AnyElement, Div, div, prelude::*, relative};

fn list_body(s: Scale, rows: impl IntoIterator<Item = Div>) -> AnyElement {
    status_column().gap(s(8.)).children(rows).into_any_element()
}

pub(super) fn services_panel(s: Scale, view: &FeedView) -> Div {
    let theme = StatusTheme(view.style.palette);
    let reading = match view.reading() {
        Some(FeedData::Services(services)) => Some(services),
        _ => None,
    };
    let summary = reading.map(|services| {
        let up = services
            .iter()
            .filter(|service| service.state() == ServiceState::Up)
            .count();
        format!("{up}/{} up", services.len())
    });
    let Some(scroll) = view.detail_scroll else {
        return feed_panel(s, view, summary, div().into_any_element(), true)
            .justify_center()
            .gap_0();
    };
    let Some(services) = reading else {
        return feed_panel(s, view, summary, empty_body(s, view, false), false);
    };
    let mut services: Vec<&ServiceHealth> = services.iter().collect();
    let rank = |state: ServiceState| match state {
        ServiceState::Down => 0,
        ServiceState::Pending => 1,
        ServiceState::Unknown => 2,
        ServiceState::Maintenance => 3,
        ServiceState::Up => 4,
    };
    services.sort_by(|a, b| {
        rank(a.state())
            .cmp(&rank(b.state()))
            .then(a.name.cmp(&b.name))
    });
    let rows = services.into_iter().map(|service| {
        let color = if view.dim() {
            theme.faint()
        } else {
            service_state_color(theme, service.state())
        };
        list_row(s, color, service.name.clone(), None).child(service_history_strip(
            s,
            theme,
            service,
            view.dim(),
        ))
    });
    let body = div()
        .id("expanded-service-list")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .track_scroll(scroll)
        .child(list_body(s, rows));
    feed_panel(s, view, summary, body.into_any_element(), false)
}

pub(super) fn disks_panel(s: Scale, view: &FeedView) -> Div {
    let theme = StatusTheme(view.style.palette);
    let Some(FeedData::Disks(disks)) = view.reading() else {
        return feed_panel(s, view, None, empty_body(s, view, false), false);
    };
    let dim = view.dim();
    let passed = disks
        .iter()
        .filter(|d| d.state == DiskState::Passed)
        .count();
    let rows = disks.iter().map(|disk: &DiskHealth| {
        let (color, state) = match disk.state {
            DiskState::Unknown => (theme.muted(), "unknown"),
            DiskState::Passed => (theme.ok(), ""),
            DiskState::FailedSmart => (theme.bad(), "SMART failed"),
            DiskState::FailedScrutiny => (theme.warn(), "threshold"),
            DiskState::FailedBoth => (theme.bad(), "failed"),
        };
        let color = if dim { theme.faint() } else { color };
        list_row(s, color, disk.device.clone(), None).children(
            [
                (
                    disk.temperature_celsius
                        .map_or(String::new(), |t| format!("{t:.0}°C")),
                    40.,
                    theme.muted(),
                ),
                (
                    disk.capacity_bytes
                        .map(format_status_bytes)
                        .unwrap_or_default(),
                    64.,
                    theme.muted(),
                ),
                (state.to_string(), 80., color),
            ]
            .into_iter()
            .map(|(text, width, color)| {
                end_cell(s(width)).flex_none().text_color(color).child(text)
            }),
        )
    });
    feed_panel(
        s,
        view,
        Some(format!("{passed}/{} passed", disks.len())),
        list_body(s, rows),
        false,
    )
}

pub(super) fn tailnet_panel(s: Scale, view: &FeedView, carded: &CardedTailnetDevices) -> Div {
    let theme = StatusTheme(view.style.palette);
    let Some(FeedData::Tailnet(devices)) = view.reading() else {
        return feed_panel(s, view, None, empty_body(s, view, false), false);
    };
    let devices: Vec<_> = carded.visible_devices(devices).collect();
    let dim = view.dim();
    let online = devices.iter().filter(|d| d.online).count();
    let rows = devices.iter().map(|device| {
        let color = match (dim, device.online) {
            (true, _) | (_, false) => theme.faint(),
            (_, true) => theme.ok(),
        };
        let offline = (!device.online).then(|| {
            device
                .last_seen
                .map_or_else(|| "offline".into(), |at| view.ago(at))
        });
        list_row(s, color, device.name.clone(), None)
            .when(!device.online, |row| row.text_color(theme.muted()))
            .when(!device.os.is_empty() || offline.is_some(), |row| {
                row.child(
                    div()
                        .flex()
                        .flex_none()
                        .max_w(relative(0.6))
                        .items_center()
                        .gap(s(10.))
                        .text_color(theme.muted())
                        .when(!device.os.is_empty(), |details| {
                            details.child(div().min_w_0().truncate().child(device.os.clone()))
                        })
                        .children(
                            offline.map(|text| div().flex_none().whitespace_nowrap().child(text)),
                        ),
                )
            })
    });
    feed_panel(
        s,
        view,
        Some(format!("{online}/{} online", devices.len())),
        list_body(s, rows),
        false,
    )
}
