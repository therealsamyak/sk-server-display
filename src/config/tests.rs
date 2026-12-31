#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::{cell::Cell, fs, path::Path};

use super::*;
use crate::{
    metrics::build_status_feeds, platform::DisplaySelector, wallpaper::WallpaperId::Imported,
};

const EXAMPLE: &str = include_str!("../../config.example.toml");

/// Every key once, to see that an edit keeps the rest.
const FULL: &str = r#"# My display
clock_format = "12h" # wall clock

[window] # hall
display = 2
fullscreen = false

[[host]]
name = "This machine"
source = "local"

# The big one
[[host]]
source = "glances"
name = "Server"
url = "http://127.0.0.1:61208"

[ai_usage.t3]
time_zone = "UTC"
servers = [
  "https://a.example.com", # first
  "https://b.example.com",
]

[camera_sleep]
# Lunch is long.
absence_timeout_seconds = 900
enabled = true

[wallpapers]
# Night mode
play = "Night" # until spring
favorites = [
  # home
  "lake",
  "yolanda-kokomi", # sea
  "plain",
]

# Taken in 2025
[[wallpapers.images]]
path = "images/lake.jpg"
id = "lake"

[[wallpapers.slideshows]]
name = "Night"
items = ["lake", "yolanda-kokomi"]
interval_minutes = 30
# The end
"#;

fn parse(text: &str) -> StatusConfig {
    parse_status_config(text).unwrap_or_else(|problems| panic!("{text}\n{problems:?}"))
}

fn problems(text: &str) -> Vec<String> {
    let problems = parse_status_config(text).expect_err(text);
    problems.iter().map(ToString::to_string).collect()
}

fn write_config(folder: &Path, text: &str) -> (PathBuf, StatusConfigFile) {
    let path = folder.join("config.toml");
    fs::write(&path, text).unwrap();
    (path.clone(), StatusConfigFile::new(Some(path)))
}

/// Saves one change to `text` and returns the new text.
fn save(text: &str, change: impl Fn(&mut StatusConfig)) -> String {
    let folder = tempfile::tempdir().unwrap();
    let (path, mut file) = write_config(folder.path(), text);
    file.change_status_config(&|config| {
        change(config);
        Ok(())
    })
    .unwrap();
    fs::read_to_string(path).unwrap()
}

/// The example with every setting on, and the explanations still comments.
fn uncommented_example(text: &str) -> String {
    text.lines()
        .map(|line| {
            let setting = line.strip_prefix("# ").filter(|text| {
                text.starts_with('[')
                    || text.split_once(" = ").is_some_and(|(key, _)| {
                        key.bytes().all(|c| c.is_ascii_lowercase() || c == b'_')
                    })
            });
            format!("{}\n", setting.unwrap_or(line))
        })
        .collect()
}

#[test]
fn example_and_empty_config_enable_only_local_metrics() {
    assert_eq!(parse(""), StatusConfig::default());
    // Git can check the example out with Windows line endings.
    let unix = EXAMPLE.replace("\r\n", "\n");
    let windows = unix.replace('\n', "\r\n");
    for text in [&unix, &windows, ""] {
        let feeds = build_status_feeds(&parse(text)).unwrap();
        let titles: Vec<_> = feeds.iter().map(|feed| feed.title.as_str()).collect();
        assert_eq!(titles, ["This machine", "AI Usage"]);
        assert_eq!(feeds[0].source, "local");
        assert!(feeds[0].collector.shows_host_btop());
    }
}

#[test]
fn every_option_in_the_example_configs_loads() {
    let lan = include_str!("../../config.lan.example.toml");
    build_status_feeds(&parse(lan)).unwrap();
    assert!(parse(&uncommented_example(lan)).ai_usage.t3.is_some());

    let full = uncommented_example(EXAMPLE);
    // The example shows both usage sources, and only one can be on.
    let [problem] = &problems(&full)[..] else {
        panic!("{:?}", problems(&full));
    };
    assert!(
        problem.ends_with("ai_usage.proxy: use only one of [ai_usage.t3] and [ai_usage.proxy]")
    );
    let (start, rest) = full.split_once("[ai_usage.t3]").unwrap();
    let (t3, proxy) = rest.split_once("[ai_usage.proxy]").unwrap();
    let (proxy, end) = proxy.split_once("[camera_sleep]").unwrap();
    for source in [
        format!("[ai_usage.t3]{t3}"),
        format!("[ai_usage.proxy]{proxy}"),
    ] {
        let config = parse(&format!("{start}{source}[camera_sleep]{end}"));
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
        // Every key of the file is in the example.
        let mut keys = Vec::new();
        list_keys(&toml::Table::try_from(&config).unwrap(), &mut keys);
        for key in keys {
            assert!(
                full.contains(&format!("{key} = ")) || full.contains(&format!("{key}]")),
                "{key}"
            );
        }
    }
}

