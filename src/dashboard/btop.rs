//! Btop window: a movable and resizable btop-style view of one host, drawn
//! over the wallpaper. It reads the same feed as the host card, so it needs
//! no terminal and no connection to the host beyond its metrics source.

mod meters;
mod palette;
mod panels;

use gpui::{
    Context, DragMoveEvent, EmptyView, Entity, EventEmitter, FontWeight, IntoElement, MouseButton,
    MouseDownEvent, Pixels, Render, Role, ScrollHandle, Size, Subscription, Window, div,
    prelude::*, px, size,
};

use self::{palette::BtopPalette, panels::host_panels};
use crate::{
    dashboard::{
        elements::{centered_row, outlined_panel_button, panel_button, status_column, status_text},
        floating_frame::FloatingFrame,
        format::{DisplayFormats, format_status_uptime},
        redraw::StatusRedrawTimer,
        theme::{Scale, StatusLayout},
    },
    metrics::{FeedData, FeedFreshness, FeedId, StatusBoard, StatusCollector, StatusFeedUpdated},
    wallpaper::StatusStyle,
};

/// Smallest btop window size, in window pixels.
const BTOP_MIN_SIZE: Size<Pixels> = size(px(520.), px(360.));

/// Part of the window that a new btop window covers.
const BTOP_START_FRACTION: f32 = 0.64;

/// Btop window view of one host feed.
pub struct BtopWindowView {
    board: Entity<StatusBoard>,
    feed: FeedId,
    palette: BtopPalette,
    frame: FloatingFrame,
    redraw: StatusRedrawTimer,
    process_scroll: ScrollHandle,
    _subscription: Subscription,
    _local_processes: Option<std::sync::Weak<()>>,
}

/// The user closed the btop window.
pub struct BtopWindowClosed;

impl EventEmitter<BtopWindowClosed> for BtopWindowView {}

struct BtopMoveDrag;

struct BtopResizeDrag;

impl BtopWindowView {
    /// Opens a centered btop window for a host feed.
    pub fn new(
        board: Entity<StatusBoard>,
        feed: FeedId,
        style: StatusStyle,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let source = board.read(cx).status_feed(feed);
        let local_processes = match source.map(|feed| &feed.spec.collector) {
            Some(StatusCollector::Local(local)) => Some(local.watch_processes()),
            _ => None,
        };
        let subscription = cx.subscribe(&board, |this, _, event: &StatusFeedUpdated, cx| {
            if event.feed == this.feed {
                cx.notify();
            }
        });
        Self {
            board,
            feed,
            palette: BtopPalette::from_wallpaper(style),
            frame: FloatingFrame::centered(
                BTOP_START_FRACTION,
                BTOP_MIN_SIZE,
                window.viewport_size(),
            ),
            redraw: StatusRedrawTimer::default(),
            process_scroll: ScrollHandle::new(),
            _subscription: subscription,
            _local_processes: local_processes,
        }
    }

    /// Feed of the host in this window.
    pub fn btop_feed(&self) -> FeedId {
        self.feed
    }

    /// Set the style of the wallpaper on screen.
    pub fn set_btop_style(&mut self, style: StatusStyle, cx: &mut Context<Self>) {
        self.palette = BtopPalette::from_wallpaper(style);
        cx.notify();
    }
}

impl Render for BtopWindowView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let layout = StatusLayout::from_status_window(window);
        let s: Scale = &|value| layout.scale(value);
        let palette = self.palette;
        let theme = palette.theme;
        let board = self.board.read(cx);
        // The status view closes this window right after its feed goes away.
        let Some(feed) = board.status_feed(self.feed) else {
            return div().into_any_element();
        };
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
                &self.process_scroll,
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
        self.frame.fit(viewport);
        status_column()
            .id("btop-window")
            .absolute()
            .left(self.frame.origin.x)
            .top(self.frame.origin.y)
            .w(self.frame.size.width)
            .h(self.frame.size.height)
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
                    this.frame.move_to(event.event.position, viewport);
                    cx.notify();
                }),
            )
            .on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<BtopResizeDrag>, _, cx| {
                    this.frame.resize_to(event.event.position, viewport);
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
                            this.frame.grab_to_move(event.position);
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
                            this.frame.grab_to_resize(event.position);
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
            .into_any_element()
    }
}
