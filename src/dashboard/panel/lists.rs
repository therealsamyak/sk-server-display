use super::failing_services::{failing_service_rows, service_row};
use super::frame::{empty_body, feed_panel, list_row, status_dot};
use super::layout::SERVICE_SUMMARY_PADDING;
use super::{CardedTailnetDevices, FeedView};
use crate::config::TemperatureUnit;
use crate::dashboard::elements::{centered_row, end_cell, status_column};
use crate::dashboard::format::{format_status_bytes, format_status_usage, format_temperature};
use crate::dashboard::service_history::HISTORY_SLOTS;
use crate::dashboard::theme::{Scale, StatusTheme};
use crate::metrics::{DiskHealth, DiskState, DiskVolume, FeedData, ServiceHealth, ServiceState};
use gpui::{AnyElement, Div, Hsla, PathBuilder, canvas, div, point, prelude::*, relative};

fn list_body(s: Scale, rows: impl IntoIterator<Item = impl IntoElement>) -> AnyElement {
    status_column()
        .gap(s(LIST_ROW_GAP))
        .children(rows)
        .into_any_element()
}

pub(super) fn services_panel(s: Scale, view: &FeedView, lists_failures: bool) -> Div {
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
        return match reading
            .filter(|_| lists_failures)
            .and_then(|services| failing_service_rows(s, view, services))
        {
            // The header keeps the place that it has without the rows.
            Some(rows) => feed_panel(s, view, summary, rows.into_any_element(), true)
                .py(s(SERVICE_SUMMARY_PADDING))
                .gap(s(LIST_ROW_GAP)),
            None => feed_panel(s, view, summary, div().into_any_element(), true)
                .justify_center()
                .gap_0(),
        };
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
    let rows = services
        .into_iter()
        .enumerate()
        .map(|(index, service)| service_row(s, view, service, index, HISTORY_SLOTS));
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
        DiskState::FailedScrutiny => "threshold",
        DiskState::FailedSmart | DiskState::FailedBoth => "error",
    }
}

fn disk_size_text(volume: &DiskVolume) -> String {
    match (volume.used_bytes, volume.capacity_bytes) {
        (Some(used), Some(size)) => format_status_usage(used, size),
        (_, Some(capacity)) => format_status_bytes(capacity),
        _ => String::new(),
    }
}

/// Temperature of a drive that passed, or the state of another drive.
fn disk_detail_text(drive: &DiskHealth, unit: TemperatureUnit, shows_usage: bool) -> String {
    let state = disk_state_label(drive.state);
    let temperature = drive
        .temperature_celsius
        .map_or(String::new(), |celsius| format_temperature(celsius, unit));
    // The narrowest card has no room for both next to used space.
    if shows_usage && !state.is_empty() {
        return state.into();
    }
    format!("{temperature} {state}").trim().into()
}

fn longest_text_width(lengths: impl Iterator<Item = usize>) -> f32 {
    const CHARACTER_WIDTH: f32 = 8.6;
    lengths.max().unwrap_or_default() as f32 * CHARACTER_WIDTH
}

/// Space between two list rows, in design pixels.
pub(super) const LIST_ROW_GAP: f32 = 8.;

/// Lines from the drives of a volume to its size. The lines of a RAID array meet
/// in one, with the RAID level above it. One drive has a straight line.
fn disk_volume_lines(s: Scale, volume: &DiskVolume, line: Hsla, text: Hsla) -> Div {
    const JOINT: f32 = 10.;
    let drives = volume.drives.len();
    let [gap, joint, radius, width] = [LIST_ROW_GAP, JOINT, 5., 1.5].map(s);
    let lines = canvas(
        |_, _, _| {},
        move |bounds, (), window, _| {
            let row = (bounds.size.height + gap) / drives as f32;
            let first = bounds.top() + (row - gap) / 2.;
            let last = first + row * (drives - 1) as f32;
            let middle = (first + last) / 2.;
            let (left, right) = (bounds.left(), bounds.right());
            let joint = left + joint;
            let mut lines = PathBuilder::stroke(width);
            if drives > 1 {
                lines.move_to(point(left, first));
                lines.line_to(point(joint - radius, first));
                lines.curve_to(point(joint, first + radius), point(joint, first));
                lines.line_to(point(joint, last - radius));
                lines.curve_to(point(joint - radius, last), point(joint, last));
                lines.line_to(point(left, last));
                for inner in 1..drives - 1 {
                    let y = first + row * inner as f32;
                    lines.move_to(point(left, y));
                    lines.line_to(point(joint, y));
                }
            }
            lines.move_to(point(if drives > 1 { joint } else { left }, middle));
            lines.line_to(point(right, middle));
            match lines.build() {
                Ok(path) => window.paint_path(path, line),
                Err(error) => log::debug!("disk lines not drawn: {error}"),
            }
        },
    )
    .absolute()
    .inset_0();
    div()
        .relative()
        .flex_1()
        .min_w(s(20.))
        .self_stretch()
        .child(lines)
        .children(volume.raid_level.map(|level| {
            div()
                .absolute()
                .left(s(JOINT + 4.))
                .bottom(relative(0.5))
                .pb(s(2.))
                .whitespace_nowrap()
                .text_size(s(11.))
                .line_height(relative(1.))
                .text_color(text)
                .child(level.to_string())
        }))
}