fn list_keys(table: &toml::Table, keys: &mut Vec<String>) {
    for (key, value) in table {
        keys.push(key.clone());
        let tables = match value {
            toml::Value::Array(values) => values.as_slice(),
            value => std::slice::from_ref(value),
        };
        for table in tables.iter().filter_map(toml::Value::as_table) {
            list_keys(table, keys);
        }
    }
}

#[test]
fn examples_in_the_documentation_load() {
    let mut examples = 0;
    for guide in [
        include_str!("../../README.md"),
        include_str!("../../docs/configuration.md"),
        include_str!("../../docs/setup.md"),
        include_str!("../../docs/t3-code.md"),
        include_str!("../../docs/migration.md"),
    ] {
        let guide = guide.replace("\r\n", "\n");
        for block in guide.split("```toml\n").skip(1) {
            let (example, _) = block.split_once("```").unwrap();
            // The migration guide also shows the old format.
            if !example.starts_with("# Old") {
                parse(example);
                examples += 1;
            }
        }
    }
    assert!(examples >= 2, "{examples} examples");
}

#[test]
fn every_table_can_have_only_some_of_its_keys() {
    let config = parse("[camera_sleep]\nenabled = true\nactive_hours = { start = '09:30' }");
    assert!(config.camera_sleep.enabled);
    assert_eq!(config.camera_sleep.absence_timeout_seconds.get(), 300);
    let hours = config.camera_sleep.active_hours.unwrap();
    assert_eq!(
        (hours.start.to_string(), hours.end.to_string()),
        ("09:30".into(), "22:00".into())
    );
    assert_eq!(parse("[camera_sleep]").camera_sleep.active_hours, None);

    let config = parse("[window]\nhide_app_icon = true\n[updates]\nrelease_candidates = true");
    assert_eq!(config.window.display, DisplaySelector::Last);
    assert!(
        config.window.fullscreen
            && config.updates.check
            && config.updates.system
            && config.t3_code.enabled
    );

    let config = parse("[[wallpapers.images]]\nid = 'lake'\npath = 'lake.jpg'");
    let image = &config.wallpapers.images[0];
    assert_eq!(
        (image.name.as_deref(), image.wallpaper_name()),
        (None, "lake")
    );
    let config = parse("[[wallpapers.slideshows]]\nname = 'Night'");
    assert_eq!(config.wallpapers.slideshows[0].interval_minutes.get(), 60);
}

