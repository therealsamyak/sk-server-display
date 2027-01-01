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

#[expect(
    clippy::unnecessary_wraps,
    reason = "changes of the configuration can fail"
)]
fn keep_awake(config: &mut StatusConfig) -> anyhow::Result<()> {
    config.power.keep_awake = true;
    Ok(())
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
fn cards_follow_the_hosts_and_the_usage_card() {
    let hosts = "[[host]]\nname = 'Laptop'\nsource = 'tailscale'\ndevice = 'a'\n\
                 [[host]]\nname = 'Desk'\nsource = 'local'\nshow_btop = false";
    for (text, expected) in [
        (EXAMPLE, &["This machine", "AI Usage"][..]),
        ("", &["This machine", "AI Usage"]),
        (hosts, &["Laptop", "Desk", "AI Usage"]),
        ("host = []\nai_usage.enabled = false", &[]),
    ] {
        let feeds = build_status_feeds(&parse(text));
        let titles: Vec<_> = feeds.iter().map(|feed| feed.title.as_str()).collect();
        assert_eq!(titles, expected);
        let shows_btop = feeds.iter().any(|feed| feed.show_btop);
        assert_eq!(shows_btop, titles.contains(&"This machine"));
    }
}

#[test]
fn every_option_in_the_example_configs_loads() {
    let lan = include_str!("../../config.lan.example.toml");
    build_status_feeds(&parse(lan));
    parse(&uncommented_example(lan));

    // The example shows both usage sources, and only one can be on.
    let full = uncommented_example(EXAMPLE);
    let found = problems(&full);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].contains("ai_usage.proxy: use only one of"));
    let t3 = full.find("[ai_usage.t3]").unwrap();
    let proxy = full.find("[ai_usage.proxy]").unwrap();
    let end = full.find("[camera_sleep]").unwrap();
    for unused in [t3..proxy, proxy..end] {
        let mut text = full.clone();
        text.replace_range(unused, "");
        assert_eq!(build_status_feeds(&parse(&text)).len(), 7);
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
fn keys_that_are_left_out_keep_their_defaults() {
    assert_eq!(parse(""), StatusConfig::default());
    let config = parse("[camera_sleep]\nactive_hours = { start = '09:30' }\n[window]\ndisplay = 3");
    assert_eq!(config.camera_sleep.absence_timeout_seconds.get(), 300);
    let hours = config.camera_sleep.active_hours.unwrap();
    assert_eq!(format!("{} {}", hours.start, hours.end), "09:30 22:00");
    assert_eq!(
        config.window.display,
        DisplaySelector::Number(3.try_into().unwrap())
    );
    assert!(config.window.fullscreen);
}

#[test]
fn the_services_card_polls_at_the_configured_interval() {
    let kuma = "host = []\nai_usage.enabled = false\n\
                [uptime_kuma]\nurl = 'http://a.example'\nstatus_page = 'home'\n";
    for (key, seconds) in [("", 30), ("poll_interval_seconds = 120", 120)] {
        let feeds = build_status_feeds(&parse(&format!("{kuma}{key}")));
        let intervals: Vec<_> = feeds.iter().map(|feed| feed.poll_interval).collect();
        assert_eq!(intervals, [std::time::Duration::from_secs(seconds)]);
    }
}

/// One file for each kind of problem, with all that it reports.
const WRONG_FILES: [(&str, &[&str]); 4] = [
    // Notepad can start the file with a byte order mark. A syntax error has no key.
    ("\u{feff}clock = \r\n", &["1:"]),
    (
        r#"clock = 1
clock_format = '12'
[window]
display = '2'
[power]
keep_awake = 'yes'
[uptime_kuma]
url = 5
status_page = 'home'
poll_interval_seconds = 0
[[host]]
name = 'A'
source = 'glances'
[[host]]
name = 'B'
source = 'local'
url = 'http://a.example'
device = 'b'
[[host]]
name = 'C'
[[host]]
name = 'D'
source = 'ssh'
[camera_sleep]
absence_timeout_seconds = 5
active_hours = { start = '25:00' }
[scrutiny]
url = 'ftp://a.example'
"#,
        &[
            "1:1: clock: unknown key `clock`, expected one of `clock_format`",
            "2:16: clock_format: `12` is not allowed, use `24h` or `12h`",
            "4:11: window.display: expected \"last\", \"auto\", \"primary\" or a number from 1",
            "6:14: power.keep_awake: invalid type: string, expected true or false",
            "8:7: uptime_kuma.url: invalid type: integer, expected a string",
            "10:25: uptime_kuma.poll_interval_seconds: 0 is not allowed, use a whole number from 10 to 86400",
            "11:1: host[0].url: source = \"glances\" needs a URL",
            "17:1: host[1].url: only for source = \"glances\"",
            "18:1: host[1].device: only for source = \"tailscale\"",
            "19:1: host[2].source: this key is required",
            "23:10: host[3].source: `ssh` is not allowed, use one of `local`, `glances`, `tailscale`",
            "25:27: camera_sleep.absence_timeout_seconds: 5 is not allowed, use a whole number from 10 to 86400",
            "26:26: camera_sleep.active_hours.start: \"25:00\" is not a time from \"00:00\" to \"23:59\"",
            "28:7: scrutiny.url: use an HTTP or HTTPS base URL",
        ],
    ),
    // The rules between keys need every key.
    (
        r#"[[host]]
name = ' '
source = 'local'
[ai_usage.t3]
time_zone = 'Mars'
servers = ['https://a.example', 'http://a.example']
[camera_sleep]
active_hours = { start = '22:00' }
[scrutiny]
url = 'http://a.example'
raid = [
{ level = 2, devices = ['a', 'b'] },
{ level = 6, devices = ['b', 'c'] },
]
"#,
        &[
            "2:1: host[0].name: enter a name",
            "5:1: ai_usage.t3.time_zone: \"Mars\" is not a time zone",
            "6:33: ai_usage.t3.servers[1]: T3 usage requires HTTPS",
            "8:1: camera_sleep.active_hours: start and end must be different times",
            "12:3: scrutiny.raid[0].level: 2 is not allowed, use 0, 1, 4, 5, 6 or 10",
            "13:14: scrutiny.raid[1].devices: RAID 6 needs at least 3 devices",
            "13:25: scrutiny.raid[1].devices[0]: \"b\" is listed more than once",
        ],
    ),
    (
        r#"[wallpapers]
play = 'Day'
show = 'lkae'
favorites = ['hills', 'hills']
images = [
{ id = 'lake', path = 'a.jpg' },
{ id = 'lake', path = 'b.jpg' },
{ id = 'all', path = 'c.jpg' },
{ id = 'plain', path = 'd.jpg' },
{ id = ' x', path = '' },
]
slideshows = [
{ name = 'Night' },
{ name = 'night' },
{ name = 'All' },
{ name = ' ' },
]
"#,
        &[
            "2:1: wallpapers.play: \"Day\" is not a slideshow, use \"all\", \"favorites\"",
            "2:1: wallpapers.play: use only one of show and play",
            "3:1: wallpapers.show: \"lkae\" is not an id in [[wallpapers.images]] or a preset id",
            "4:23: wallpapers.favorites[1]: \"hills\" is listed twice",
            "7:3: wallpapers.images[1].id: \"lake\" is used more than once",
            "8:3: wallpapers.images[2].id: \"all\" is a name of the app",
            "9:3: wallpapers.images[3].id: \"plain\" is a name of the app",
            "10:3: wallpapers.images[4].id: use 1 to 64 characters",
            "10:14: wallpapers.images[4].path: enter the path",
            "14:3: wallpapers.slideshows[1].name: A slideshow already uses this name.",
            "15:3: wallpapers.slideshows[2].name: A slideshow already uses this name.",
            "16:3: wallpapers.slideshows[3].name: Enter a slideshow name.",
        ],
    ),
];

#[test]
fn all_problems_have_their_place_key_and_allowed_values() {
    for (text, expected) in WRONG_FILES {
        let found = problems(text);
        assert_eq!(found.len(), expected.len(), "{found:#?}");
        for (found, expected) in found.iter().zip(expected) {
            assert!(found.starts_with(expected), "{found}\n{expected}");
        }
    }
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
fn a_save_changes_only_its_key_and_keeps_the_rest() {
    type Change = fn(&mut StatusConfig);
    let edits: [(Change, &str, &str); 9] = [
        (
            |config| config.window.fullscreen = true,
            "fullscreen = false",
            "fullscreen = true",
        ),
        (
            |config| config.camera_sleep.stay_signed_in = true,
            "enabled = true\n",
            "enabled = true\nstay_signed_in = true\n",
        ),
        (
            |config| config.ai_usage.range = UsageRange::Month,
            "# The end\n",
            "# The end\n\n[ai_usage]\nrange = \"30d\"\n",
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
                config.wallpapers.favorites.remove(2);
            },
            ", # sea\n  \"plain\",\n]",
            ", # sea\n]",
        ),
        (
            |config| {
                config.wallpapers.slideshows[0].items.remove(0);
            },
            r#"items = ["lake", "yolanda-kokomi"]"#,
            r#"items = ["yolanda-kokomi"]"#,
        ),
        // Both comments stay when their key is removed.
        (
            |config| {
                config.wallpapers.play = None;
                config.wallpapers.slideshows.clear();
            },
            "play = \"Night\" # until spring\n",
            "# until spring\n",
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
    ];
    for (change, old, new) in edits {
        assert!(FULL.contains(old), "{old}");
        let mut expected = FULL.replace(old, new);
        if new == "# until spring\n" {
            let list = expected.find("\n[[wallpapers.slideshows]]").unwrap();
            expected.replace_range(list..expected.find("# The end").unwrap(), "");
        }
        assert_eq!(save(FULL, change), expected);
        // Windows line endings stay too.
        assert_eq!(
            save(&FULL.replace('\n', "\r\n"), change),
            expected.replace('\n', "\r\n")
        );
    }

    // Commented examples above a removed slideshow stay, and so does the byte order mark.
    let list = "[[wallpapers.slideshows]]\nname =";
    let text =
        format!("\u{feff}window.fullscreen = true\n# x = 1\n\n# Mine\n{list} 'A'\n\n{list} 'B'\n");
    let saved = save(&text, |config| {
        config.window.hide_app_icon = true;
        config.wallpapers.slideshows.remove(0);
    });
    let expected = format!(
        "\u{feff}window.fullscreen = true\nwindow.hide_app_icon = true\n# x = 1\n# Mine\n\n{list} 'B'\n"
    );
    assert_eq!(saved, expected);
}

#[test]
fn each_configuration_can_change_into_each_other_one() {
    let inline = "wallpapers = { images = [{ id = 'a', path = 'a.jpg' }, { id = 'b', path = 'b.jpg' }], play = 'all' }\n\
                  camera_sleep = { active_hours = { end = '09:00' } }\nhost = []";
    let dotted = "window.fullscreen = false\nai_usage.proxy.url = 'https://a.example'\n\
                  wallpapers.favorites = ['hills', # a\n 'plain'] # b\n\n[[host]]\nname = 'A'\nsource = 'local'";
    let nested = "[scrutiny]\nurl = 'http://a.example'\n  [[scrutiny.raid]]\n  devices = ['a', 'b']\n\
                  [camera_sleep.active_hours]\nstart = '07:00'\n[[wallpapers.images]]\nid = 'c'\npath = 'c.jpg'";
    let texts = [
        "",
        "# Only a comment",
        EXAMPLE,
        FULL,
        inline,
        dotted,
        nested,
    ];
    for (from, to) in texts.iter().flat_map(|from| texts.map(|to| (*from, to))) {
        let old = parse(from);
        // The app never changes the hosts.
        let new = StatusConfig {
            hosts: old.hosts.clone(),
            ..parse(to)
        };
        let saved = edit::edit_status_config(from, &old, &new)
            .unwrap_or_else(|error| panic!("{from}\n---\n{to}\n{error:#}"));
        for comment in from.lines().filter(|line| line.starts_with('#')) {
            assert!(saved.contains(comment), "{comment} is missing in {saved}");
        }
    }
}

#[test]
fn the_first_change_creates_the_default_file() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("server-status-display/config.toml");
    let mut file = StatusConfigFile::at_default_path(path.clone());
    file.change_status_config(&|_| Ok(())).unwrap();
    assert!(!path.exists(), "nothing changed");
    file.change_status_config(&keep_awake).unwrap();
    let saved = fs::read_to_string(&path).unwrap();
    assert_eq!(saved, "[power]\nkeep_awake = true\n");

    // From now on the file must exist, as a file from the command line always must.
    fs::remove_file(&path).unwrap();
    assert!(file.change_status_config(&|_| Ok(())).is_err());
    let mut explicit = StatusConfigFile::new(Some(path));
    assert!(explicit.load_status_config().is_err());
}

#[test]
fn a_removed_key_leaves_all_its_comments() {
    type Change = fn(&mut StatusConfig);
    let edits: [(&str, Change, &str); 4] = [
        (
            "[wallpapers]\n# presets = \"wallpapers\"\nplay = \"all\" # my note\n",
            |config| {
                config.wallpapers.play = None;
                config.wallpapers.show = Some(WallpaperId::from_text("hills"));
            },
            "[wallpapers]\n# presets = \"wallpapers\"\n# my note\nshow = \"hills\"\n",
        ),
        (
            "[camera_sleep]\nenabled = true\n\n# In the office\n[camera_sleep.active_hours]\n\
             start = \"08:00\" # early\nend = \"17:00\"\n",
            |config| config.camera_sleep.active_hours = None,
            "# In the office\n# early\n[camera_sleep]\nenabled = true\n",
        ),
        (
            "[camera_sleep]\nenabled = true\n# In the office\nactive_hours = {} # local time\n",
            |config| config.camera_sleep.active_hours = None,
            "[camera_sleep]\nenabled = true\n# In the office\n# local time\n",
        ),
        (
            "[wallpapers]\nfavorites = [\n  # home\n  \"hills\", # sea\n  \"plain\",\n]\n",
            |config| {
                config.wallpapers.favorites.remove(0);
            },
            "[wallpapers]\nfavorites = [\n  # home\n # sea\n  \"plain\",\n]\n",
        ),
    ];
    for (text, change, expected) in edits {
        assert_eq!(save(text, change), expected);
    }
}

#[test]
fn editing_an_inline_slideshow_keeps_comments_inside_its_items() {
    let text = "[wallpapers]\nslideshows = [{ name = 'Night', items = [\n  'hills', # hill\n  'plain',\n] }]\n";
    let saved = save(text, |config| {
        config.wallpapers.slideshows[0].name = "Day".into()
    });
    assert_eq!(saved, text.replace("'Night'", "\"Day\""));
    let saved = save(text, |config| config.wallpapers.slideshows.clear());
    assert!(saved.contains("# hill"), "{saved}");
}

#[test]
fn a_removed_key_leaves_the_commented_settings_above_it() {
    let hint = "# presets = \"wallpapers\"\n";
    let above = format!("[wallpapers]\n{hint}play = \"all\"\n");
    let below = format!("[wallpapers]\ninterval_minutes = 5\n{hint}play = \"all\"\n");
    let show = |config: &mut StatusConfig| {
        config.wallpapers.play = None;
        config.wallpapers.show = Some(WallpaperId::from_text("yolanda-kokomi"));
    };
    let show_line = "show = \"yolanda-kokomi\"\n";
    assert_eq!(
        save(&above, show),
        format!("[wallpapers]\n{hint}{show_line}")
    );
    let stop = |config: &mut StatusConfig| config.wallpapers.play = None;
    assert_eq!(save(&above, stop), format!("{hint}[wallpapers]\n"));
    let kept = format!("[wallpapers]\ninterval_minutes = 5\n{hint}");
    assert_eq!(save(&below, stop), kept);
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
fn a_save_that_does_not_work_leaves_the_file_alone() {
    let folder = tempfile::tempdir().unwrap();
    let no_slideshows = |config: &mut StatusConfig| {
        config.wallpapers.slideshows.clear();
        Ok(())
    };
    type Change = fn(&mut StatusConfig) -> anyhow::Result<()>;
    for (text, change, expected) in [
        (
            "[power]\nkeep_awake = maybe\n",
            keep_awake as Change,
            "config.toml:2:",
        ),
        ("[power]\nawake = true\n", keep_awake, "config.toml:2:"),
        (FULL, no_slideshows, "wallpapers.play"),
    ] {
        let (path, mut file) = write_config(folder.path(), text);
        let error = format!("{:#}", file.change_status_config(&change).unwrap_err());
        assert!(error.contains(expected), "{error}");
        assert_eq!(fs::read_to_string(&path).unwrap(), text);
    }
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
fn the_notice_names_the_first_mistake_or_the_missing_file() {
    let folder = tempfile::tempdir().unwrap();
    let wrong = "[power]\nkeep_awake = 'hunter2'\n";
    let two = format!("{wrong}[window]\nscreen = 1\n");
    let detail = "Line 2, power.keep_awake: invalid type: string, expected true or false";
    for (text, title, detail) in [
        (Some(wrong), "Mistake in the configuration file", detail),
        (Some(&two), "2 mistakes in the configuration file", detail),
        (
            None,
            "The configuration file is missing",
            "The dashboard keeps the last settings.",
        ),
    ] {
        let (path, mut file) = write_config(folder.path(), text.unwrap_or_default());
        if text.is_none() {
            fs::remove_file(path).unwrap();
        }
        let notice = ConfigNotice::from_error(&file.load_status_config().unwrap_err());
        assert_eq!((&*notice.title, &*notice.detail), (title, detail));
    }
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
    let text = "[[wallpapers.images]]\nid = 'lake'\npath = 'images/lake.jpg'\n";
    let (path, mut file) = write_config(folder.path(), text);
    let lake = file
        .load_status_config()
        .unwrap()
        .wallpapers
        .images
        .remove(0);
    assert_eq!(lake.path, folder.path().join("images/lake.jpg"));

    // Settings knows the full paths. The file keeps short ones in its folder.
    let elsewhere = folder.path().with_extension("jpg");
    file.change_status_config(&|config| {
        let images = &mut config.wallpapers.images;
        images[0] = lake.clone();
        images.push(ImportedWallpaper {
            id: ImageId::new("b"),
            path: elsewhere.clone(),
            ..lake.clone()
        });
        Ok(())
    })
    .unwrap();
    let images = parse(&fs::read_to_string(&path).unwrap()).wallpapers.images;
    let paths = images.iter().map(|image| image.path.as_path());
    assert!(paths.eq([Path::new("images/lake.jpg"), &elsewhere]));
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
