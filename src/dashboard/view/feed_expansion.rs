//! Feed expansions: the expanded feed cards, at most one in each expansion
//! group. A Services card and a Devices card can be open at the same time.

use crate::metrics::FeedExpansionGroup;

/// Expanded feed cards. Opening a card closes the other card of its group.
pub(super) struct FeedExpansions<T> {
    cards: Vec<ExpandedFeedCard<T>>,
}

struct ExpandedFeedCard<T> {
    index: usize,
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
    pub(super) fn expand_feed_card(&mut self, index: usize, group: FeedExpansionGroup, session: T) {
        self.cards
            .retain(|card| card.group != group && card.index != index);
        self.cards.push(ExpandedFeedCard {
            index,
            group,
            session,
        });
    }

    pub(super) fn collapse_feed_card(&mut self, index: usize) {
        self.cards.retain(|card| card.index != index);
    }

    pub(super) fn collapse_all_feed_cards(&mut self) {
        self.cards.clear();
    }

    pub(super) fn is_empty(&self) -> bool {
        self.cards.is_empty()
    }

    /// Session of the expanded card for a feed, if it is open.
    pub(super) fn expanded_session(&self, index: usize) -> Option<&T> {
        self.cards
            .iter()
            .find(|card| card.index == index)
            .map(|card| &card.session)
    }

    /// Whether a collapsed card has room for its failing rows. It gives the
    /// room to another expanded card of its group.
    pub(super) fn leaves_room_for_failures(&self, index: usize, group: FeedExpansionGroup) -> bool {
        !self
            .cards
            .iter()
            .any(|card| card.group == group && card.index != index)
    }

    pub(super) fn sessions(&self) -> impl Iterator<Item = &T> {
        self.cards.iter().map(|card| &card.session)
    }

    /// Expanded sessions and their feed indices.
    pub(super) fn indexed_sessions_mut(&mut self) -> impl Iterator<Item = (usize, &mut T)> {
        self.cards
            .iter_mut()
            .map(|card| (card.index, &mut card.session))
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
        expansions.expand_feed_card(4, FeedExpansionGroup::Services, "service");
        expansions.expand_feed_card(0, FeedExpansionGroup::Devices, "server");
        assert_eq!(expanded(&expansions), ["service", "server"]);
        assert_eq!(expansions.expanded_session(4), Some(&"service"));
        assert_eq!(expansions.expanded_session(0), Some(&"server"));
    }

    #[test]
    fn expanding_a_device_collapses_the_other_device() {
        let mut expansions = FeedExpansions::default();
        expansions.expand_feed_card(4, FeedExpansionGroup::Services, "service");
        expansions.expand_feed_card(0, FeedExpansionGroup::Devices, "server");
        expansions.expand_feed_card(1, FeedExpansionGroup::Devices, "laptop");
        assert_eq!(expanded(&expansions), ["service", "laptop"]);
        assert_eq!(expansions.expanded_session(0), None);
    }

    #[test]
    fn expanding_a_service_collapses_the_other_service() {
        let mut expansions = FeedExpansions::default();
        expansions.expand_feed_card(0, FeedExpansionGroup::Devices, "server");
        expansions.expand_feed_card(4, FeedExpansionGroup::Services, "first");
        expansions.expand_feed_card(5, FeedExpansionGroup::Services, "second");
        assert_eq!(expanded(&expansions), ["server", "second"]);
    }

    #[test]
    fn only_another_card_of_the_group_takes_the_room_for_failures() {
        use FeedExpansionGroup::{Devices, Services};
        let (services, usage, host) = (4, 5, 0);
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
    fn collapsing_one_card_keeps_the_other_group() {
        let mut expansions = FeedExpansions::default();
        expansions.expand_feed_card(0, FeedExpansionGroup::Devices, "server");
        expansions.expand_feed_card(4, FeedExpansionGroup::Services, "service");
        expansions.collapse_feed_card(0);
        assert_eq!(expanded(&expansions), ["service"]);
        expansions.collapse_all_feed_cards();
        assert!(expansions.is_empty());
    }
}