#[test]
fn window_display_takes_a_name_or_a_number() {
    for (value, display) in [
        ("'last'", DisplaySelector::Last),
        ("'auto'", DisplaySelector::Auto),
        ("'primary'", DisplaySelector::Primary),
        ("3", DisplaySelector::Number(3.try_into().unwrap())),
    ] {
        let config = parse(&format!("[window]\ndisplay = {value}"));
        assert_eq!(config.window.display, display);
        assert_eq!(parse(&status_config_text(&config).unwrap()), config);
    }
    for value in ["0", "-1", "'2'", "'left'"] {
        let [problem] = &problems(&format!("[window]\ndisplay = {value}"))[..] else {
            panic!("{value}");
        };
        assert!(problem.starts_with("2:11: window.display: "), "{problem}");
        assert!(
            problem.contains(r#""last", "auto", "primary" or a number from 1"#),
            "{problem}"
        );
    }
}

#[test]
fn hosts_and_the_usage_card_can_be_off() {
    let titles = |text: &str| -> Vec<_> {
        let feeds = build_status_feeds(&parse(text)).unwrap();
        feeds.into_iter().map(|feed| feed.title).collect()
    };
    assert_eq!(titles("host = []"), ["AI Usage"]);
    assert_eq!(titles("[ai_usage]\nenabled = false"), ["This machine"]);
    assert!(titles("host = []\nai_usage.enabled = false").is_empty());

    let btop = |text: &str| {
        build_status_feeds(&parse(text)).unwrap()[0]
            .collector
            .shows_host_btop()
    };
    let host = "[[host]]\nname = 'A'\nsource = 'local'\n";
    assert!(btop(host));
    assert!(!btop(&format!("{host}show_btop = false")));
}

#[test]
fn host_cards_keep_order_and_use_aliases_independent_of_sources() {
    let config = parse(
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
    );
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
fn problems_name_the_place_the_key_and_the_allowed_values() {
    for (text, expected) in [
        (
            "clock_format = '12'",
            "1:16: clock_format: `12` is not allowed, use `24h` or `12h`",
        ),
        (
            "\ntemperature_unit = 'kelvin'",
            "2:20: temperature_unit: `kelvin` is not allowed, use `celsius` or `fahrenheit`",
        ),
        (
            "[power]\nkeep_awake = 'yes'",
            "2:14: power.keep_awake: invalid type: string, expected true or false",
        ),
        (
            "[ai_usage]\nproxy = 'https://example.com'",
            "2:9: ai_usage.proxy: invalid type: string, expected a table",
        ),
        (
            "[power]\nawake = true",
            "2:1: power.awake: unknown key `awake`, expected `keep_awake`",
        ),
        (
            "[presence]\nenabled = true",
            "1:2: presence: unknown key `presence`, expected one of",
        ),
        (
            "[uptime_kuma]\nurl = 'http://a.example'",
            "1:1: uptime_kuma.status_page: this key is required",
        ),
        (
            "[[host]]\nname = 'A'\nsource = 'local'\n[[host]]\nname = 'B'",
            "4:1: host[1].source: this key is required",
        ),
        (
            "[[host]]\nname = 'A'\nsource = 'ssh'",
            "3:10: host[0].source: `ssh` is not allowed, use one of `local`, `glances`, `tailscale`",
        ),
        (
            "[[host]]\nname = 'A'\nsource = 'glances'",
            "1:1: host[0].url: source = \"glances\" needs a URL",
        ),
        (
            "[[host]]\nname = ' '\nsource = 'local'",
            "2:1: host[0].name: enter a name",
        ),
        (
            "[[host]]\nname = 'A'\nsource = 'local'\nurl = 'http://a.example'",
            "4:1: host[0].url: only for source = \"glances\"",
        ),
        (
            "[[host]]\nname = 'A'\nsource = 'tailscale'\ndevice = 'a'\nshow_btop = true",
            "5:1: host[0].show_btop: only for source = \"local\" or \"glances\"",
        ),
        (
            "[scrutiny]\nurl = 'ftp://a.example'",
            "2:1: scrutiny.url: use an HTTP or HTTPS base URL",
        ),
        (
            "[ai_usage]\nrange = '1y'",
            "2:9: ai_usage.range: `1y` is not allowed, use one of `24h`, `7d`, `30d`, `90d`",
        ),
        (
            "[ai_usage.t3]\ntime_zone = 'Mars'\nservers = ['https://a.example']",
            "2:1: ai_usage.t3.time_zone: \"Mars\" is not a time zone",
        ),
        (
            "[ai_usage.t3]\ntime_zone = 'UTC'\nservers = ['https://a.example', 'http://a.example']",
            "3:33: ai_usage.t3.servers[1]: T3 usage requires HTTPS",
        ),
        (
            "[ai_usage.proxy]\nurl = 'https://a.example?key=1'",
            "2:1: ai_usage.proxy.url: use a summary URL without credentials",
        ),
        (
            "[camera_sleep]\nabsence_timeout_seconds = 5",
            "2:27: camera_sleep.absence_timeout_seconds: 5 is not allowed, use a whole number from 10 to 86400",
        ),
        (
            "[camera_sleep]\nactive_hours = { start = '25:00' }",
            "2:26: camera_sleep.active_hours.start: \"25:00\" is not a time from \"00:00\" to \"23:59\"",
        ),
        (
            "[camera_sleep]\nactive_hours = { start = '22:00' }",
            "2:1: camera_sleep.active_hours: start and end must be different times",
        ),
        (
            "[wallpapers]\nshow = 'lkae'",
            "2:1: wallpapers.show: \"lkae\" is not an id in [[wallpapers.images]] or a preset id",
        ),
        (
            "[wallpapers]\nplay = 'Night'",
            "2:1: wallpapers.play: \"Night\" is not a slideshow, use \"all\", \"favorites\"",
        ),
        (
            "[wallpapers]\nplay = 'all'\nshow = 'plain'",
            "2:1: wallpapers.play: use only one of show and play",
        ),
        (
            "[wallpapers]\nfavorites = ['hills', 'hills']",
            "2:23: wallpapers.favorites[1]: \"hills\" is listed twice",
        ),
        (
            "[wallpapers]\ninterval_minutes = 0",
            "2:20: wallpapers.interval_minutes: 0 is not allowed, use a whole number from 1",
        ),
        (
            "wallpapers.images = [{ id = 'lake', path = 'a.jpg' }, { id = 'lake', path = 'b.jpg' }]",
            "1:57: wallpapers.images[1].id: \"lake\" is used more than once",
        ),
        (
            "[[wallpapers.images]]\nid = 1\npath = 'a.jpg'",
            "2:6: wallpapers.images[0].id: invalid type: integer, expected",
        ),
    ] {
        let found = problems(text);
        assert_eq!(found.len(), 1, "{text}\n{found:?}");
        assert!(found[0].starts_with(expected), "{text}\n{}", found[0]);
    }
    // Notepad can start the file with a byte order mark.
    let found = problems("\u{feff}clock = 1\r\n");
    assert!(found[0].starts_with("1:1: clock: "), "{found:?}");
    // A syntax error has no key.
    let found = problems("[window]\nfullscreen = \n");
    assert!(found[0].starts_with("2:1"), "{found:?}");
}

#[test]
fn problems_do_not_show_a_pasted_secret() {
    for text in [
        "[ai_usage]\nproxy = 'hunter2'",
        "[ai_usage]\nproxy = 'https://name:hunter2@example.com, expected '",
        "[ai_usage]\nproxy = ['hunter2']",
        "[ai_usage.proxy]\nurl = 'https://name:hunter2@example.com'",
        "[ai_usage.proxy]\nurl = 'https://example.com'\ntoken = 'hunter2'",
        "[ai_usage.proxy]\nurl = 'https://example.com'\ntoken_env = hunter2",
        "[ai_usage.t3]\ntime_zone = 'UTC'\nservers = ['https://name:hunter2@example.com']",
        "[uptime_kuma]\nurl = 'http://example.com?key=hunter2'\nstatus_page = 'home'",
        "[window]\ndisplay = 'hunter2'",
        "[power]\nkeep_awake = 90210",
        "host = 'hunter2'",
    ] {
        let found = problems(text);
        assert!(!found.is_empty(), "{text}");
        let shown = found.concat();
        assert!(
            !shown.contains("hunter2") && !shown.contains("90210"),
            "{text}\n{found:?}"
        );
    }
}

#[test]
fn all_problems_are_reported_at_once() {
    let text = r#"
clock = "12h"
[window]
display = "left"
screen = 1
[uptime_kuma]
url = 5
status_page = "home"
[[host]]
name = "A"
[[host]]
name = "B"
source = "locl"
[[host]]
name = "C"
source = "local"
colour = "red"
"#;
    let found = problems(text);
    let keys: Vec<_> = found
        .iter()
        .map(|problem| problem.split(": ").take(2).collect::<Vec<_>>().join(" "))
        .collect();
    assert_eq!(
        keys,
        [
            "2:1 clock",
            "4:11 window.display",
            "5:1 window.screen",
            "7:7 uptime_kuma.url",
            "9:1 host[0].source",
            "13:10 host[1].source",
            "17:1 host[2].colour",
        ],
        "{found:#?}"
    );

    // The checks between keys also give all problems.
    let text = "[uptime_kuma]\nurl = 'a b'\nstatus_page = ''\n[wallpapers]\nshow = 'x'\nplay = 'y'";
    assert_eq!(problems(text).len(), 4);
}

#[test]
fn image_ids_and_slideshow_names_keep_clear_of_built_in_words() {
    let long = "x".repeat(65);
    for id in [
        "plain",
        "all",
        "favorites",
        "yolanda-kokomi",
        "",
        " lake",
        &long,
    ] {
        let text = format!("[[wallpapers.images]]\nid = '{id}'\npath = 'a.jpg'");
        assert!(
            problems(&text)[0].contains("wallpapers.images[0].id: "),
            "{id}"
        );
    }
    for name in ["All", "FAVORITES", " ", "night"] {
        let text = format!(
            "[[wallpapers.slideshows]]\nname = 'Night'\n[[wallpapers.slideshows]]\nname = '{name}'"
        );
        assert!(
            problems(&text)[0].starts_with("4:1: wallpapers.slideshows[1].name: "),
            "{name}"
        );
    }
}

#[test]
fn scrutiny_checks_the_glances_url_and_raid_arrays() {
    let load = |extra: &str| {
        parse_status_config(&format!(
            "[scrutiny]\nurl = 'https://disks.example.com'\n{extra}"
        ))
    };
    let array = |level: u8, devices: &str| {
        format!("[[scrutiny.raid]]\nlevel = {level}\ndevices = {devices}\n")
    };
    let first = array(1, "['sda', 'sdb']");
    for valid in [
        String::new(),
        "glances_url = 'http://glances.example.com:61208'".into(),
        first.clone() + &array(5, "['sdc', 'sdd', 'sde']"),
        "[[scrutiny.raid]]\nname = 'Data'\ndevices = ['sda', 'sdb']".into(),
    ] {
        assert!(load(&valid).is_ok(), "rejected {valid}");
    }
    for invalid in [
        "glances_url = 'ftp://glances.example.com'".to_string(),
        array(2, "['sda', 'sdb']"),
        array(1, "['sda']"),
        array(6, "['sda', 'sdb']"),
        array(1, "['sda', 'sda']"),
        first + &array(1, "['sdb', 'sdc']"),
        "[[scrutiny.raid1]]\ndevices = ['sda', 'sdb']".into(),
    ] {
        assert!(load(&invalid).is_err(), "accepted {invalid}");
    }
}

#[test]
fn a_save_changes_one_line_and_keeps_the_rest() {
    for (change, old, new) in [
        (
            (|config| config.window.fullscreen = true) as fn(&mut StatusConfig),
            "fullscreen = false",
            "fullscreen = true",
        ),
        (
            |config| config.camera_sleep.enabled = false,
            "enabled = true",
            "enabled = false",
        ),
        (
            |config| config.camera_sleep.stay_signed_in = true,
            "enabled = true\n",
            "enabled = true\nstay_signed_in = true\n",
        ),
        (
            |config| config.ai_usage.range = UsageRange::Month,
            "[ai_usage.t3]",
            "[ai_usage]\nrange = \"30d\"\n\n[ai_usage.t3]",
        ),
        (
            |config| {
                config
                    .wallpapers
                    .favorites
                    .push(WallpaperId::from_text("hills"))
            },
            "  \"plain\",\n]",
            "  \"plain\",\n  \"hills\",\n]",
        ),
        (
            |config| {
                config.wallpapers.favorites.remove(0);
            },
            "  # home\n  \"lake\",\n",
            "  # home\n",
        ),
        (
            |config| {
                config.wallpapers.favorites.remove(2);
            },
            ", # sea\n  \"plain\",\n]",
            ", # sea\n]",
        ),
        (
            |config| config.wallpapers.slideshows[0].items.swap(0, 1),
            r#"items = ["lake", "yolanda-kokomi"]"#,
            r#"items = ["yolanda-kokomi", "lake"]"#,
        ),
        (
            |config| {
                config.wallpapers.slideshows[0].items.remove(0);
            },
            r#"items = ["lake", "yolanda-kokomi"]"#,
            r#"items = ["yolanda-kokomi"]"#,
        ),
        (
            |config| config.wallpapers.images[0].placement = PanelPlacement::Split,
            "id = \"lake\"\n",
            "id = \"lake\"\nplacement = \"split\"\n",
        ),
        (
            |config| {
                config.wallpapers.slideshows.push(StatusPlaylist {
                    name: "Day".into(),
                    items: vec![WallpaperId::PLAIN],
                    interval_minutes: default_interval_minutes(),
                });
            },
            "# The end\n",
            "# The end\n\n[[wallpapers.slideshows]]\nname = \"Day\"\nitems = [\"plain\"]\ninterval_minutes = 60\n",
        ),
        (
            |config| {
                config.wallpapers.slideshows[0].name = "Dusk".into();
                config.wallpapers.play = Some(PlaylistChoice::Custom("Dusk".into()));
            },
            "\"Night\"",
            "\"Dusk\"",
        ),
        (
            |config| config.power.keep_awake = true,
            "# The end\n",
            "# The end\n\n[power]\nkeep_awake = true\n",
        ),
    ] {
        assert!(FULL.contains(old), "{old}");
        let expected = FULL.replace(old, new);
        assert_eq!(save(FULL, change), expected);
        // Windows line endings stay too.
        assert_eq!(
            save(&FULL.replace('\n', "\r\n"), change),
            expected.replace('\n', "\r\n")
        );
    }
}

#[test]
fn comments_stay_when_a_table_loses_its_only_key() {
    let text = "[wallpapers]\n# presets = \"wallpapers\"\nplay = \"all\" # my note\n";
    let saved = save(text, |config| {
        config.wallpapers.play = None;
        config.wallpapers.show = Some(WallpaperId::from_text("hills"));
    });
    assert_eq!(
        saved,
        "[wallpapers]\n# presets = \"wallpapers\"\n# my note\nshow = \"hills\"\n"
    );
    let saved = save(text, |config| config.wallpapers.play = None);
    assert_eq!(
        saved,
        "# presets = \"wallpapers\"\n# my note\n[wallpapers]\n"
    );
    let text = "[camera_sleep]\nenabled = true\n\n# In the office\n[camera_sleep.active_hours]\n\
                start = \"08:00\" # early\nend = \"17:00\"\n";
    let saved = save(text, |config| config.camera_sleep.active_hours = None);
    assert_eq!(
        saved,
        "# In the office\n# early\n[camera_sleep]\nenabled = true\n"
    );
}

#[test]
fn a_new_table_goes_below_the_examples_at_the_end() {
    let host = "[[host]]\nname = \"Office\"\nsource = \"local\"\n";
    let text = format!("{host}# show_btop = true\n\n# [tailscale]\n# show_devices = true\n");
    let saved = save(&text, |config| config.power.keep_awake = true);
    assert_eq!(saved, format!("{text}\n[power]\nkeep_awake = true\n"));
    parse(&saved.replace("# show_btop", "show_btop"));
}

#[test]
fn a_removed_key_leaves_its_comments() {
    let saved = save(FULL, |config| {
        config.wallpapers.play = None;
        config.wallpapers.show = Some(WallpaperId::from_text("lake"));
    });
    assert!(!saved.contains("\nplay = "), "{saved}");
    for kept in [
        "# Night mode",
        "# until spring",
        "# home",
        "show = \"lake\"",
        "# The end",
    ] {
        assert!(saved.contains(kept), "{kept} is not in {saved}");
    }
    let text = "[camera_sleep]\nenabled = true\n# In the office\nactive_hours = {} # local time\n";
    let saved = save(text, |config| config.camera_sleep.active_hours = None);
    assert_eq!(
        saved,
        "[camera_sleep]\nenabled = true\n# In the office\n# local time\n"
    );
}

#[test]
fn a_save_works_in_inline_tables_and_dotted_keys() {
    let text = "camera_sleep = { enabled = false } # off\nwallpapers = { images = [{ id = 'lake', path = 'a.jpg' }] }\n";
    let saved = save(text, |config| {
        config.camera_sleep.enabled = true;
        config.camera_sleep.active_hours = Some(ActiveHours::default());
        config.wallpapers.images[0].name = Some("Lake".into());
    });
    assert!(saved.contains("} # off\nwallpapers = {"), "{saved}");
    let config = parse(&saved);
    assert!(config.camera_sleep.enabled && config.camera_sleep.active_hours.is_some());
    assert_eq!(config.wallpapers.images[0].wallpaper_name(), "Lake");

    let saved = save("window.fullscreen = true\n", |config| {
        config.window.fullscreen = false
    });
    assert_eq!(saved, "window.fullscreen = false\n");
}

#[test]
fn an_unchanged_setting_does_not_write_the_file() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("config.toml");
    fs::write(&path, FULL).unwrap();
    let written = fs::metadata(&path).unwrap().modified().unwrap();
    let mut file = StatusConfigFile::new(Some(path.clone()));
    file.change_status_config(&|config| {
        config.window.fullscreen = false;
        Ok(())
    })
    .unwrap();
    assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), written);
}

