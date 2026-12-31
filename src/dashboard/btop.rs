//! Btop window: a movable and resizable btop-style view of one host, drawn
//! over the wallpaper. It reads the same feed as the host card, so it needs
//! no terminal and no connection to the host beyond its metrics source.

mod palette;
mod panels;

use gpui::{
    App, Context, Div, Entity, EventEmitter, FontWeight, Pixels, Render, ScrollHandle, Size,
    Subscription, Window, div, prelude::*, px, size,
};

use self::{palette::BtopPalette, panels::host_panels};
use crate::{
    dashboard::{
        elements::{
            missing_data_note, outlined_panel_button, panel_button, rest_of_row, status_column,
            status_text,
        },
        floating_frame::{FloatingFrame, FloatingWindow},
        format::{DisplayFormats, format_status_uptime},
        panel::shown_reading,
        redraw::StatusRedrawTimer,
        theme::{Scale, StatusLayout},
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

impl FloatingWindow for BtopWindowView {
    fn frame(&mut self) -> &mut FloatingFrame {
        &mut self.frame
    }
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
        let title_bar = self.title_bar(s, feed, freshness, cx);
        let body = self.body(s, feed, freshness, cx);
        self.redraw.schedule_status_redraw(cx);
        let muted = theme.muted();
        self.floating_window("btop-window", window.viewport_size(), cx)
            .rounded(s(10.))
            .border_1()
            .border_color(theme.panel_border())
            .bg(self.palette.surface)
            .text_color(theme.text())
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
            .child(Self::resize_grip(
                "btop-resize-grip",
                s(24.),
                s(10.),
                muted,
                cx,
            ))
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
        self.title_bar_row("btop-title-bar", s, theme, cx)
            .gap(s(12.))
            .py(s(8.))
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
