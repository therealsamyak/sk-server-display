//! Btop window: a movable and resizable btop-style view of one host, drawn
//! over the wallpaper. It reads the same feed as the host card, so it needs
//! no terminal and no connection to the host beyond its metrics source.

mod palette;
mod panels;

use gpui::{
    App, Context, CursorStyle, Div, DragMoveEvent, EmptyView, Entity, EventEmitter, FontWeight,
    MouseButton, MouseDownEvent, Pixels, Render, Role, ScrollHandle, Size, Subscription, Window,
    div, prelude::*, px, size,
};

use self::{palette::BtopPalette, panels::host_panels};
use crate::{
    dashboard::{
        elements::{
            centered_row, missing_data_note, outlined_panel_button, panel_button, rest_of_row,
            status_column, status_text,
        },
        floating_frame::FloatingFrame,
        format::{DisplayFormats, format_status_uptime},
        panel::shown_reading,
        redraw::StatusRedrawTimer,
        theme::{Scale, StatusLayout, StatusTheme},
    },
    metrics::{
        DetailWatchGuard, FeedData, FeedFreshness, FeedId, HostDetail, StatusBoard, StatusFeed,
        StatusFeedUpdated,
    },
    wallpaper::StatusStyle,
};

/// Smallest btop window size, in window pixels.
const BTOP_MIN_SIZE: Size<Pixels> = size(px(520.), px(360.));

/// Part of the window that a new btop window covers.
const BTOP_START_FRACTION: f32 = 0.64;

pub struct BtopWindowView {
    board: Entity<StatusBoard>,
    feed: FeedId,
    palette: BtopPalette,
    frame: FloatingFrame,
    redraw: StatusRedrawTimer,
    process_scroll: ScrollHandle,
    _subscription: Subscription,
    _samples: Option<DetailWatchGuard>,
}

/// The user closed the btop window.
pub struct BtopWindowClosed;

impl EventEmitter<BtopWindowClosed> for BtopWindowView {}

/// What a drag in the window changes.
#[derive(Clone, Copy)]
enum BtopDrag {
    Move,
    Resize,
}

impl BtopWindowView {
    pub fn new(
        board: Entity<StatusBoard>,
        feed: FeedId,
        style: StatusStyle,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let samples = board.update(cx, |board, cx| {
            board.watch_host_detail(feed, HostDetail::Processes, cx)
        });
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
            _samples: samples,
        }
    }

    pub fn btop_feed(&self) -> FeedId {
        self.feed
    }

    pub fn set_btop_style(&mut self, style: StatusStyle, cx: &mut Context<Self>) {
        self.palette = BtopPalette::from_wallpaper(style);
        cx.notify();
    }
}

impl Render for BtopWindowView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let layout = StatusLayout::from_status_window(window);
        let s: Scale = &|value| layout.scale(value);
        let theme = self.palette.theme;
        let board = self.board.read(cx);
        // The status view closes this window right after its feed goes away.
        let Some(feed) = board.status_feed(self.feed) else {
            return div().into_any_element();
        };
        let (freshness, next_change) = feed.feed_freshness();
        if let Some(change) = next_change {
            self.redraw.redraw_after(change);
        }
        let label = format!("btop for {}", feed.spec.title);
        let title_bar = self.title_bar(s, feed, freshness, cx);
        let body = self.body(s, feed, freshness, cx);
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
            .aria_label(label)
            .rounded(s(10.))
            .border_1()
            .border_color(theme.panel_border())
            .bg(self.palette.surface)
            .text_color(theme.text())
            .overflow_hidden()
            .on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<BtopDrag>, _, cx| {
                    let pointer = event.event.position;
                    match event.drag(cx) {
                        BtopDrag::Move => this.frame.move_to(pointer, viewport),
                        BtopDrag::Resize => this.frame.resize_to(pointer, viewport),
                    }
                    cx.notify();
                }),
            )
            .child(title_bar)
            .child(
                status_column()
                    .flex_1()
                    .min_h_0()
                    .pt(s(18.))
                    .px(s(12.))
                    .pb(s(12.))
                    .child(body),
            )
            .child(resize_grip(s, theme, cx))
            .into_any_element()
    }
}

impl BtopWindowView {
    fn title_bar(
        &self,
        s: Scale,
        feed: &StatusFeed,
        freshness: FeedFreshness,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = self.palette.theme;
        let state = match freshness {
            FeedFreshness::Stale => Some(("stale", theme.warn())),
            FeedFreshness::Offline => Some(("offline", theme.bad())),
            FeedFreshness::Waiting | FeedFreshness::Live => None,
        };
        let summary = match shown_reading(feed, freshness) {
            Some(FeedData::Host(host)) => {
                let uptime = host.uptime_seconds.map(format_status_uptime);
                let uptime = uptime.map(|uptime| format!("up {uptime}"));
                let load = host.load_1m.map(|load| format!("load {load:.2}"));
                let parts: Vec<_> = uptime.into_iter().chain(load).collect();
                parts.join(" · ")
            }
            _ => String::new(),
        };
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
            .on_drag(BtopDrag::Move, |_, _, _, cx| cx.new(|_| EmptyView))
            .child(
                rest_of_row(format!("btop · {}", feed.spec.title))
                    .text_size(s(15.))
                    .font_weight(FontWeight::SEMIBOLD),
            )
            .children(state.map(|(text, color)| status_text(s(13.), color).flex_none().child(text)))
            .child(
                status_text(s(13.), theme.muted())
                    .flex_none()
                    .child(summary),
            )
            .child(
                outlined_panel_button(panel_button(s, "close-btop", 24.), theme, s(6.))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(BtopWindowClosed)))
                    .child("Close"),
            )
    }

    fn body(&self, s: Scale, feed: &StatusFeed, freshness: FeedFreshness, cx: &App) -> Div {
        let (message, error) = match (freshness, feed.latest_reading()) {
            (FeedFreshness::Offline, _) => ("No data", feed.last_poll_error()),
            (_, Some(FeedData::Host(host))) => {
                let unit = cx.global::<DisplayFormats>().temperature;
                let history = feed.host_history();
                return host_panels(s, self.palette, host, history, unit, &self.process_scroll);
            }
            (_, Some(FeedData::HostPresence(presence))) => {
                let error = presence.metrics_error.as_deref();
                ("Host metrics unavailable", error)
            }
            _ => ("Waiting for host metrics", feed.last_poll_error()),
        };
        missing_data_note(s, self.palette.theme, message, error)
            .items_center()
            .text_center()
    }
}

fn resize_grip(
    s: Scale,
    theme: StatusTheme,
    cx: &Context<BtopWindowView>,
) -> impl IntoElement + use<> {
    let corner = div()
        .absolute()
        .right(s(6.))
        .bottom(s(6.))
        .size(s(10.))
        .border_r_2()
        .border_b_2()
        .border_color(theme.muted());
    div()
        .id("btop-resize-grip")
        .absolute()
        .right_0()
        .bottom_0()
        .size(s(24.))
        .cursor(CursorStyle::ResizeUpLeftDownRight)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, event: &MouseDownEvent, _, _| {
                this.frame.grab_to_resize(event.position);
            }),
        )
        .on_drag(BtopDrag::Resize, |_, _, _, cx| cx.new(|_| EmptyView))
        .child(corner)
}