#[test]
fn the_first_change_creates_the_default_file() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("server-status-display/config.toml");
    let mut file = StatusConfigFile::at_default_path(path.clone());
    assert_eq!(file.load_status_config().unwrap(), StatusConfig::default());
    file.change_status_config(&|config| {
        config.power.keep_awake = false;
        Ok(())
    })
    .unwrap();
    assert!(!path.exists(), "nothing changed");
    file.change_status_config(&|config| {
        config.power.keep_awake = true;
        Ok(())
    })
    .unwrap();
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        "[power]\nkeep_awake = true\n"
    );

    // From now on the file must exist.
    fs::remove_file(&path).unwrap();
    assert!(file.load_status_config().is_err());
    assert!(file.change_status_config(&|_| Ok(())).is_err());
    #[cfg(target_os = "linux")]
    assert!(file.config_for_reload().load_status_config().is_ok());
}

#[test]
fn an_explicit_file_must_exist() {
    let folder = tempfile::tempdir().unwrap();
    let mut file = StatusConfigFile::new(Some(folder.path().join("typo.toml")));
    let error = file.load_status_config().unwrap_err();
    assert!(error.to_string().contains("typo.toml"), "{error}");
    #[cfg(target_os = "linux")]
    assert!(file.config_for_reload().load_status_config().is_err());
}

