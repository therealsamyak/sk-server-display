use super::{BtopSession, FeedDetailsSession, StatusView, ToggleAgentUsage};
use crate::dashboard::{
    btop::{BtopWindowClosed, BtopWindowView},
    panel::{CardedTailnetDevices, FeedBtopRequested, FeedDetailsClosed, FeedPanelView},
};
use crate::{
    metrics::{FeedId, StatusBoard, StatusCollector, StatusFeedUpdated},
    platform::LocalBatteryStatus,
    wallpaper::StatusStyle,
};
use gpui::{App, AppContext as _, Context, Entity, Subscription, Window};

impl StatusView {
    /// Match the panels to the feeds of the board. A feed that stays keeps its
    /// panel, expanded card, and btop window.
    pub(super) fn update_feed_panels(&mut self, cx: &mut Context<Self>) {
        let board = self.board.read(cx);
        self.carded = CardedTailnetDevices::from_status_feeds(board.status_feeds());
        self.details
            .retain_feed_cards(|feed| board.status_feed(feed).is_some());
        self.btop.take_if(|btop| {
            !board
                .status_feed(btop.view.read(cx).btop_feed())
                .is_some_and(|feed| feed.spec.collector.shows_host_btop())
        });
        let panels = std::mem::take(&mut self.panels);
        self.panels = self.panels_for_feeds(panels, self.wallpaper.style, cx);
        if let Some(mut incoming) = self.incoming_panels.take() {
            let style = self.carousel.read(cx).wallpaper_style(incoming.id);
            incoming.panels = self.panels_for_feeds(incoming.panels, style, cx);
            self.incoming_panels = Some(incoming);
        }
    }

    /// One panel for each feed, in feed order. Panels in `current` stay with their feed.
    pub(super) fn panels_for_feeds(
        &self,
        mut current: Vec<Entity<FeedPanelView>>,
        style: StatusStyle,
        cx: &mut Context<Self>,
    ) -> Vec<Entity<FeedPanelView>> {
        let feeds = self.board.read(cx).status_feeds();
        let ids: Vec<_> = feeds.iter().map(|feed| feed.id).collect();
        ids.into_iter()
            .map(|id| {
                let shown = current.iter().position(|panel| panel.read(cx).feed == id);
                match shown {
                    Some(index) => current.swap_remove(index),
                    None => {
                        let battery = self.feed_battery(id, cx);
                        let board = self.board.clone();
                        cx.new(|cx| FeedPanelView::new(board, id, style, battery, cx))
                    }
                }
            })
            .collect()
    }

    /// Show or hide the usage card when its feed changes.
    pub(super) fn usage_feed_updated(
        &mut self,
        board: Entity<StatusBoard>,
        event: &StatusFeedUpdated,
        cx: &mut Context<Self>,
    ) {
        let feed = board.read(cx).status_feed(event.feed);
        if feed.is_some_and(|feed| matches!(feed.spec.collector, StatusCollector::Usage(_))) {
            cx.notify();
        }
    }

    fn feed_battery(&self, id: FeedId, cx: &App) -> Option<Entity<LocalBatteryStatus>> {
        let feed = self.board.read(cx).status_feed(id)?;
        matches!(feed.spec.collector, StatusCollector::Local(_)).then(|| self.battery.clone())
    }

    pub(super) fn open_feed_details(
        &mut self,
        feed: FeedId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(group) = self
            .board
            .read(cx)
            .status_feed(feed)
            .and_then(|feed| feed.spec.collector.feed_expansion_group())
        else {
            return;
        };
        let board = self.board.clone();
        let battery = self.feed_battery(feed, cx);
        let panel = cx.new(|cx| {
            FeedPanelView::new_expanded_panel(board, feed, self.wallpaper.style, battery, cx)
        });
        let close = cx.subscribe(&panel, move |view, _, _: &FeedDetailsClosed, cx| {
            if !view.swipe_consumed && !view.swipe_in_motion() {
                view.details.collapse_feed_card(feed);
                cx.notify();
            }
        });
        let btop = Self::subscribe_status_btop(feed, &panel, window, cx);
        self.details.expand_feed_card(
            feed,
            group,
            FeedDetailsSession {
                panel,
                incoming: None,
                _close: close,
                _btop: btop,
            },
        );
        self.card_stacks.reveal.set(Some(feed));
        cx.notify();
    }

    pub(super) fn toggle_agent_usage(
        &mut self,
        _: &ToggleAgentUsage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.picker.is_some() || self.update_dialog.is_some() {
            return;
        }
        let feeds = self.board.read(cx).status_feeds();
        let Some(feed) = feeds
            .iter()
            .find(|feed| matches!(feed.spec.collector, StatusCollector::Usage(_)))
            .map(|feed| feed.id)
        else {
            return;
        };
        if self.details.expanded_session(feed).is_some() && self.btop.is_none() {
            self.details.collapse_feed_card(feed);
            cx.notify();
        } else {
            self.btop = None;
            self.open_feed_details(feed, window, cx);
        }
    }

    pub(super) fn subscribe_status_btop(
        feed: FeedId,
        panel: &Entity<FeedPanelView>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Subscription {
        cx.subscribe_in(
            panel,
            window,
            move |view, _, _: &FeedBtopRequested, window, cx| {
                if !view.swipe_consumed && !view.swipe_in_motion() {
                    view.open_btop_window(feed, window, cx);
                }
            },
        )
    }

    /// Opens the btop window of a host, or brings an open one to that host.
    fn open_btop_window(&mut self, feed: FeedId, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .btop
            .as_ref()
            .is_some_and(|btop| btop.view.read(cx).btop_feed() == feed)
        {
            return;
        }
        let board = self.board.clone();
        let style = self.wallpaper.style;
        let view = cx.new(|cx| BtopWindowView::new(board, feed, style, window, cx));
        let close = cx.subscribe(&view, |view, _, _: &BtopWindowClosed, cx| {
            view.btop = None;
            cx.notify();
        });
        self.btop = Some(BtopSession {
            view,
            _close: close,
        });
        cx.notify();
    }
}
