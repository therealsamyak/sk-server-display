pub(crate) mod agent_usage;
mod board;
mod collector;
mod collectors;
mod feed;
mod feed_spec;
mod freshness;
#[cfg(test)]
mod lan_tests;
mod model;

pub(crate) use board::{StatusBoard, StatusFeedUpdated};
pub(crate) use collector::{FeedExpansionGroup, StatusCollector};
pub(crate) use feed::{FeedId, HOST_HISTORY_SAMPLES, HostHistory, StatusFeed};
pub(crate) use feed_spec::{StatusFeedSpec, build_status_feeds};
pub(crate) use freshness::FeedFreshness;
#[cfg(test)]
pub(crate) use model::ServiceHeartbeat;
pub(crate) use model::{
    DiskHealth, DiskState, DiskVolume, FeedData, HostMetrics, HostPresence, ServiceHealth,
    ServiceState, TailnetDevice,
};