#[test]
fn an_edit_by_another_program_during_a_save_stays() {
    let folder = tempfile::tempdir().unwrap();
    let (path, mut file) = write_config(folder.path(), "[power]\n");
    let runs = Cell::new(0);
    file.change_status_config(&|config| {
        if runs.replace(runs.get() + 1) == 0 {
            // An agent saves while the app has the old text.
            fs::write(&path, "# mine\nclock_format = \"12h\"\n[power]\n").unwrap();
        }
        config.power.keep_awake = true;
        Ok(())
    })
    .unwrap();
    assert_eq!(runs.get(), 2);
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        "# mine\nclock_format = \"12h\"\n[power]\nkeep_awake = true\n"
    );

    // A file that never holds still is an error, and its last text stays.
    fs::write(&path, "").unwrap();
    let runs = Cell::new(0);
    let error = file
        .change_status_config(&|config| {
            runs.set(runs.get() + 1);
            fs::write(&path, format!("# {}\n", runs.get())).unwrap();
            config.power.keep_awake = true;
            Ok(())
        })
        .unwrap_err();
    assert!(error.to_string().contains("keeps changing"), "{error}");
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        format!("# {}\n", runs.get())
    );
    assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
}

#[test]
fn two_quick_changes_and_an_edit_between_them_all_stay() {
    let folder = tempfile::tempdir().unwrap();
    let (path, mut file) = write_config(folder.path(), "");
    file.change_status_config(&|config| {
        config.power.keep_awake = true;
        Ok(())
    })
    .unwrap();
    let edited = fs::read_to_string(&path).unwrap() + "\n[updates]\ncheck = false\n";
    fs::write(&path, edited).unwrap();
    file.change_status_config(&|config| {
        config.camera_sleep.enabled = true;
        Ok(())
    })
    .unwrap();
    let config = file.load_status_config().unwrap();
    assert!(config.power.keep_awake && !config.updates.check && config.camera_sleep.enabled);
}

