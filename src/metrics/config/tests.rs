use super::*;

#[test]
fn example_and_empty_config_enable_only_local_metrics() {
    let empty: StatusConfig = toml::from_str("").unwrap();
    assert_eq!(empty, StatusConfig::default());
    let example = toml::from_str(include_str!("../../../config.example.toml")).unwrap();
    for config in [example, empty] {
        let feeds = build_status_feeds(&config).unwrap();
        assert_eq!(feeds.len(), 2);
        assert_eq!(feeds[0].title, "This machine");
        assert_eq!(feeds[0].source, "local");
        assert_eq!(feeds[1].title, "Usage");
    }
}

#[test]
fn refresh_requires_the_default_config_after_loading_it() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("config.toml");
    let mut profile = StatusConfigFile {
        path: Some(path.clone()),
        explicit: false,
        loaded: false,
    };
    let (config, _) = profile.load_status_feed_config().unwrap();
    assert_eq!(config, StatusConfig::default());

    let text = "[[host]]\nname = 'Server'\nsource = 'glances'\nurl = 'http://localhost:61208'\n";
    std::fs::write(&path, text).unwrap();
    let (_, feeds) = profile.load_status_feed_config().unwrap();
    assert_eq!(feeds[0].title, "Server");
    std::fs::remove_file(&path).unwrap();
    let error = profile.load_status_feed_config().unwrap_err();
    assert!(error.to_string().contains("cannot read status config"));
    #[cfg(target_os = "linux")]
    assert_eq!(
        profile
            .clone()
            .config_for_reload()
            .read_status_config()
            .unwrap(),
        StatusConfig::default()
    );

    std::fs::write(&path, text).unwrap();
    let (_, feeds) = profile.load_status_feed_config().unwrap();
    assert_eq!(feeds[0].title, "Server");
}

#[cfg(target_os = "linux")]
#[test]
fn reload_still_requires_an_explicit_config() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("config.toml");
    std::fs::write(&path, "").unwrap();
    let mut profile = StatusConfigFile::new(Some(path.clone()));
    profile.read_status_config().unwrap();
    std::fs::remove_file(path).unwrap();

    let error = profile
        .config_for_reload()
        .read_status_config()
        .unwrap_err();
    assert!(error.to_string().contains("cannot read status config"));
}

#[test]
fn artwork_only_changes_keep_the_same_status_feeds() {
    let original = StatusConfig::default();
    let mut edited = StatusConfig {
        preset_wallpapers: Some(PathBuf::from("wallpapers")),
        ..StatusConfig::default()
    };
    assert!(original.has_same_status_feeds(&edited));
    edited.direct_metrics_http = true;
    assert!(!original.has_same_status_feeds(&edited));
}

#[test]
fn host_cards_keep_order_and_use_aliases_independent_of_sources() {
    let config: StatusConfig = toml::from_str(
        r#"
        [[host]]
        name = "Office server"
        source = "glances"
        url = "http://127.0.0.1:61208"

        [[host]]
        name = "Travel laptop"
        source = "tailscale"
        device = "laptop"

        [[host]]
        name = "Wall display"
        source = "local"
        "#,
    )
    .unwrap();
    let feeds = build_status_feeds(&config).unwrap();
    let cards: Vec<_> = feeds
        .iter()
        .map(|feed| {
            (
                feed.title.as_str(),
                feed.source,
                feed.collector.tailnet_device_name(),
            )
        })
        .collect();
    assert_eq!(
        cards,
        [
            ("Office server", "Glances", None),
            ("Travel laptop", "Tailscale", Some("laptop")),
            ("Wall display", "local", None),
            ("Usage", "sessions", None),
        ]
    );
}

#[test]
fn rejects_fields_that_do_not_belong_to_the_selected_source() {
    let text = r#"
        [[host]]
        name = "x"
        source = "local"
        url = "http://127.0.0.1"
    "#;
    assert!(toml::from_str::<StatusConfig>(text).is_err());
}

#[test]
fn refresh_rejects_an_invalid_usage_proxy_before_replacing_the_board() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let mut profile = StatusConfigFile::new(Some(path.clone()));
    std::fs::write(
        &path,
        "[usage_proxy]\nurl = 'https://usage.example.org/summary'",
    )
    .unwrap();
    profile.load_status_feed_config().unwrap();
    std::fs::write(
        &path,
        "[usage_proxy]\nurl = 'https://usage.example.org/summary?key=example'",
    )
    .unwrap();
    assert!(profile.load_status_feed_config().is_err());
}
