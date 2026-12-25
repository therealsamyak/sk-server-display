//! Btop window: a movable and resizable btop-style view of one host, drawn
//! over the wallpaper. It reads the same feed as the host card, so it needs
//! no terminal and no connection to the host beyond its metrics source.

mod meters;
mod panels;
mod status_btop_palette;

use gpui::{
    Context, DragMoveEvent, EmptyView, Entity, EventEmitter, FontWeight, IntoElement, MouseButton,
    MouseDownEvent, Pixels, Point, Render, Role, Size, Subscription, Window, div, point,
    prelude::*, px, size,
};

use self::{panels::host_panels, status_btop_palette::BtopPalette};
use crate::{
    dashboard::{
        status_elements::{centered_row, outlined_panel_button, panel_button, status_column},
        status_format::format_status_uptime,
        status_theme::{Scale, StatusLayout},
    },
    metrics::{FeedData, StatusBoard, StatusFeedUpdated},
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
            (corner.x - self.origin.x)
                .max(BTOP_MIN_SIZE.width)
                .min((viewport.width - self.origin.x).max(px(0.))),
            (corner.y - self.origin.y)
                .max(BTOP_MIN_SIZE.height)
                .min((viewport.height - self.origin.y).max(px(0.))),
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
        let body = match host {
            Some(host) => host_panels(s, palette, host, history),
            None => centered_row()
                .flex_1()
                .justify_center()
                .text_color(theme.muted())
                .child("Waiting for host metrics"),
        };
        let viewport = window.viewport_size();
        self.size = self.size.min(&viewport);
        self.origin.x = self.origin.x.min(viewport.width - self.size.width);
        self.origin.y = self.origin.y.min(viewport.height - self.size.height);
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