#[test]
fn an_invalid_file_is_left_alone() {
    let folder = tempfile::tempdir().unwrap();
    for text in ["[power]\nkeep_awake = maybe\n", "[power]\nawake = true\n"] {
        let (path, mut file) = write_config(folder.path(), text);
        let error = file
            .change_status_config(&|config| {
                config.power.keep_awake = true;
                Ok(())
            })
            .unwrap_err();
        assert!(error.to_string().contains("config.toml:2:"), "{error}");
        assert_eq!(fs::read_to_string(&path).unwrap(), text);
    }
}

#[test]
fn a_change_that_does_not_work_is_not_saved() {
    let folder = tempfile::tempdir().unwrap();
    let (path, mut file) = write_config(folder.path(), FULL);
    let error = file
        .change_status_config(&|config| {
            config.wallpapers.slideshows.clear();
            Ok(())
        })
        .unwrap_err();
    assert!(
        format!("{error:#}").contains("wallpapers.play"),
        "{error:#}"
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), FULL);
}

/// Links `link` to the file `target`. Gives `false` on Windows without the
/// right to create links, which needs Developer Mode or an administrator.
pub(super) fn link_to_file(target: &Path, link: &Path) -> bool {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
    #[cfg(windows)]
    if let Err(error) = std::os::windows::fs::symlink_file(target, link) {
        const ERROR_PRIVILEGE_NOT_HELD: i32 = 1314;
        assert_eq!(
            error.raw_os_error(),
            Some(ERROR_PRIVILEGE_NOT_HELD),
            "{error}"
        );
        return false;
    }
    true
}

