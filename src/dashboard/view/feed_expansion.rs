//! Feed expansions: the expanded feed cards, at most one in each expansion
//! group. A Services card and a Devices card can be open at the same time.

use crate::metrics::{FeedExpansionGroup, FeedId};

/// Expanded feed cards. Opening a card closes the other card of its group.
pub(super) struct FeedExpansions<T> {
    cards: Vec<ExpandedFeedCard<T>>,
}

struct ExpandedFeedCard<T> {
    feed: FeedId,
    group: FeedExpansionGroup,
    session: T,
}

impl<T> Default for FeedExpansions<T> {
    fn default() -> Self {
        Self { cards: Vec::new() }
    }
}

impl<T> FeedExpansions<T> {
    /// Expand a feed card and collapse the open card of the same group.
    pub(super) fn expand_feed_card(&mut self, feed: FeedId, group: FeedExpansionGroup, session: T) {
        self.cards
            .retain(|card| card.group != group && card.feed != feed);
        self.cards.push(ExpandedFeedCard {
            feed,
            group,
            session,
        });
    }

    pub(super) fn collapse_feed_card(&mut self, feed: FeedId) {
        self.cards.retain(|card| card.feed != feed);
    }

    /// Collapse the cards of feeds that `keep` rejects.
    pub(super) fn retain_feed_cards(&mut self, keep: impl Fn(FeedId) -> bool) {
        self.cards.retain(|card| keep(card.feed));
    }

    pub(super) fn collapse_all_feed_cards(&mut self) {
        self.cards.clear();
    }

    pub(super) fn is_empty(&self) -> bool {
        self.cards.is_empty()
    }

    /// Session of the expanded card for a feed, if it is open.
    pub(super) fn expanded_session(&self, feed: FeedId) -> Option<&T> {
        self.cards
            .iter()
            .find(|card| card.feed == feed)
            .map(|card| &card.session)
    }

    /// Whether a collapsed card has room for its failing rows. It gives the
    /// room to another expanded card of its group.
    pub(super) fn leaves_room_for_failures(&self, feed: FeedId, group: FeedExpansionGroup) -> bool {
        !self
            .cards
            .iter()
            .any(|card| card.group == group && card.feed != feed)
    }

    pub(super) fn sessions(&self) -> impl Iterator<Item = &T> {
        self.cards.iter().map(|card| &card.session)
    }

    /// Expanded sessions and their feeds.
    pub(super) fn feed_sessions_mut(&mut self) -> impl Iterator<Item = (FeedId, &mut T)> {
        self.cards
            .iter_mut()
            .map(|card| (card.feed, &mut card.session))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn expanded(expansions: &FeedExpansions<&'static str>) -> Vec<&'static str> {
        expansions.sessions().copied().collect()
    }

    #[test]
    fn services_and_devices_expand_together() {
        let mut expansions = FeedExpansions::default();
        expansions.expand_feed_card(FeedId(4), FeedExpansionGroup::Services, "service");
        expansions.expand_feed_card(FeedId(0), FeedExpansionGroup::Devices, "server");
        assert_eq!(expanded(&expansions), ["service", "server"]);
        assert_eq!(expansions.expanded_session(FeedId(4)), Some(&"service"));
        assert_eq!(expansions.expanded_session(FeedId(0)), Some(&"server"));
    }

    #[test]
    fn expanding_a_device_collapses_the_other_device() {
        let mut expansions = FeedExpansions::default();
        expansions.expand_feed_card(FeedId(4), FeedExpansionGroup::Services, "service");
        expansions.expand_feed_card(FeedId(0), FeedExpansionGroup::Devices, "server");
        expansions.expand_feed_card(FeedId(1), FeedExpansionGroup::Devices, "laptop");
        assert_eq!(expanded(&expansions), ["service", "laptop"]);
        assert_eq!(expansions.expanded_session(FeedId(0)), None);
    }

    #[test]
    fn expanding_a_service_collapses_the_other_service() {
        let mut expansions = FeedExpansions::default();
        expansions.expand_feed_card(FeedId(0), FeedExpansionGroup::Devices, "server");
        expansions.expand_feed_card(FeedId(4), FeedExpansionGroup::Services, "first");
        expansions.expand_feed_card(FeedId(5), FeedExpansionGroup::Services, "second");
        assert_eq!(expanded(&expansions), ["server", "second"]);
    }

    #[test]
    fn only_another_card_of_the_group_takes_the_room_for_failures() {
        use FeedExpansionGroup::{Devices, Services};
        let (services, usage, host) = (FeedId(4), FeedId(5), FeedId(0));
        let mut expansions = FeedExpansions::default();
        let has_room = |expansions: &FeedExpansions<_>| {
            expansions.leaves_room_for_failures(services, Services)
        };
        assert!(has_room(&expansions));
        expansions.expand_feed_card(host, Devices, "server");
        assert!(has_room(&expansions));
        expansions.expand_feed_card(usage, Services, "usage");
        assert!(!has_room(&expansions));
        // The full Services card replaces the other card, then collapses.
        expansions.expand_feed_card(services, Services, "service");
        assert_eq!(expanded(&expansions), ["server", "service"]);
        assert!(has_room(&expansions));
        expansions.collapse_feed_card(services);
        assert!(has_room(&expansions));
        expansions.expand_feed_card(usage, Services, "usage");
        expansions.collapse_feed_card(usage);
        assert!(has_room(&expansions));
    }

    #[test]
    fn a_removed_feed_collapses_only_its_card() {
        let mut expansions = FeedExpansions::default();
        expansions.expand_feed_card(FeedId(0), FeedExpansionGroup::Devices, "server");
        expansions.expand_feed_card(FeedId(4), FeedExpansionGroup::Services, "service");
        expansions.retain_feed_cards(|feed| feed == FeedId(4));
        assert_eq!(expanded(&expansions), ["service"]);
    }

    #[test]
    fn collapsing_one_card_keeps_the_other_group() {
        let mut expansions = FeedExpansions::default();
        expansions.expand_feed_card(FeedId(0), FeedExpansionGroup::Devices, "server");
        expansions.expand_feed_card(FeedId(4), FeedExpansionGroup::Services, "service");
        expansions.collapse_feed_card(FeedId(0));
        assert_eq!(expanded(&expansions), ["service"]);
        expansions.collapse_all_feed_cards();
        assert!(expansions.is_empty());
    }
}
