use super::frame::{empty_body, feed_panel, list_row};
use super::{CardedTailnetDevices, FeedView};
use crate::dashboard::elements::{end_cell, status_column};
use crate::dashboard::format::{format_status_bytes, format_status_usage, format_temperature};
use crate::dashboard::service_history::{service_history_strip, service_state_color};
use crate::dashboard::theme::{Scale, StatusTheme};
use crate::metrics::{
    DiskHealth, DiskState, FeedData, ServiceHealth, ServiceState, TemperatureUnit,
};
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

fn disk_state_label(state: DiskState) -> &'static str {
    match state {
        DiskState::Unknown => "unknown",
        DiskState::Passed => "",
        DiskState::FailedSmart => "SMART failed",
        DiskState::FailedScrutiny => "threshold",
        DiskState::FailedBoth => "failed",
    }
}

fn disk_size_text(disk: &DiskHealth) -> String {
    match (disk.used_bytes, disk.capacity_bytes) {
        (Some(used), Some(size)) => format_status_usage(used, size),
        (_, Some(capacity)) => format_status_bytes(capacity),
        _ => String::new(),
    }
}

fn disk_temperature_text(disk: &DiskHealth, unit: TemperatureUnit) -> String {
    disk.temperature_celsius
        .map_or(String::new(), |celsius| format_temperature(celsius, unit))
}

fn longest_text_width(lengths: impl Iterator<Item = usize>) -> f32 {
    const CHARACTER_WIDTH: f32 = 8.6;
    lengths.max().unwrap_or_default() as f32 * CHARACTER_WIDTH
}

/// Widths of the temperature, size, and state columns. A zero width hides a column.
fn disk_column_widths(disks: &[DiskHealth], unit: TemperatureUnit) -> [f32; 3] {
    let size = longest_text_width(disks.iter().map(|disk| disk_size_text(disk).len())).max(72.);
    let state = longest_text_width(disks.iter().map(|disk| disk_state_label(disk.state).len()));
    // The narrowest card has no room for all three next to the disk name.
    let shows_usage = disks.iter().any(|disk| disk.used_bytes.is_some());
    let temperature = if shows_usage && state > 0. {
        0.
    } else {
        let lengths = disks
            .iter()
            .map(|disk| disk_temperature_text(disk, unit).chars().count());
        longest_text_width(lengths).max(40.)
    };
    [temperature, size, state]
}

pub(super) fn disks_panel(s: Scale, view: &FeedView) -> Div {
    let theme = StatusTheme(view.style.palette);
    let Some(FeedData::Disks(disks)) = view.reading() else {
        return feed_panel(s, view, None, empty_body(s, view, false), false);
    };
    let dim = view.dim();
    let unit = view.formats.temperature;
    let passed = disks
        .iter()
        .filter(|d| d.state == DiskState::Passed)
        .count();
    let [temperature_width, size_width, state_width] = disk_column_widths(disks, unit);
    let rows = disks.iter().map(|disk: &DiskHealth| {
        let state = disk_state_label(disk.state);
        let color = match disk.state {
            DiskState::Unknown => theme.muted(),
            DiskState::Passed => theme.ok(),
            DiskState::FailedScrutiny => theme.warn(),
            DiskState::FailedSmart | DiskState::FailedBoth => theme.bad(),
        };
        let color = if dim { theme.faint() } else { color };
        list_row(s, color, disk.device.clone(), None).children(
            [
                (
                    disk_temperature_text(disk, unit),
                    temperature_width,
                    theme.muted(),
                ),
                (disk_size_text(disk), size_width, theme.muted()),
                (state.to_string(), state_width, color),
            ]
            .into_iter()
            .filter(|(_, width, _)| *width > 0.)
            .map(|(text, width, color)| {
                end_cell(s(width))
                    .flex_none()
                    .whitespace_nowrap()
                    .text_color(color)
                    .child(text)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disk_columns_fit_the_longest_text() {
        const GIB: u64 = 1 << 30;
        let disk_column_widths =
            |disks: &[DiskHealth]| super::disk_column_widths(disks, TemperatureUnit::Fahrenheit);
        let disk = |state, used_bytes| DiskHealth {
            device: "sda".into(),
            used_bytes,
            capacity_bytes: Some(900 * GIB),
            state,
            temperature_celsius: None,
        };
        assert_eq!(disk_column_widths(&[]), [40., 72., 0.]);
        let passed = disk(DiskState::Passed, None);
        assert_eq!(
            disk_column_widths(std::slice::from_ref(&passed)),
            [40., 72., 0.]
        );
        let failed = disk(DiskState::FailedSmart, None);
        let [temperature, size, state] = disk_column_widths(&[passed.clone(), failed.clone()]);
        assert_eq!([temperature, size], [40., 72.]);
        assert!(state > 100.);

        let used = disk(DiskState::Passed, Some(450 * GIB));
        assert_eq!(disk_size_text(&used), "450.0 / 900.0 GiB");
        let [temperature, size, state] = disk_column_widths(&[passed, used.clone()]);
        assert!(size > 140.);
        assert_eq!([temperature, state], [40., 0.]);
        assert_eq!(disk_column_widths(&[used, failed.clone()])[0], 0.);

        let hot = DiskHealth {
            temperature_celsius: Some(40.),
            ..failed
        };
        assert!(disk_column_widths(&[hot])[0] >= 5. * 8.4, "104°F fits");
    }
}
