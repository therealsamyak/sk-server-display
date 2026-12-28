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
        assert_eq!(feeds[1].title, "AI Usage");
    }
}

#[test]
fn every_option_in_the_example_configs_loads() {
    let lan: StatusConfig =
        toml::from_str(include_str!("../../../config.lan.example.toml")).unwrap();
    build_status_feeds(&lan).unwrap();
    let guide = include_str!("../../../docs/setup.md");
    let (_, example) = guide.split_once("```toml\n").unwrap();
    let (example, _) = example.split_once("```").unwrap();
    build_status_feeds(&toml::from_str(example).unwrap()).unwrap();

    // Uncomment each setting and table, but keep the explanations as comments.
    let text: String = include_str!("../../../config.example.toml")
        .lines()
        .map(|line| {
            let setting = line.strip_prefix("# ").filter(|text| {
                text.starts_with('[')
                    || text.split_once(" = ").is_some_and(|(key, _)| {
                        key.bytes().all(|c| c.is_ascii_lowercase() || c == b'_')
                    })
            });
            format!("{}\n", setting.unwrap_or(line))
        })
        .collect();
    let load = || toml::from_str::<StatusConfig>(&text).unwrap();
    let full = load();
    assert!(full.preset_wallpapers.is_some() && full.tailscale.show_devices);
    assert!(full.usage_t3.is_some() && full.usage_proxy.is_some());
    assert!(
        build_status_feeds(&full).is_err(),
        "choose one usage source"
    );

    let with_t3 = StatusConfig {
        usage_proxy: None,
        ..load()
    };
    let with_proxy = StatusConfig {
        usage_t3: None,
        ..load()
    };
    for config in [with_t3, with_proxy] {
        let titles: Vec<_> = build_status_feeds(&config)
            .unwrap()
            .into_iter()
            .map(|feed| feed.title)
            .collect();
        assert_eq!(
            titles,
            [
                "This machine",
                "Office server",
                "Travel laptop",
                "Services",
                "AI Usage",
                "Disks",
                "Tailnet"
            ]
        );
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
fn display_formats_keep_the_feeds_and_survive_a_profile_copy() {
    let default = StatusConfig::default();
    assert_eq!(default.clock_format, ClockFormat::Hours24);
    assert_eq!(default.temperature_unit, TemperatureUnit::Celsius);

    let text = "clock_format = '12h'\ntemperature_unit = 'fahrenheit'";
    let config: StatusConfig = toml::from_str(text).unwrap();
    assert_eq!(config.clock_format, ClockFormat::Hours12);
    assert_eq!(config.temperature_unit, TemperatureUnit::Fahrenheit);
    assert!(default.has_same_status_feeds(&config));
    let saved = toml::to_string_pretty(&config).unwrap();
    assert_eq!(toml::from_str::<StatusConfig>(&saved).unwrap(), config);

    for (invalid, expected) in [
        ("clock_format = '12'", "expected `24h` or `12h`"),
        (
            "temperature_unit = 'kelvin'",
            "expected `celsius` or `fahrenheit`",
        ),
    ] {
        let error = toml::from_str::<StatusConfig>(invalid).unwrap_err();
        assert!(error.to_string().contains(expected), "{error}");
    }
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
            ("AI Usage", "sessions", None),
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

#[test]
fn scrutiny_checks_the_glances_url_and_raid_arrays() {
    let load = |extra: &str| {
        let text = format!("[scrutiny]\nurl = 'https://disks.example.com'\n{extra}");
        let config: StatusConfig = toml::from_str(&text).unwrap();
        // A portable profile writes the configuration again.
        let saved = toml::to_string_pretty(&config).unwrap();
        assert_eq!(toml::from_str::<StatusConfig>(&saved).unwrap(), config);
        assert_eq!(saved.contains("raid"), extra.contains("raid"));
        build_status_feeds(&config)
    };
    let array = |level: u8, devices: &str| {
        format!("[[scrutiny.raid]]\nlevel = {level}\ndevices = {devices}\n")
    };
    let first = array(1, "['sda', 'sdb']");
    assert!(load("").is_ok());
    assert!(load("glances_url = 'http://glances.example.com:61208'").is_ok());
    assert!(load(&(first.clone() + &array(5, "['sdc', 'sdd', 'sde']"))).is_ok());
    assert!(load("[[scrutiny.raid1]]\nname = 'RAID 1'\ndevices = ['sda', 'sdb']").is_ok());
    for invalid in [
        "glances_url = 'ftp://glances.example.com'".to_string(),
        array(2, "['sda', 'sdb']"),
        array(1, "['sda']"),
        array(6, "['sda', 'sdb']"),
        array(1, "['sda', 'sda']"),
        first + &array(1, "['sdb', 'sdc']"),
    ] {
        assert!(load(&invalid).is_err(), "accepted {invalid}");
    }
}
