use super::*;
use crate::metrics::{HostMetrics, build_status_feeds};

const ALPHA: &str = "[[host]]\nname = 'Alpha'\nsource = 'glances'\nurl = 'http://127.0.0.1:1'\n";
const BETA: &str = "[[host]]\nname = 'Beta'\nsource = 'glances'\nurl = 'http://127.0.0.1:2'\n";
const LOCAL: &str = "[[host]]\nname = 'Desk'\nsource = 'local'\n";
const PHONE: &str = "[[host]]\nname = 'Phone'\nsource = 'tailscale'\ndevice = 'phone'\n";
const LAPTOP: &str = "[[host]]\nname = 'Laptop'\nsource = 'glances'\n\
    url = 'http://127.0.0.1:3'\nfallback_device = 'laptop'\n";
const KUMA: &str = "[uptime_kuma]\nurl = 'http://127.0.0.1:4'\nstatus_page = 'example'\n";
const SCRUTINY: &str = "[scrutiny]\nurl = 'http://127.0.0.1:5'\n";

fn edit_feeds(feeds: Vec<StatusFeed>, config: &str) -> Vec<StatusFeed> {
    let config = toml::from_str(config).unwrap();
    update_status_feeds(feeds, build_status_feeds(&config).unwrap())
}

/// Feeds of a configuration. Each has one host sample and then a failed poll.
fn polled_feeds(config: &str) -> Vec<StatusFeed> {
    let mut feeds = edit_feeds(Vec::new(), config);
    for feed in &mut feeds {
        feed.record_feed_poll(Ok(host_reading(10.)));
        feed.record_feed_poll(Err(anyhow::anyhow!("no answer")));
    }
    feeds
}

fn host_reading(cpu: f32) -> FeedData {
    FeedData::Host(HostMetrics {
        cpu_percent: Some(cpu),
        ..HostMetrics::default()
    })
}

fn feed_ids(feeds: &[StatusFeed]) -> Vec<FeedId> {
    feeds.iter().map(|feed| feed.id).collect()
}

fn titles(feeds: &[StatusFeed]) -> Vec<&str> {
    feeds.iter().map(|feed| feed.spec.title.as_str()).collect()
}

/// Titles of the feeds that started fresh.
fn fresh_titles(feeds: &[StatusFeed]) -> Vec<&str> {
    let fresh = feeds.iter().filter(|feed| !feed.has_poll_result());
    fresh.map(|feed| feed.spec.title.as_str()).collect()
}

fn assert_kept_state(feed: &StatusFeed) {
    assert_eq!(feed.latest_reading(), Some(&host_reading(10.)));
    assert_eq!(feed.host_history().cpu_percent, [10.]);
    assert_eq!(feed.last_poll_error(), Some("no answer"));
}

#[test]
fn added_feed_leaves_the_feeds_after_it_unchanged() {
    let feeds = polled_feeds(BETA);
    let before = feed_ids(&feeds);
    let feeds = edit_feeds(feeds, &format!("{ALPHA}{BETA}"));
    assert_eq!(titles(&feeds), ["Alpha", "Beta", "AI Usage"]);
    assert_eq!(fresh_titles(&feeds), ["Alpha"]);
    assert_eq!(feed_ids(&feeds)[1..], before);
    assert_kept_state(&feeds[1]);
}

#[test]
fn removed_and_reordered_feeds_keep_the_state_of_the_others() {
    let feeds = polled_feeds(&format!("{ALPHA}{BETA}{LOCAL}"));
    let [alpha, _, desk, usage] = feed_ids(&feeds)[..] else {
        panic!("expected three hosts and AI Usage");
    };
    let feeds = edit_feeds(feeds, &format!("{LOCAL}{ALPHA}"));
    assert_eq!(titles(&feeds), ["Desk", "Alpha", "AI Usage"]);
    assert_eq!(feed_ids(&feeds), [desk, alpha, usage]);
    feeds.iter().for_each(assert_kept_state);
}

#[test]
fn changed_source_starts_fresh() {
    let feeds = polled_feeds(&format!("{ALPHA}{BETA}{KUMA}{SCRUTINY}"));
    let before = feed_ids(&feeds);
    let edited = format!("{ALPHA}{BETA}{KUMA}{SCRUTINY}")
        .replace("127.0.0.1:2", "127.0.0.1:20")
        .replace("'example'", "'other'");
    let feeds = edit_feeds(feeds, &edited);
    assert_eq!(fresh_titles(&feeds), ["Beta", "Services"]);
    assert!(!before.contains(&feeds[1].id));
}