#[test]
fn a_save_follows_a_link_and_keeps_the_permissions() {
    let folder = tempfile::tempdir().unwrap();
    let dotfiles = folder.path().join("dotfiles");
    fs::create_dir(&dotfiles).unwrap();
    let target = dotfiles.join("display.toml");
    fs::write(&target, "# linked\n").unwrap();
    #[cfg(unix)]
    fs::set_permissions(&target, PermissionsExt::from_mode(0o640)).unwrap();
    let link = folder.path().join("config.toml");
    if !link_to_file(&Path::new("dotfiles").join("display.toml"), &link) {
        return;
    }

    let keep_awake = |config: &mut StatusConfig| {
        config.power.keep_awake = true;
        Ok(())
    };
    let mut file = StatusConfigFile::new(Some(link.clone()));
    file.change_status_config(&keep_awake).unwrap();
    assert!(link.is_symlink());
    let saved = fs::read_to_string(&target).unwrap();
    assert!(
        saved.contains("# linked") && saved.contains("keep_awake = true"),
        "{saved}"
    );
    let writable = fs::metadata(&target).unwrap().permissions();
    #[cfg(unix)]
    assert_eq!(writable.mode() & 0o777, 0o640);

    let mut read_only = writable.clone();
    read_only.set_readonly(true);
    fs::set_permissions(&target, read_only).unwrap();
    let error = file
        .change_status_config(&|config| {
            config.power.keep_awake = false;
            Ok(())
        })
        .unwrap_err();
    assert!(format!("{error:#}").contains("read-only"), "{error:#}");

    fs::set_permissions(&target, writable).unwrap();
    fs::remove_file(&target).unwrap();
    let mut file = StatusConfigFile::at_default_path(link.clone());
    assert!(file.change_status_config(&keep_awake).is_err());
    assert!(link.is_symlink() && !target.exists());
}

