//! The feed cards of the pages, their expanded cards, and the btop window.

use gpui::{App, AppContext as _, Context, Entity, Subscription, Window};

use super::StatusView;
use crate::{
    dashboard::{
        btop::{BtopWindowClosed, BtopWindowView},
        panel::{CardedTailnetDevices, FeedBtopRequested, FeedDetailsClosed, FeedPanelView},
    },
    metrics::{
        FeedData, FeedExpansionGroup, FeedId, StatusBoard, StatusCollector, StatusFeed,
        StatusFeedUpdated,
    },
    platform::LocalBatteryStatus,
    wallpaper::StatusStyle,
};

pub(super) struct ExpandedCard {
    pub(super) feed: FeedId,
    group: FeedExpansionGroup,
    pub(super) panel: Entity<FeedPanelView>,
    _events: [Subscription; 2],
}

impl StatusView {
    /// Match the panels to the feeds of the board. A feed that stays keeps its
    /// panel, expanded card, and btop window.
    pub(super) fn update_feed_panels(&mut self, cx: &mut Context<Self>) {
        self.incoming = None;
        let board = self.parts.board.read(cx);
        self.carded = CardedTailnetDevices::from_status_feeds(board.status_feeds());
        self.page
            .expanded
            .retain(|card| board.status_feed(card.feed).is_some());
        self.btop.take_if(|(btop, _)| {
            !board
                .status_feed(btop.read(cx).btop_feed())
                .is_some_and(|feed| feed.spec.collector.shows_host_btop())
        });
        let panels = std::mem::take(&mut self.page.panels);
        self.page.panels = self.panels_for_feeds(panels, self.page.style, cx);
    }

    /// One panel for each feed, in feed order. Panels in `current` stay with their feed.
    pub(super) fn panels_for_feeds(
        &self,
        mut current: Vec<Entity<FeedPanelView>>,
        style: StatusStyle,
        cx: &mut Context<Self>,
    ) -> Vec<Entity<FeedPanelView>> {
        let feeds = self.parts.board.read(cx).status_feeds();
        let ids: Vec<_> = feeds.iter().map(|feed| feed.id).collect();
        ids.into_iter()
            .map(|id| {
                if let Some(index) = current.iter().position(|panel| panel.read(cx).feed == id) {
                    return current.swap_remove(index);
                }
                let battery = self.feed_battery(id, cx);
                let board = self.parts.board.clone();
                cx.new(|cx| FeedPanelView::new(board, id, style, battery, cx))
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
        let feed = self.parts.board.read(cx).status_feed(id)?;
        matches!(feed.spec.collector, StatusCollector::Local(_)).then(|| self.battery.clone())
    }

    /// Expands a card, and collapses the open card of its group.
    pub(super) fn expand_card(&mut self, feed: FeedId, window: &Window, cx: &mut Context<Self>) {
        let board = self.parts.board.read(cx);
        let Some(group) = board
            .status_feed(feed)
            .and_then(|feed| feed.spec.collector.feed_expansion_group())
        else {
            return;
        };
        let board = self.parts.board.clone();
        let battery = self.feed_battery(feed, cx);
        let style = self.page.style;
        let panel = cx.new(|cx| FeedPanelView::new_expanded_panel(board, feed, style, battery, cx));
        self.page.expanded.retain(|card| card.group != group);
        let card = Self::expanded_card(feed, group, panel, window, cx);
        self.page.expanded.push(card);
        self.incoming = None;
        self.reveal = Some(feed);
        cx.notify();
    }

    fn expanded_card(
        feed: FeedId,
        group: FeedExpansionGroup,
        panel: Entity<FeedPanelView>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> ExpandedCard {
        let events = [
            cx.subscribe(&panel, move |view, _, _: &FeedDetailsClosed, cx| {
                view.collapse_card(feed, cx);
            }),
            cx.subscribe_in(
                &panel,
                window,
                move |view, _, _: &FeedBtopRequested, window, cx| {
                    view.open_btop_window(feed, window, cx);
                },
            ),
        ];
        ExpandedCard {
            feed,
            group,
            panel,
            _events: events,
        }
    }

    fn collapse_card(&mut self, feed: FeedId, cx: &mut Context<Self>) {
        self.page.expanded.retain(|card| card.feed != feed);
        self.incoming = None;
        cx.notify();
    }

    /// The expanded cards again, for the page that a slide brings into view.
    pub(super) fn copy_expanded_cards(
        &self,
        style: StatusStyle,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Vec<ExpandedCard> {
        let cards = self.page.expanded.iter();
        cards
            .map(|card| {
                let panel = cx.new(|cx| FeedPanelView::new_incoming_detail(&card.panel, style, cx));
                Self::expanded_card(card.feed, card.group, panel, window, cx)
            })
            .collect()
    }

    /// A computer without agent sessions or a usage proxy shows no usage card
    /// until the user opens it.
    pub(super) fn hides_empty_usage(&self, feed: &StatusFeed) -> bool {
        matches!(feed.spec.collector, StatusCollector::Usage(_))
            && self.page.expanded_panel(feed.id).is_none()
            && !matches!(feed.latest_reading(), Some(FeedData::Usage(usage)) if !usage.is_empty())
    }

    /// Whether the collapsed card of a feed lists its failing services. It gives
    /// the room to another expanded card of its group.
    pub(super) fn lists_failures(&self, feed: &StatusFeed) -> bool {
        let group = feed.spec.collector.feed_expansion_group();
        group.is_some_and(|group| {
            let mut expanded = self.page.expanded.iter();
            !expanded.any(|card| card.group == group && card.feed != feed.id)
        })
    }

    /// Give each panel the same answer that sets the height of its card.
    pub(super) fn update_listed_failures(&self, cx: &mut Context<Self>) {
        let feeds = self.parts.board.read(cx).status_feeds();
        let listed: Vec<_> = feeds.iter().map(|feed| self.lists_failures(feed)).collect();
        for page in std::iter::once(&self.page).chain(&self.incoming) {
            for (panel, &lists_failures) in page.panels.iter().zip(&listed) {
                panel.update(cx, |panel, cx| panel.set_lists_failures(lists_failures, cx));
            }
        }
    }

    pub(super) fn toggle_agent_usage(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.is_covered() {
            return;
        }
        let mut feeds = self.parts.board.read(cx).status_feeds().iter();
        let Some(feed) = feeds
            .find(|feed| matches!(feed.spec.collector, StatusCollector::Usage(_)))
            .map(|feed| feed.id)
        else {
            return;
        };
        if self.btop.take().is_none() && self.page.expanded_panel(feed).is_some() {
            self.collapse_card(feed, cx);
        } else {
            self.expand_card(feed, window, cx);
        }
    }

    /// Opens the btop window of a host, or brings an open one to that host.
    fn open_btop_window(&mut self, feed: FeedId, window: &mut Window, cx: &mut Context<Self>) {
        let open = self.btop.as_ref();
        if open.is_some_and(|(btop, _)| btop.read(cx).btop_feed() == feed) {
            return;
        }
        let board = self.parts.board.clone();
        let style = self.page.style;
        let btop = cx.new(|cx| BtopWindowView::new(board, feed, style, window, cx));
        let closed = cx.subscribe(&btop, |view, _, _: &BtopWindowClosed, cx| {
            view.btop = None;
            cx.notify();
        });
        self.btop = Some((btop, closed));
        cx.notify();
    }
}
