use super::{BtopSession, CardStacks, FeedDetailsSession, StatusView, ToggleAgentUsage};
use crate::dashboard::{
    btop::{BtopWindowClosed, BtopWindowView},
    panel::{CardedTailnetDevices, FeedBtopRequested, FeedDetailsClosed, FeedPanelView},
};
use crate::{
    metrics::{StatusCollector, StatusFeedUpdated},
    platform::LocalBatteryStatus,
    wallpaper::StatusStyle,
};
use gpui::{App, AppContext as _, Context, Entity, Subscription, Window};

impl StatusView {
    pub(super) fn rebuild_feed_panels(&mut self, cx: &mut Context<Self>) {
        let feeds = self.board.read(cx).status_feeds();
        self.carded = CardedTailnetDevices::from_status_feeds(feeds);
        self.card_stacks = CardStacks::default();
        let usage = feeds
            .iter()
            .position(|feed| matches!(feed.spec.collector, StatusCollector::Usage(_)));
        self.usage_updates = usage.map(|usage| {
            cx.subscribe(&self.board, move |_, _, event: &StatusFeedUpdated, cx| {
                if event.index == usage {
                    cx.notify();
                }
            })
        });
        let feeds = self.board.read(cx).status_feeds();
        self.panels = (0..feeds.len())
            .map(|index| self.create_feed_panel(index, self.wallpaper.style, cx))
            .collect();
    }

    pub(super) fn create_feed_panel(
        &self,
        index: usize,
        style: StatusStyle,
        cx: &mut Context<Self>,
    ) -> Entity<FeedPanelView> {
        let battery = self.feed_battery(index, cx);
        cx.new(|cx| {
            FeedPanelView::new(
                self.board.clone(),
                index,
                style,
                self.carded.clone(),
                battery,
                cx,
            )
        })
    }

    fn feed_battery(&self, index: usize, cx: &App) -> Option<Entity<LocalBatteryStatus>> {
        matches!(
            self.board.read(cx).status_feeds()[index].spec.collector,
            StatusCollector::Local(_)
        )
        .then(|| self.battery.clone())
    }

    pub(super) fn open_feed_details(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(group) = self
            .board
            .read(cx)
            .status_feeds()
            .get(index)
            .and_then(|feed| feed.spec.collector.feed_expansion_group())
        else {
            return;
        };
        let board = self.board.clone();
        let battery = self.feed_battery(index, cx);
        let panel = cx.new(|cx| {
            FeedPanelView::new_expanded_panel(board, index, self.wallpaper.style, battery, cx)
        });
        let close = cx.subscribe(&panel, move |view, _, _: &FeedDetailsClosed, cx| {
            if !view.swipe_consumed && !view.swipe_in_motion() {
                view.details.collapse_feed_card(index);
                cx.notify();
            }
        });
        let btop = Self::subscribe_status_btop(index, &panel, window, cx);
        self.details.expand_feed_card(
            index,
            group,
            FeedDetailsSession {
                panel,
                incoming: None,
                _close: close,
                _btop: btop,
            },
        );
        self.card_stacks.reveal.set(Some(index));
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
        let Some(index) = feeds
            .iter()
            .position(|feed| matches!(feed.spec.collector, StatusCollector::Usage(_)))
        else {
            return;
        };
        if self.details.expanded_session(index).is_some() && self.btop.is_none() {
            self.details.collapse_feed_card(index);
            cx.notify();
        } else {
            self.btop = None;
            self.open_feed_details(index, window, cx);
        }
    }

    pub(super) fn subscribe_status_btop(
        index: usize,
        panel: &Entity<FeedPanelView>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Subscription {
        cx.subscribe_in(
            panel,
            window,
            move |view, _, _: &FeedBtopRequested, window, cx| {
                if !view.swipe_consumed && !view.swipe_in_motion() {
                    view.open_btop_window(index, window, cx);
                }
            },
        )
    }

    /// Opens the btop window of a host, or brings an open one to that host.
    fn open_btop_window(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .btop
            .as_ref()
            .is_some_and(|btop| btop.view.read(cx).btop_feed_index() == index)
        {
            return;
        }
        let board = self.board.clone();
        let style = self.wallpaper.style;
        let view = cx.new(|cx| BtopWindowView::new(board, index, style, window, cx));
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