pub(super) fn disks_panel(s: Scale, view: &FeedView) -> Div {
    let theme = StatusTheme(view.style.palette);
    let Some(FeedData::Disks(volumes)) = view.reading() else {
        return feed_panel(s, view, None, empty_body(s, view, false), false);
    };
    let dim = view.dim();
    let unit = view.formats.temperature;
    let drives = || volumes.iter().flat_map(|volume| &volume.drives);
    let passed = drives().filter(|d| d.state == DiskState::Passed).count();
    let shows_usage = volumes.iter().any(|volume| volume.used_bytes.is_some());
    let name_width = longest_text_width(drives().map(|drive| drive.device.chars().count()));
    let detail_width = longest_text_width(
        drives().map(|drive| disk_detail_text(drive, unit, shows_usage).chars().count()),
    );
    let drive_row = |drive: &DiskHealth| {
        let color = match drive.state {
            _ if dim => theme.faint(),
            DiskState::Unknown => theme.muted(),
            DiskState::Passed => theme.ok(),
            DiskState::FailedScrutiny => theme.warn(),
            DiskState::FailedSmart | DiskState::FailedBoth => theme.bad(),
        };
        let detail_color = match drive.state {
            DiskState::Passed => theme.muted(),
            _ => color,
        };
        centered_row()
            .gap(s(10.))
            .child(status_dot(s, color))
            .child(
                div()
                    .w(s(name_width))
                    .min_w_0()
                    .truncate()
                    .child(drive.device.clone()),
            )
            .child(
                end_cell(s(detail_width))
                    .flex_none()
                    .whitespace_nowrap()
                    .text_color(detail_color)
                    .child(disk_detail_text(drive, unit, shows_usage)),
            )
    };
    let rows = volumes.iter().map(|volume| {
        let line_color = if dim { theme.faint() } else { theme.muted() }.opacity(0.6);
        div()
            .flex()
            .items_center()
            .gap(s(8.))
            .text_size(s(14.))
            .child(
                status_column()
                    .min_w_0()
                    .gap(s(LIST_ROW_GAP))
                    .children(volume.drives.iter().map(drive_row)),
            )
            .child(disk_volume_lines(s, volume, line_color, theme.muted()))
            .child(
                div()
                    .flex_none()
                    .whitespace_nowrap()
                    .text_color(theme.muted())
                    .child(disk_size_text(volume)),
            )
    });
    feed_panel(
        s,
        view,
        Some(format!("{passed}/{} passed", drives().count())),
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
    fn disk_details_show_the_state_and_fit_beside_used_space() {
        let drive = |state| DiskHealth {
            device: "sda".into(),
            used_bytes: None,
            capacity_bytes: None,
            state,
            temperature_celsius: Some(40.),
        };
        let text = |state, shows_usage| {
            disk_detail_text(&drive(state), TemperatureUnit::Fahrenheit, shows_usage)
        };
        assert_eq!(text(DiskState::Passed, true), "104°F");
        assert_eq!(text(DiskState::FailedSmart, true), "error");
        assert_eq!(text(DiskState::FailedSmart, false), "104°F error");
        for state in [
            DiskState::Unknown,
            DiskState::FailedScrutiny,
            DiskState::FailedBoth,
        ] {
            assert!(text(state, true).len() <= "threshold".len());
        }
    }

    #[test]
    fn disk_size_shows_used_space_when_known() {
        const GIB: u64 = 1 << 30;
        let mut volume = DiskVolume {
            raid_level: None,
            drives: vec![],
            used_bytes: Some(450 * GIB),
            capacity_bytes: Some(900 * GIB),
        };
        assert_eq!(disk_size_text(&volume), "450.0 / 900.0 GiB");
        volume.used_bytes = None;
        assert_eq!(disk_size_text(&volume), "900 GiB");
        volume.capacity_bytes = None;
        assert_eq!(disk_size_text(&volume), "");
    }
}
