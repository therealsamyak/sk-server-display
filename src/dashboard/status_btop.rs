//! Btop window: a movable and resizable btop-style view of one host, drawn
//! over the wallpaper. It reads the same feed as the host card, so it needs
//! no terminal and no connection to the host beyond its metrics source.

mod status_btop_palette;

use std::{cell::Cell, rc::Rc};

use gpui::{
    BorderStyle, Bounds, ContentMask, Context, DragMoveEvent, EmptyView, Entity, EventEmitter,
    FontWeight, Hsla, IntoElement, MouseButton, MouseDownEvent, Pixels, Point, Render, Role, Size,
    Subscription, Window, canvas, div, point, prelude::*, px, quad, relative, rgba, size,
};

use self::status_btop_palette::BtopPalette;

use crate::dashboard::status_elements::{
    centered_row, end_cell, outlined_panel_button, panel_button, status_column, status_meter,
    status_text,
};
use crate::{
    dashboard::status_format::{
        format_status_bytes, format_status_uptime, status_percent_text, status_rate_text,
        usage_fraction,
    },
    dashboard::status_graph::{cpu_graph, network_graph},
    dashboard::status_theme::{Scale, StatusLayout, StatusTheme, threshold_color},
    metrics::{FeedData, HostMetrics, StatusBoard, StatusFeedUpdated},
    wallpaper::StatusStyle,
};

/// Smallest btop window size, in window pixels.
const BTOP_MIN_SIZE: Size<Pixels> = size(px(520.), px(360.));

/// Part of the window that a new btop window covers.
const BTOP_START_FRACTION: f32 = 0.64;

/// Btop window view of the host feed at `index`.
pub struct BtopWindowView {
    board: Entity<StatusBoard>,
    index: usize,
    palette: BtopPalette,
    origin: Point<Pixels>,
    size: Size<Pixels>,
    /// Pointer offset from the dragged corner when a move or resize starts.
    grab: Point<Pixels>,
    _subscription: Subscription,
}

/// The user closed the btop window.
pub struct BtopWindowClosed;

impl EventEmitter<BtopWindowClosed> for BtopWindowView {}

/// Drag of the btop title bar: moves the window.
struct BtopMoveDrag;

/// Drag of the btop corner grip: resizes the window.
struct BtopResizeDrag;

impl BtopWindowView {
    /// Opens a centered btop window for the host feed at `index`.
    pub fn new_btop_window(
        board: Entity<StatusBoard>,
        index: usize,
        style: StatusStyle,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscription = cx.subscribe(&board, |this, _, event: &StatusFeedUpdated, cx| {
            if event.index == this.index {
                cx.notify();
            }
        });
        let viewport = window.viewport_size();
        let size = size(
            (viewport.width * BTOP_START_FRACTION).max(BTOP_MIN_SIZE.width),
            (viewport.height * BTOP_START_FRACTION).max(BTOP_MIN_SIZE.height),
        )
        .min(&viewport);
        Self {
            board,
            index,
            palette: BtopPalette::from_wallpaper(style),
            origin: point(
                (viewport.width - size.width) / 2.,
                (viewport.height - size.height) / 2.,
            ),
            size,
            grab: Point::default(),
            _subscription: subscription,
        }
    }

    /// Feed index of the host in this window.
    pub fn btop_feed_index(&self) -> usize {
        self.index
    }

    /// Set the style of the wallpaper on screen.
    pub fn set_btop_style(&mut self, style: StatusStyle, cx: &mut Context<Self>) {
        self.palette = BtopPalette::from_wallpaper(style);
        cx.notify();
    }

    fn move_to(&mut self, pointer: Point<Pixels>, viewport: Size<Pixels>) {
        let origin = pointer - self.grab;
        self.origin = point(
            origin
                .x
                .clamp(px(0.), (viewport.width - self.size.width).max(px(0.))),
            origin
                .y
                .clamp(px(0.), (viewport.height - self.size.height).max(px(0.))),
        );
    }

    fn resize_to(&mut self, pointer: Point<Pixels>, viewport: Size<Pixels>) {
        let corner = pointer - self.grab;
        self.size = size(
            (corner.x - self.origin.x).clamp(BTOP_MIN_SIZE.width, viewport.width - self.origin.x),
            (corner.y - self.origin.y).clamp(BTOP_MIN_SIZE.height, viewport.height - self.origin.y),
        );
    }
}