#[test]
fn changed_usage_source_starts_fresh() {
    let proxy = "[ai_usage.proxy]\nurl = 'http://127.0.0.1:6/usage'\n";
    let feeds = edit_feeds(polled_feeds(LOCAL), &format!("{LOCAL}{proxy}"));
    assert_eq!(fresh_titles(&feeds), ["AI Usage"]);
}

#[test]
fn unchanged_usage_feed_keeps_its_range() {
    let mut feeds = polled_feeds(LOCAL);
    let StatusCollector::Usage(usage) = &mut feeds[1].spec.collector else {
        panic!("expected AI Usage");
    };
    usage.range = UsageRange::Quarter;
    let feeds = edit_feeds(feeds, &format!("{LOCAL}{ALPHA}"));
    let StatusCollector::Usage(usage) = &feeds[2].spec.collector else {
        panic!("expected AI Usage");
    };
    assert_eq!(usage.range, UsageRange::Quarter);
}

#[test]
fn title_and_show_btop_change_in_place() {
    let feeds = polled_feeds(ALPHA);
    let before = feed_ids(&feeds);
    let edited = ALPHA.replace("Alpha", "Renamed") + "show_btop = true\n";
    let feeds = edit_feeds(feeds, &edited);
    assert_eq!(feeds[0].spec.title, "Renamed");
    assert!(feeds[0].spec.collector.shows_host_btop());
    assert_eq!(feed_ids(&feeds), before);
    assert_kept_state(&feeds[0]);

    let feeds = edit_feeds(polled_feeds(LOCAL), &format!("{LOCAL}show_btop = false\n"));
    assert!(!feeds[0].spec.collector.shows_host_btop());
    assert_kept_state(&feeds[0]);
}

#[test]
fn cards_with_the_same_source_match_by_title_first() {
    let second = LOCAL.replace("Desk", "Second");
    let feeds = polled_feeds(&format!("{LOCAL}{second}"));
    let before = feed_ids(&feeds);
    let renamed = LOCAL.replace("Desk", "Renamed");
    let feeds = edit_feeds(feeds, &format!("{renamed}{second}"));
    assert_eq!(titles(&feeds), ["Renamed", "Second", "AI Usage"]);
    assert_eq!(feed_ids(&feeds), before);
}

#[test]
fn late_reply_reaches_only_its_own_feed() {
    let feeds = edit_feeds(Vec::new(), &format!("{ALPHA}{BETA}"));
    let [alpha, beta] = feed_ids(&feeds)[..2] else {
        panic!("expected two hosts");
    };
    let mut feeds = edit_feeds(feeds, &format!("{LOCAL}{BETA}"));
    assert!(!record_feed_reply(&mut feeds, alpha, Ok(host_reading(1.))));
    assert_eq!(fresh_titles(&feeds), ["Desk", "Beta", "AI Usage"]);
    assert!(record_feed_reply(&mut feeds, beta, Ok(host_reading(2.))));
    assert_eq!(feeds[1].latest_reading(), Some(&host_reading(2.)));
    assert_eq!(fresh_titles(&feeds), ["Desk", "AI Usage"]);
}

#[test]
fn direct_metrics_http_changes_only_the_feeds_that_use_it() {
    let config = format!("{LOCAL}{ALPHA}{PHONE}{KUMA}{SCRUTINY}[tailscale]\nshow_devices = true\n");
    let feeds = edit_feeds(
        polled_feeds(&config),
        &format!("direct_metrics_http = true\n{config}"),
    );
    assert_eq!(fresh_titles(&feeds), ["Alpha", "Services", "Disks"]);
}

#[test]
fn tailscale_command_changes_only_the_feeds_that_use_it() {
    let config = format!("{LOCAL}{ALPHA}{PHONE}{LAPTOP}{KUMA}[tailscale]\nshow_devices = true\n");
    let feeds = edit_feeds(
        polled_feeds(&config),
        &format!("{config}command = 'other-tailscale'\n"),
    );
    assert_eq!(fresh_titles(&feeds), ["Phone", "Laptop", "Tailnet"]);
}

#[test]
fn added_tailscale_feeds_share_the_reader_of_the_kept_feeds() {
    let config = format!("{LAPTOP}{PHONE}[tailscale]\nshow_devices = true\n");
    let mut feeds = edit_feeds(polled_feeds(PHONE), &config);
    assert_eq!(fresh_titles(&feeds), ["Laptop", "Tailnet"]);
    let readers: Vec<_> = feeds
        .iter_mut()
        .filter_map(|feed| feed.spec.collector.tailscale_reader_mut().cloned())
        .collect();
    assert_eq!(readers.len(), 3);
    assert!(
        readers
            .iter()
            .all(|reader| reader.shares_runs_with(&readers[0]))
    );
}
