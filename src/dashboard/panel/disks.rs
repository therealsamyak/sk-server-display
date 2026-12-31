use super::FeedView;
use super::frame::status_dot;
use super::layout::LIST_ROW_GAP;
use crate::config::TemperatureUnit;
use crate::dashboard::elements::{centered_row, colored, end_cell, painted, status_column};
use crate::dashboard::format::{format_status_bytes, format_status_usage, format_temperature};
use crate::dashboard::theme::Scale;
use crate::metrics::{DiskHealth, DiskState, DiskVolume};
use gpui::{Div, Hsla, PathBuilder, div, point, prelude::*, relative};

pub(super) fn disks_panel(view: &FeedView, volumes: &[DiskVolume]) -> Div {
    let (s, theme) = (view.s, view.theme);
    let shows_usage = volumes.iter().any(|volume| volume.used_bytes.is_some());
    let detail =
        |drive: &DiskHealth| disk_detail_text(drive, view.formats.temperature, shows_usage);
    let drives: Vec<_> = volumes.iter().flat_map(|volume| &volume.drives).collect();
    let passed = drives
        .iter()
        .filter(|drive| drive.state == DiskState::Passed);
    let fact = format!("{}/{} passed", passed.count(), drives.len());
    let name_width = longest_text_width(drives.iter().map(|drive| drive.device.clone()));
    let detail_width = longest_text_width(drives.iter().map(|drive| detail(drive)));
    let drive_row = |drive: &DiskHealth| {
        let (dot, text) = match drive.state {
            DiskState::Passed => (view.values.ok(), theme.muted()),
            DiskState::Unknown => (theme.muted(), theme.muted()),
            DiskState::FailedScrutiny => (view.values.warn(), view.values.warn()),
            DiskState::FailedSmart | DiskState::FailedBoth => {
                (view.values.bad(), view.values.bad())
            }
        };
        centered_row()
            .gap(s(10.))
            .child(status_dot(s, dot))
            .child(
                div()
                    .w(s(name_width))
                    .min_w_0()
                    .truncate()
                    .child(drive.device.clone()),
            )
            .child(
                end_cell(s(detail_width))
                    .whitespace_nowrap()
                    .child(colored(text, detail(drive))),
            )
    };
    let rows = volumes.iter().map(|volume| {
        let drives = status_column().min_w_0().gap(s(LIST_ROW_GAP));
        let size = colored(theme.muted(), disk_size_text(volume));
        centered_row()
            .gap(s(8.))
            .text_size(s(14.))
            .child(drives.children(volume.drives.iter().map(drive_row)))
            .child(disk_volume_lines(s, volume, theme.muted()))
            .child(size.flex_none().whitespace_nowrap())
    });
    let list = status_column().gap(s(LIST_ROW_GAP)).children(rows);
    view.panel_frame(None, Some(fact), Some(list.into_any_element()))
}

fn disk_size_text(volume: &DiskVolume) -> String {
    match (volume.used_bytes, volume.capacity_bytes) {
        (Some(used), Some(size)) => format_status_usage(used, size),
        (None, Some(capacity)) => format_status_bytes(capacity),
        (_, None) => String::new(),
    }
}

/// Temperature of a drive that passed, or the state of another drive.
fn disk_detail_text(drive: &DiskHealth, unit: TemperatureUnit, shows_usage: bool) -> String {
    let temperature = drive
        .temperature_celsius
        .map_or(String::new(), |celsius| format_temperature(celsius, unit));
    let state = match drive.state {
        DiskState::Passed => return temperature,
        DiskState::Unknown => "unknown",
        DiskState::FailedScrutiny => "threshold",
        DiskState::FailedSmart | DiskState::FailedBoth => "error",
    };
    // The narrowest card has no room for both next to used space.
    if shows_usage || temperature.is_empty() {
        return state.into();
    }
    format!("{temperature} {state}")
}

fn longest_text_width(texts: impl Iterator<Item = String>) -> f32 {
    const CHARACTER_WIDTH: f32 = 8.6;
    let longest = texts.map(|text| text.chars().count()).max();
    longest.unwrap_or_default() as f32 * CHARACTER_WIDTH
}

/// Lines from the drives of a volume to its size. The lines of a RAID array meet
/// in one, with the RAID level above it. One drive has a straight line.
fn disk_volume_lines(s: Scale, volume: &DiskVolume, color: Hsla) -> Div {
    const JOINT: f32 = 10.;
    let drives = volume.drives.len();
    let [gap, joint, radius, width] = [LIST_ROW_GAP, JOINT, 5., 1.5].map(s);
    let lines = painted(move |bounds, window| {
        let row = (bounds.size.height + gap) / drives as f32;
        let first = bounds.top() + (row - gap) / 2.;
        let last = first + row * (drives - 1) as f32;
        let left = bounds.left();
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
        let middle = (first + last) / 2.;
        lines.move_to(point(if drives > 1 { joint } else { left }, middle));
        lines.line_to(point(bounds.right(), middle));
        match lines.build() {
            Ok(path) => window.paint_path(path, color.opacity(0.6)),
            Err(error) => log::debug!("disk lines not drawn: {error}"),
        }
    });
    let raid_level = volume.raid_level.map(|level| {
        colored(color, level.to_string())
            .absolute()
            .left(s(JOINT + 4.))
            .bottom(relative(0.5))
            .pb(s(2.))
            .whitespace_nowrap()
            .text_size(s(11.))
            .line_height(relative(1.))
    });
    div()
        .relative()
        .flex_1()
        .min_w(s(20.))
        .self_stretch()
        .child(lines.absolute().inset_0())
        .children(raid_level)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disk_details_show_the_state_and_fit_beside_used_space() {
        for (state, shows_usage, text) in [
            (DiskState::Passed, true, "104°F"),
            (DiskState::FailedSmart, true, "error"),
            (DiskState::FailedSmart, false, "104°F error"),
            (DiskState::FailedScrutiny, true, "threshold"),
        ] {
            let drive = DiskHealth {
                device: "sda".into(),
                used_bytes: None,
                capacity_bytes: None,
                state,
                temperature_celsius: Some(40.),
            };
            let unit = TemperatureUnit::Fahrenheit;
            assert_eq!(disk_detail_text(&drive, unit, shows_usage), text);
        }
    }
}