#[test]
fn image_paths_start_at_the_folder_of_the_file() {
    let folder = tempfile::tempdir().unwrap();
    let text = "[wallpapers]\npresets = 'art'\n\n[[wallpapers.images]]\nid = 'lake'\npath = 'images/lake.jpg'\n";
    let (path, mut file) = write_config(folder.path(), text);
    let config = file.load_status_config().unwrap();
    assert_eq!(config.wallpapers.presets, Some(folder.path().join("art")));
    let lake = config.wallpapers.images[0].clone();
    assert_eq!(lake.path, folder.path().join("images/lake.jpg"));

    // Settings knows the full paths. The file keeps short ones in its folder.
    let new = |id: &str, path: PathBuf| ImportedWallpaper {
        id: ImageId::new(id),
        name: Some("Name".into()),
        path,
        placement: PanelPlacement::default(),
        appearance: PanelAppearance::default(),
    };
    let elsewhere = folder.path().parent().unwrap().join("b.jpg");
    file.change_status_config(&|config| {
        let images = &mut config.wallpapers.images;
        images[0] = lake.clone();
        images[0].name = Some("Lake".into());
        images.push(new("a", folder.path().join("images").join("a.jpg")));
        images.push(new("b", elsewhere.clone()));
        Ok(())
    })
    .unwrap();
    let saved = parse(&fs::read_to_string(&path).unwrap());
    let paths: Vec<_> = saved
        .wallpapers
        .images
        .iter()
        .map(|image| &image.path)
        .collect();
    assert_eq!(
        paths,
        [
            Path::new("images/lake.jpg"),
            Path::new("images/a.jpg"),
            &elsewhere
        ]
    );
}

#[test]
fn image_ids_come_from_the_name() {
    let id = |name: &str, images: &[ImportedWallpaper]| {
        crate::wallpaper::ImageId::from_image_name(name, images).text()
    };
    assert_eq!(id("Night Lake (2).JPG", &[]), "night-lake-2-jpg");
    assert_eq!(id("湖", &[]), "湖");
    assert_eq!(id("***", &[]), "image");
    assert_eq!(id("Plain", &[]), "plain-2");
    assert_eq!(id("ALL", &[]), "all-2");
    let images = parse(FULL).wallpapers.images;
    assert_eq!(Imported(images[0].id), WallpaperId::from_text("lake"));
    assert_eq!(id("Lake", &images), "lake-2");
}

#[test]
fn an_exported_text_has_only_the_changed_settings() {
    let config = parse(FULL);
    let text = status_config_text(&config).unwrap();
    assert_eq!(parse(&text), config);
    assert!(
        !text.contains("temperature_unit") && !text.contains('#'),
        "{text}"
    );
    assert_eq!(status_config_text(&StatusConfig::default()).unwrap(), "");
}
