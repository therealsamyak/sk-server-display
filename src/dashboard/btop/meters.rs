use crate::{
    dashboard::{
        elements::{centered_row, end_cell, status_column, status_meter, status_text},
        format::{format_status_bytes, usage_fraction},
        theme::{Scale, StatusTheme, threshold_color},
    },
    metrics::HostMetrics,
};
use gpui::{ScrollHandle, div, prelude::*};

/// Horizontal usage bar with a threshold color.
fn usage_bar(s: Scale, theme: StatusTheme, fraction: f32) -> gpui::Div {
    status_meter(theme, s(8.), fraction, threshold_color(theme, fraction)).min_w(s(24.))
}

/// One bar for each logical core, in rows that wrap with the box width.
pub(super) fn core_meters(s: Scale, theme: StatusTheme, cores: &[f32]) -> gpui::Div {
    div()
        .flex()
        .flex_wrap()
        .gap_x(s(16.))
        .gap_y(s(4.))
        .overflow_hidden()
        .text_size(s(12.))
        .children(cores.iter().enumerate().map(|(index, percent)| {
            centered_row()
                .w(s(150.))
                .gap(s(6.))
                .child(
                    div()
                        .w(s(28.))
                        .text_color(theme.muted())
                        .child(format!("C{index}")),
                )
                .child(usage_bar(s, theme, percent / 100.))
                .child(end_cell(s(36.)).child(format!("{percent:.0}%")))
        }))
}

pub(super) fn memory_rows(s: Scale, theme: StatusTheme, host: &HostMetrics) -> gpui::Div {
    status_column().gap(s(12.)).text_size(s(13.)).children(
        [
            ("Used", host.memory_used_bytes.zip(host.memory_total_bytes)),
            ("Disk", host.disk_used_bytes.zip(host.disk_total_bytes)),
        ]
        .map(|(label, usage)| {
            let (fraction, text) = usage
                .and_then(|(used, total)| {
                    let fraction = usage_fraction(used, total)?;
                    let used = format_status_bytes(used);
                    let total = format_status_bytes(total);
                    Some((fraction, format!("{used} / {total}")))
                })
                .unwrap_or_else(|| (0., "unavailable".into()));
            status_column()
                .gap(s(4.))
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .child(label)
                        .child(div().text_color(theme.muted()).child(text)),
                )
                .child(div().flex().child(usage_bar(s, theme, fraction)))
        }),
    )
}

/// Busiest processes, highest CPU use first.
pub(super) fn process_table(
    s: Scale,
    theme: StatusTheme,
    host: &HostMetrics,
    scroll: &ScrollHandle,
) -> gpui::Div {
    let row = || centered_row().flex_none().gap(s(10.)).text_size(s(13.));
    let header = row()
        .text_color(theme.muted())
        .child(div().w(s(64.)).child("Pid"))
        .child(div().flex_1().min_w_0().child("Program"))
        .child(end_cell(s(64.)).child("Cpu%"))
        .child(end_cell(s(80.)).child("Mem"));
    let table = status_column()
        .flex_1()
        .min_h_0()
        .gap(s(2.))
        .overflow_hidden()
        .child(header);
    if host.processes.is_empty() {
        return table.child(status_text(s(13.), theme.muted()).child("No process data available."));
    }
    let rows = host.processes.iter().map(|process| {
        row()
            .child(
                div()
                    .w(s(64.))
                    .text_color(theme.muted())
                    .child(process.pid.to_string()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(process.name.clone()),
            )
            .child(
                end_cell(s(64.))
                    .text_color(threshold_color(theme, process.cpu_percent / 100.))
                    .child(format!("{:.1}", process.cpu_percent)),
            )
            .child(end_cell(s(80.)).child(format_status_bytes(process.memory_bytes)))
    });
    table.child(
        div()
            .id("btop-process-list")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(scroll)
            .child(status_column().gap(s(2.)).children(rows)),
    )
}
