pub(crate) mod agent_usage;
mod board;
mod collector;
mod collectors;
mod feed;
#[cfg(test)]
mod lan_tests;
mod model;
mod service_history;

pub(crate) use board::{StatusBoard, StatusFeedUpdated};
pub(crate) use collector::{
    FeedExpansionGroup, HostDetail, StatusCollector, StatusFeedSpec, build_status_feeds,
};
pub(crate) use feed::{
    DetailWatchGuard, FeedFreshness, FeedId, HOST_HISTORY_SAMPLES, HostHistory, StatusFeed,
};
#[cfg(test)]
pub(crate) use model::ServiceHeartbeat;
pub(crate) use model::{
    DiskHealth, DiskState, DiskVolume, FeedData, HostMetrics, HostPresence, ServiceHealth,
    ServiceState, TailnetDevice,
};
pub(crate) use service_history::HISTORY_SLOTS;
