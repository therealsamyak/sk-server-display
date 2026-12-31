use super::BtopPalette;
use crate::{
    config::TemperatureUnit,
    dashboard::{
        elements::{
            centered_row, colored, dashboard_scroll_bar, end_cell, meter_row, rest_of_row,
            scroll_area, status_column, status_text, usage_meter,
        },
        format::{format_status_bytes, format_temperature, status_percent_text, usage_fraction},
        graph::{cpu_graph, network_graph},
        panel::{memory_and_disk, network_rates},
        theme::{Scale, StatusTheme, threshold_color},
    },
    metrics::{HostHistory, HostMetrics},
    scroll_bar::scroll_bar,
};
use gpui::{Div, FontWeight, Hsla, ScrollHandle, div, prelude::*, relative};

/// Height of the bars for cores, memory and disk.
const METER_HEIGHT: f32 = 8.;

pub(super) fn host_panels(
    s: Scale,
    palette: BtopPalette,
    host: &HostMetrics,
    history: &HostHistory,
    unit: TemperatureUnit,
    process_scroll: &ScrollHandle,
) -> Div {
    let theme = palette.theme;
    let section_row = |grow| {
        div()
            .flex()
            .gap(s(12.))
            .min_h_0()
            .flex_grow(grow)
            .flex_basis(relative(0.))
    };
    let section_header = || {
        div()
            .flex()
            .flex_wrap()
            .gap_x(s(8.))
            .justify_between()
            .text_size(s(13.))
    };
    let temperature = host.temperature_celsius;
    let temperature = temperature.map(|celsius| format_temperature(celsius, unit));
    let cpu = btop_box(s, palette, "cpu", theme.ok(), 3.)
        .child(
            section_header()
                .child(format!("Total {}", status_percent_text(host.cpu_percent)))
                .children(temperature.map(|text| colored(theme.muted(), text))),
        )
        .child(
            status_column()
                .flex_1()
                .min_h(s(32.))
                .max_h(s(140.))
                .child(cpu_graph(s, theme, &history.cpu_percent)),
        )
        .child(core_meters(s, theme, &host.core_percents));
    let memory = btop_box(s, palette, "mem", theme.info(), 2.).child(memory_rows(s, theme, host));
    let network = btop_box(s, palette, "net", theme.receive(), 2.)
        .child(section_header().children(network_rates(host, theme.receive(), theme.send())))
        .child(network_graph(s, theme, history));
    let processes = btop_box(s, palette, "proc", theme.warn(), 3.)
        .child(process_table(s, theme, host, process_scroll))
        .child(scroll_bar(
            "btop-process-scroll-bar",
            process_scroll,
            dashboard_scroll_bar(s, 4.),
            theme.muted(),
        ));
    status_column()
        .flex_1()
        .min_h_0()
        .gap(s(16.))
        .child(section_row(0.85).child(cpu).child(memory))
        .child(section_row(1.25).child(network).child(processes))
}

/// Box with its title in the top border, as btop draws its boxes.
fn btop_box(s: Scale, palette: BtopPalette, title: &'static str, accent: Hsla, grow: f32) -> Div {
    // GPUI paints a border over the children, so the frame is a child below the title.
    let frame = div()
        .absolute()
        .inset_0()
        .rounded(s(6.))
        .border_1()
        .border_color(accent.opacity(palette.section_border_opacity));
    let title = status_text(s(14.), accent)
        .absolute()
        .top(-s(10.))
        .left(s(10.))
        .px(s(4.))
        .bg(palette.surface)
        .font_weight(FontWeight::SEMIBOLD)
        .child(title);
    status_column()
        .relative()
        .min_w_0()
        .min_h_0()
        .flex_grow(grow)
        .flex_basis(relative(0.))
        .gap(s(8.))
        .pt(s(14.))
        .px(s(10.))
        .pb(s(10.))
        .border_1()
        .child(frame)
        .child(title)
}

/// One bar for each logical core, in rows that wrap with the box width.
fn core_meters(s: Scale, theme: StatusTheme, cores: &[f32]) -> Div {
    let meters = cores.iter().enumerate().map(|(index, percent)| {
        meter_row(
            s,
            (28., colored(theme.muted(), format!("C{index}"))),
            usage_meter(theme, s(METER_HEIGHT), Some(percent / 100.)),
            (36., div().child(format!("{percent:.0}%"))),
        )
        .w(s(150.))
        .gap(s(6.))
    });
    div()
        .flex()
        .flex_wrap()
        .gap_x(s(16.))
        .gap_y(s(4.))
        .overflow_hidden()
        .text_size(s(12.))
        .children(meters)
}

fn memory_rows(s: Scale, theme: StatusTheme, host: &HostMetrics) -> Div {
    let [memory, disk] = memory_and_disk(host);
    let rows = [("Used", memory), ("Disk", disk)].map(|(label, usage)| {
        let fraction = usage.and_then(|(used, total)| usage_fraction(used, total));
        let text = usage.filter(|_| fraction.is_some());
        let text = text.map_or("unavailable".into(), |(used, total)| {
            let (used, total) = (format_status_bytes(used), format_status_bytes(total));
            format!("{used} / {total}")
        });
        let labels = div().flex().justify_between().child(label);
        status_column()
            .gap(s(4.))
            .child(labels.child(colored(theme.muted(), text)))
            .child(
                div()
                    .flex()
                    .child(usage_meter(theme, s(METER_HEIGHT), fraction)),
            )
    });
    status_column().gap(s(12.)).text_size(s(13.)).children(rows)
}

/// Busiest processes, highest CPU use first.
fn process_table(s: Scale, theme: StatusTheme, host: &HostMetrics, scroll: &ScrollHandle) -> Div {
    let row = |pid: String, name: String, cpu: Div, memory: String| {
        centered_row()
            .flex_none()
            .gap(s(10.))
            .text_size(s(13.))
            .child(colored(theme.muted(), pid).w(s(64.)))
            .child(rest_of_row(name))
            .child(end_cell(s(64.)).child(cpu))
            .child(end_cell(s(80.)).child(memory))
    };
    let header = row(
        "Pid".into(),
        "Program".into(),
        div().child("Cpu%"),
        "Mem".into(),
    );
    let table = status_column()
        .flex_1()
        .min_h_0()
        .gap(s(2.))
        .overflow_hidden()
        .child(header.text_color(theme.muted()));
    if host.processes.is_empty() {
        return table.child(status_text(s(13.), theme.muted()).child("No process data available."));
    }
    let rows = host.processes.iter().map(|process| {
        let cpu = threshold_color(theme, process.cpu_percent / 100.);
        row(
            process.pid.to_string(),
            process.name.clone(),
            colored(cpu, format!("{:.1}", process.cpu_percent)),
            format_status_bytes(process.memory_bytes),
        )
    });
    let rows = status_column().gap(s(2.)).children(rows);
    table.child(scroll_area("btop-process-list", scroll).child(rows))
}
