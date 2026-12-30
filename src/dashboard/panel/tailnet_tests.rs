use crate::config::StatusConfig;
use crate::metrics::{FeedData, FeedFreshness, StatusFeed, TailnetDevice, build_status_feeds};

use super::{CardedTailnetDevices, list_panel_height, side_panel_height};

#[test]
fn tailnet_height_excludes_self_when_local_card_is_configured() {
    let feeds = fixture_feeds(true, "CARDED-REMOTE");
    let carded = CardedTailnetDevices::from_status_feeds(&feeds);

    let height = side_panel_height(feeds.last().unwrap(), FeedFreshness::Live, true, &carded);

    assert!((height - list_panel_height(1)).abs() < f32::EPSILON);
}

#[test]
fn tailnet_peers_remain_visible_when_offline_local_card_is_configured() {
    let mut feeds = fixture_feeds(true, "CARDED-REMOTE");
    feeds[0].record_feed_poll(Err(anyhow::anyhow!("test local metrics unavailable")));
    assert_eq!(visible_names(&feeds), ["remote-device"]);
}

#[test]
fn tailnet_self_remains_visible_without_a_local_card() {
    let feeds = fixture_feeds(false, "CARDED-REMOTE");
    let carded = CardedTailnetDevices::from_status_feeds(&feeds);
    let feed = feeds.last().unwrap();
    assert_eq!(visible_names(&feeds), ["actual-self", "remote-device"]);
    assert!(
        (side_panel_height(feed, FeedFreshness::Live, true, &carded) - list_panel_height(2)).abs()
            < f32::EPSILON
    );
}

#[test]
fn tailnet_self_is_hidden_by_a_named_host_card_without_a_local_card() {
    let feeds = fixture_feeds(false, "ACTUAL-SELF");
    assert_eq!(visible_names(&feeds), ["remote-device", "carded-remote"]);
}

fn visible_names(feeds: &[StatusFeed]) -> Vec<String> {
    let Some(FeedData::Tailnet(devices)) = feeds.last().unwrap().latest_reading() else {
        panic!("fixture must have a Tailnet reading");
    };
    CardedTailnetDevices::from_status_feeds(feeds)
        .visible_devices(devices)
        .map(|device| device.name.clone())
        .collect()
}

fn fixture_feeds(local_card: bool, named_device: &str) -> Vec<StatusFeed> {
    let local = if local_card {
        "[[host]]\nname = 'remote-device'\nsource = 'local'\n"
    } else {
        ""
    };
    let config: StatusConfig = toml::from_str(&format!(
        "{local}\n[[host]]\nname = 'Named remote card'\nsource = 'tailscale'\ndevice = '{named_device}'\n\
         [tailscale]\nshow_devices = true"
    ))
    .unwrap();
    let mut feeds = build_status_feeds(&config)
        .unwrap()
        .into_iter()
        .map(StatusFeed::new)
        .collect::<Vec<_>>();
    feeds
        .last_mut()
        .unwrap()
        .record_feed_poll(Ok(FeedData::Tailnet(vec![
            fixture_device("actual-self", true),
            fixture_device("remote-device", false),
            fixture_device("carded-remote", false),
        ])));
    feeds
}

fn fixture_device(name: &str, is_self: bool) -> TailnetDevice {
    TailnetDevice {
        name: name.into(),
        os: "Windows".into(),
        online: true,
        is_self,
        last_seen: None,
    }
}
