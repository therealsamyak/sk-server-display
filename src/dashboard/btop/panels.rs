use super::{
    BtopPalette,
    meters::{core_meters, memory_rows, process_table},
};
use crate::{
    config::TemperatureUnit,
    dashboard::{
        elements::{dashboard_scroll_bar, status_column},
        format::{format_temperature, status_percent_text, status_rate_text},
        graph::{cpu_graph, network_graph},
        theme::Scale,
    },
    metrics::{HostHistory, HostMetrics},
    scroll_bar::scroll_bar,
};
use gpui::{
    BorderStyle, Bounds, ContentMask, FontWeight, Hsla, Pixels, ScrollHandle, Window, canvas, div,
    point, prelude::*, px, quad, relative, rgba, size,
};
use std::{cell::Cell, rc::Rc};

pub(super) fn host_panels(
    s: Scale,
    palette: BtopPalette,
    host: &HostMetrics,
    history: &HostHistory,
    unit: TemperatureUnit,
    process_scroll: &ScrollHandle,
) -> gpui::Div {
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
    let cpu_header = section_header()
        .child(format!("Total {}", status_percent_text(host.cpu_percent)))
        .children(host.temperature_celsius.map(|celsius| {
            div()
                .text_color(theme.muted())
                .child(format_temperature(celsius, unit))
        }));
    let cpu_history = status_column()
        .flex_1()
        .min_h(s(32.))
        .max_h(s(140.))
        .child(cpu_graph(s, theme, &history.cpu_percent, false));
    let cpu = btop_box(s, palette, "cpu", theme.ok(), 3.)
        .child(cpu_header)
        .child(cpu_history)
        .child(core_meters(s, theme, &host.core_percents));
    let memory = btop_box(s, palette, "mem", theme.info(), 2.).child(memory_rows(s, theme, host));
    let network_header = section_header()
        .child(
            div()
                .text_color(theme.receive())
                .child(format!("↓ {}", status_rate_text(host.network_receive_rate))),
        )
        .child(
            div()
                .text_color(theme.send())
                .child(format!("↑ {}", status_rate_text(host.network_send_rate))),
        );
    let network = btop_box(s, palette, "net", theme.receive(), 2.)
        .child(network_header)
        .child(network_graph(s, theme, history, false));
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
fn btop_box(
    s: Scale,
    palette: BtopPalette,
    title: &'static str,
    accent: Hsla,
    grow: f32,
) -> gpui::Div {
    let title_bounds = Rc::new(Cell::new(None));
    let painted_title = title_bounds.clone();
    let radius = s(6.);
    let border = accent.opacity(palette.section_border_opacity);
    status_column()
        .relative()
        .min_w_0()
        .min_h_0()
        .gap(s(8.))
        .pt(s(14.))
        .px(s(10.))
        .pb(s(10.))
        .border_1()
        .border_color(rgba(0))
        .on_children_prepainted(move |bounds, _, _| title_bounds.set(bounds.first().copied()))
        .child(
            div()
                .absolute()
                .top(-s(10.))
                .left(s(10.))
                .px(s(4.))
                .text_size(s(14.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(accent)
                .child(title),
        )
        .child(
            canvas(
                |_, _, _| {},
                move |bounds, (), window, _| {
                    let Some(title) = painted_title.get() else {
                        return;
                    };
                    paint_btop_border(bounds, title, radius, border, window);
                },
            )
            .absolute()
            .inset_0(),
        )
        .flex_grow(grow)
        .flex_basis(relative(0.))
}

/// Paint the rounded frame with a gap as wide as the padded title.
fn paint_btop_border(
    bounds: Bounds<Pixels>,
    title: Bounds<Pixels>,
    radius: Pixels,
    border: Hsla,
    window: &mut Window,
) {
    let frame = quad(bounds, radius, rgba(0), px(1.), border, BorderStyle::Solid);
    let left = title.left().clamp(bounds.left(), bounds.right());
    let right = title.right().clamp(left, bounds.right());
    let gap_bottom = (bounds.top() + px(2.)).min(bounds.bottom());
    let regions = [
        (bounds.left(), bounds.top(), left, bounds.bottom()),
        (left, gap_bottom, right, bounds.bottom()),
        (right, bounds.top(), bounds.right(), bounds.bottom()),
    ];
    for (left, top, right, bottom) in regions {
        if right > left && bottom > top {
            let bounds = Bounds::new(point(left, top), size(right - left, bottom - top));
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                window.paint_quad(frame.clone());
            });
        }
    }
}