impl Render for BtopWindowView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let layout = StatusLayout::from_status_window(window);
        let s: Scale = &|value| layout.scale(value);
        let palette = self.palette;
        let theme = palette.theme;
        let board = self.board.read(cx);
        let feed = &board.status_feeds()[self.index];
        let title = feed.spec.title.clone();
        let host = match feed.latest_reading() {
            Some(FeedData::Host(host)) => Some(host),
            _ => None,
        };
        let history = feed.host_history();
        let summary = host
            .map(|host| {
                [
                    host.uptime_seconds
                        .map(|uptime| format!("up {}", format_status_uptime(uptime))),
                    host.load_1m.map(|load| format!("load {load:.2}")),
                ]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" · ")
            })
            .unwrap_or_default();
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
        let body = match host {
            Some(host) => {
                let cpu_header = section_header()
                    .child(format!("Total {}", status_percent_text(host.cpu_percent)))
                    .children(host.temperature_celsius.map(|celsius| {
                        div()
                            .text_color(theme.muted())
                            .child(format!("{celsius:.0}°C"))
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
                let memory = btop_box(s, palette, "mem", theme.info(), 2.)
                    .child(memory_rows(s, theme, host));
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
                    .child(process_table(s, theme, host));
                status_column()
                    .flex_1()
                    .min_h_0()
                    .gap(s(16.))
                    .child(section_row(0.85).child(cpu).child(memory))
                    .child(section_row(1.25).child(network).child(processes))
                    .into_any_element()
            }
            None => centered_row()
                .flex_1()
                .justify_center()
                .text_color(theme.muted())
                .child("Waiting for host metrics")
                .into_any_element(),
        };
        let viewport = window.viewport_size();
        status_column()
            .id("btop-window")
            .absolute()
            .left(self.origin.x)
            .top(self.origin.y)
            .w(self.size.width)
            .h(self.size.height)
            .occlude()
            .role(Role::Dialog)
            .aria_label(format!("btop for {title}"))
            .rounded(s(10.))
            .border_1()
            .border_color(theme.panel_border())
            .bg(palette.surface)
            .text_color(theme.text())
            .overflow_hidden()
            .on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<BtopMoveDrag>, _, cx| {
                    this.move_to(event.event.position, viewport);
                    cx.notify();
                }),
            )
            .on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<BtopResizeDrag>, _, cx| {
                    this.resize_to(event.event.position, viewport);
                    cx.notify();
                }),
            )
            .child(
                centered_row()
                    .id("btop-title-bar")
                    .flex_none()
                    .gap(s(12.))
                    .px(s(12.))
                    .py(s(8.))
                    .border_b_1()
                    .border_color(theme.panel_border())
                    .cursor_grab()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &MouseDownEvent, _, _| {
                            this.grab = event.position - this.origin;
                        }),
                    )
                    .on_drag(BtopMoveDrag, |_, _, _, cx| cx.new(|_| EmptyView))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(s(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!("btop · {title}")),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(s(13.))
                            .text_color(theme.muted())
                            .child(summary),
                    )
                    .child(
                        outlined_panel_button(panel_button(s, "close-btop", 24.), theme, s(6.))
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(BtopWindowClosed)))
                            .child("Close"),
                    ),
            )
            .child(
                status_column()
                    .flex_1()
                    .min_h_0()
                    .pt(s(18.))
                    .px(s(12.))
                    .pb(s(12.))
                    .child(body),
            )
            .child(
                div()
                    .id("btop-resize-grip")
                    .absolute()
                    .right_0()
                    .bottom_0()
                    .size(s(24.))
                    .cursor(gpui::CursorStyle::ResizeUpLeftDownRight)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &MouseDownEvent, _, _| {
                            let corner = this.origin + point(this.size.width, this.size.height);
                            this.grab = event.position - corner;
                        }),
                    )
                    .on_drag(BtopResizeDrag, |_, _, _, cx| cx.new(|_| EmptyView))
                    .child(
                        div()
                            .absolute()
                            .right(s(6.))
                            .bottom(s(6.))
                            .size(s(10.))
                            .border_r_2()
                            .border_b_2()
                            .border_color(theme.muted()),
                    ),
            )
    }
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

/// Horizontal usage bar with a threshold color.
fn usage_bar(s: Scale, theme: StatusTheme, fraction: f32) -> gpui::Div {
    let fraction = fraction.clamp(0., 1.);
    status_meter(theme, s(8.), fraction, threshold_color(theme, fraction)).min_w(s(24.))
}

/// One bar for each logical core, in rows that wrap with the box width.
fn core_meters(s: Scale, theme: StatusTheme, cores: &[f32]) -> gpui::Div {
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

/// Memory, disk, and temperature rows of the mem box.
fn memory_rows(s: Scale, theme: StatusTheme, host: &HostMetrics) -> gpui::Div {
    status_column().gap(s(12.)).text_size(s(13.)).children(
        [
            ("Used", host.memory_used_bytes.zip(host.memory_total_bytes)),
            ("Disk", host.disk_used_bytes.zip(host.disk_total_bytes)),
        ]
        .map(|(label, usage)| {
            let (fraction, text) = usage.filter(|(_, total)| *total > 0).map_or_else(
                || (0., "unavailable".into()),
                |(used, total)| {
                    (
                        usage_fraction(used, total).unwrap_or_default(),
                        format!(
                            "{} / {}",
                            format_status_bytes(used),
                            format_status_bytes(total)
                        ),
                    )
                },
            );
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
fn process_table(s: Scale, theme: StatusTheme, host: &HostMetrics) -> gpui::Div {
    let row = || centered_row().gap(s(10.)).text_size(s(13.));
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
        return table.child(
            status_text(s(13.), theme.muted()).child("This source does not report processes."),
        );
    }
    table.children(host.processes.iter().map(|process| {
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
    }))
}
