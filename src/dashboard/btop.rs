//! Btop window: a movable and resizable btop-style view of one host, drawn
//! over the wallpaper. It reads the same feed as the host card, so it needs
//! no terminal and no connection to the host beyond its metrics source.

mod meters;
mod palette;
mod panels;

use gpui::{
    Context, DragMoveEvent, EmptyView, Entity, EventEmitter, FontWeight, IntoElement, MouseButton,
    MouseDownEvent, Pixels, Point, Render, Role, Size, Subscription, Window, div, point,
    prelude::*, px, size,
};

use self::{palette::BtopPalette, panels::host_panels};
use crate::{
    dashboard::{
        elements::{centered_row, outlined_panel_button, panel_button, status_column, status_text},
        format::{DisplayFormats, format_status_uptime},
        redraw::StatusRedrawTimer,
        theme::{Scale, StatusLayout},
    },
    metrics::{FeedData, FeedFreshness, StatusBoard, StatusCollector, StatusFeedUpdated},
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
    redraw: StatusRedrawTimer,
    _subscription: Subscription,
    _local_processes: Option<std::sync::Weak<()>>,
}

/// The user closed the btop window.
pub struct BtopWindowClosed;

impl EventEmitter<BtopWindowClosed> for BtopWindowView {}

struct BtopMoveDrag;

struct BtopResizeDrag;

impl BtopWindowView {
    /// Opens a centered btop window for the host feed at `index`.
    pub fn new(
        board: Entity<StatusBoard>,
        index: usize,
        style: StatusStyle,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let local_processes = match &board.read(cx).status_feeds()[index].spec.collector {
            StatusCollector::Local(local) => Some(local.watch_processes()),
            _ => None,
        };
        let subscription = cx.subscribe(&board, |this, _, event: &StatusFeedUpdated, cx| {
            if event.index == this.index {
                cx.notify();
            }
        });
        let viewport = window.viewport_size();
        let size = fit_btop_size(
            size(
                viewport.width * BTOP_START_FRACTION,
                viewport.height * BTOP_START_FRACTION,
            ),
            viewport,
        );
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
            redraw: StatusRedrawTimer::default(),
            _subscription: subscription,
            _local_processes: local_processes,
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
        let (freshness, next_change) = board.feed_freshness(feed);
        if let Some(change) = next_change {
            self.redraw.redraw_after(change);
        }
        let title = feed.spec.title.clone();
        let reading = if freshness == FeedFreshness::Offline {
            None
        } else {
            feed.latest_reading()
        };
        let host = match reading {
            Some(FeedData::Host(host)) => Some(host),
            _ => None,
        };
        let freshness_label = match freshness {
            FeedFreshness::Stale => Some(("stale", theme.warn())),
            FeedFreshness::Offline => Some(("offline", theme.bad())),
            _ => None,
        };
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
        let body = if let Some(host) = host {
            host_panels(
                s,
                palette,
                host,
                feed.host_history(),
                cx.global::<DisplayFormats>().temperature,
            )
        } else {
            let (message, error) = match (freshness, reading) {
                (FeedFreshness::Offline, _) => ("No data", feed.last_poll_error()),
                (_, Some(FeedData::HostPresence(presence))) => (
                    "Host metrics unavailable",
                    presence.metrics_error.as_deref(),
                ),
                _ => ("Waiting for host metrics", feed.last_poll_error()),
            };
            status_column()
                .flex_1()
                .justify_center()
                .items_center()
                .gap(s(4.))
                .child(status_text(s(16.), theme.muted()).child(message))
                .children(error.map(|error| {
                    status_text(s(13.), theme.faint())
                        .max_w_full()
                        .text_center()
                        .child(error.to_string())
                }))
        };
        self.redraw.schedule_status_redraw(cx);
        let viewport = window.viewport_size();
        self.size = fit_btop_size(self.size, viewport);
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
                    .children(
                        freshness_label.map(|(text, color)| {
                            status_text(s(13.), color).flex_none().child(text)
                        }),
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

fn fit_btop_size(current: Size<Pixels>, viewport: Size<Pixels>) -> Size<Pixels> {
    current.max(&BTOP_MIN_SIZE).min(&viewport)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn btop_recovers_its_minimum_size_when_the_dashboard_grows() {
        let small = size(px(310.), px(210.));
        let large = size(px(1200.), px(800.));
        let constrained = fit_btop_size(BTOP_MIN_SIZE, small);
        assert_eq!(constrained, small);
        assert_eq!(fit_btop_size(constrained, large), BTOP_MIN_SIZE);
    }
}
