//! Reads configuration text and reports each problem with its line, column and key.

use std::{collections::HashSet, fmt, ops::Range};

use anyhow::ensure;
use serde::Deserialize as _;
use toml::{
    Spanned,
    de::{DeArray, DeTable, DeValue, Deserializer},
};

use super::{RaidConfig, StatusConfig, UsageSource, WallpapersConfig};
use crate::{
    metrics::agent_usage::{check_t3_servers, check_t3_time_zone},
    wallpaper::{PlaylistChoice, WallpaperId},
};

const MAX_IMAGE_ID_LENGTH: usize = 64;
const MAX_IMAGE_NAME_LENGTH: usize = 80;

/// One problem in the text of a configuration file.
#[derive(Debug, PartialEq)]
pub(crate) struct ConfigProblem {
    line: usize,
    column: usize,
    /// Path of the key, such as `host[0].url`. Empty for a syntax error.
    key: String,
    message: String,
}

impl ConfigProblem {
    fn new(text: &str, offset: usize, key: String, message: String) -> Self {
        let before = text[..offset].trim_start_matches('\u{feff}');
        let line = before.rsplit('\n').next().unwrap_or_default();
        Self {
            line: before.matches('\n').count() + 1,
            column: line.chars().count() + 1,
            key,
            message,
        }
    }

    /// Line, key and message, without the column.
    pub(super) fn short_text(&self) -> String {
        let separator = if self.key.is_empty() { "" } else { ", " };
        format!(
            "Line {}{separator}{}: {}",
            self.line, self.key, self.message
        )
    }
}

impl fmt::Display for ConfigProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let separator = if self.key.is_empty() { "" } else { ": " };
        write!(
            f,
            "{}:{}: {}{separator}{}",
            self.line, self.column, self.key, self.message
        )
    }
}

/// Reads and checks a configuration, or lists its problems from top to bottom.
pub(crate) fn parse_status_config(text: &str) -> Result<StatusConfig, Vec<ConfigProblem>> {
    let document = DeTable::parse(text).map_err(|error| {
        let offset = error.span().map_or(0, |span| span.start);
        let message = error.message().trim().replace('\n', ", ");
        vec![ConfigProblem::new(text, offset, String::new(), message)]
    })?;
    let mut places = Vec::new();
    list_places(document.get_ref(), "", &mut places);
    let mut checked = Checked {
        text,
        places,
        problems: Vec::new(),
    };
    let config = checked.read_tables(document);
    // The rules between keys need every key.
    if let Some(config) = &config {
        checked.check_rules(config);
    }
    let mut problems = checked.problems;
    problems.sort_by_key(|problem| (problem.line, problem.column));
    config.filter(|_| problems.is_empty()).ok_or(problems)
}

fn join_path(table: &str, key: &str) -> String {
    if table.is_empty() {
        key.to_owned()
    } else {
        format!("{table}.{key}")
    }
}

/// Path and place of each key, and of each table and value.
type Places = Vec<(String, Range<usize>)>;

fn list_places(table: &DeTable<'_>, path: &str, places: &mut Places) {
    for (key, value) in table {
        let path = join_path(path, key.get_ref());
        places.push((path.clone(), key.span()));
        list_value_places(value, &path, places);
    }
}

fn list_value_places(value: &Spanned<DeValue<'_>>, path: &str, places: &mut Places) {
    places.push((path.to_owned(), value.span()));
    if let Some(table) = value.get_ref().as_table() {
        list_places(table, path, places);
    }
    for (index, value) in value.get_ref().as_array().into_iter().flatten().enumerate() {
        list_value_places(value, &format!("{path}[{index}]"), places);
    }
}

/// Removes the key, or the element of an array, at this place. A list of tables
/// can have the place of its first table, so this looks at the elements first.
fn remove_place(table: &mut DeTable<'_>, place: &Range<usize>) -> bool {
    let mut values = table.iter_mut();
    if values.any(|(_, value)| remove_below(value, place)) {
        return true;
    }
    let old = std::mem::replace(table, DeTable::new());
    let count = old.len();
    let entries = old.into_iter();
    *table = entries
        .filter(|(key, value)| key.span() != *place && value.span() != *place)
        .collect();
    table.len() < count
}

fn remove_below(value: &mut Spanned<DeValue<'_>>, place: &Range<usize>) -> bool {
    match value.get_mut() {
        DeValue::Table(table) => remove_place(table, place),
        DeValue::Array(array) => {
            let old = std::mem::replace(array, DeArray::new());
            let count = old.len();
            *array = old
                .into_iter()
                .filter(|value| value.span() != *place)
                .collect();
            array.len() < count || array.iter_mut().any(|value| remove_below(value, place))
        }
        DeValue::String(_)
        | DeValue::Integer(_)
        | DeValue::Float(_)
        | DeValue::Boolean(_)
        | DeValue::Datetime(_) => false,
    }
}

struct Checked<'a> {
    text: &'a str,
    places: Places,
    problems: Vec<ConfigProblem>,
}

impl Checked<'_> {
    fn place_of(&self, key: &str) -> Option<Range<usize>> {
        let place = self.places.iter().find(|(path, _)| path == key);
        place.map(|(_, place)| place.clone())
    }

    fn add(&mut self, offset: usize, key: String, message: String) {
        let problem = ConfigProblem::new(self.text, offset, key, message);
        self.problems.push(problem);
    }

    /// Reads the keys into their types. After a bad key, this reads the rest
    /// without it, to find all bad keys at once.
    fn read_tables(&mut self, mut document: Spanned<DeTable<'_>>) -> Option<StatusConfig> {
        loop {
            let error = match StatusConfig::deserialize(Deserializer::from(document.clone())) {
                Ok(config) => return self.problems.is_empty().then_some(config),
                Err(error) => error,
            };
            let mut place = error.span().unwrap_or_default();
            let mut message = error.message();
            // A list with one table has the place of that table, which comes last.
            let mut places = self.places.iter().rev();
            let found = if let Some((start, problem)) = table_place(message) {
                message = problem;
                places.find(|(_, found)| found.start == start)
            } else {
                places.find(|(_, found)| *found == place)
            };
            let mut path = String::new();
            if let Some((found, found_place)) = found {
                path.clone_from(found);
                place = found_place.clone();
            }
            let mut bad = place.clone();
            if let Some(name) = named_key(message, "missing field `") {
                let key = join_path(&path, name.0);
                // A required key with a bad value is reported once, and then missing.
                if self.place_of(&key).is_none() {
                    self.add(place.start, key, "this key is required".into());
                }
            } else if let Some((name, problem)) = named_key(message, "key `") {
                let key = join_path(&path, name);
                bad = self.place_of(&key).unwrap_or(place);
                self.add(bad.start, key, problem.trim_start_matches(": ").into());
            } else {
                self.add(place.start, path, plain_message(message));
            }
            if !remove_place(document.get_mut(), &bad) {
                return None;
            }
        }
    }

    /// Adds a problem of a key that the text has, unless the rule is met.
    fn require(&mut self, is_met: bool, key: &str, message: impl Into<String>) {
        if !is_met {
            let place = self.place_of(key).unwrap_or_default();
            self.add(place.start, key.to_owned(), message.into());
        }
    }

    fn require_ok<T>(&mut self, result: anyhow::Result<T>, key: &str) {
        if let Err(error) = result {
            self.require(false, key, format!("{error:#}"));
        }
    }

    fn check_rules(&mut self, config: &StatusConfig) {
        for (index, host) in config.hosts.iter().flatten().enumerate() {
            let has_name = !host.name.trim().is_empty();
            self.require(has_name, &format!("host[{index}].name"), "enter a name");
        }
        if let Some(scrutiny) = &config.scrutiny {
            self.check_raid_arrays(&scrutiny.raid);
        }
        match &config.ai_usage.source {
            UsageSource::Local => {}
            UsageSource::T3(t3) => {
                self.require_ok(check_t3_time_zone(&t3.time_zone), "ai_usage.t3.time_zone");
                for (index, message) in check_t3_servers(t3) {
                    let index = index.map_or(String::new(), |index| format!("[{index}]"));
                    self.require(false, &format!("ai_usage.t3.servers{index}"), message);
                }
            }
            UsageSource::Proxy(proxy) => self.require_ok(proxy.endpoint(), "ai_usage.proxy.url"),
        }
        let hours = config.camera_sleep.active_hours;
        self.require(
            hours.is_none_or(|hours| hours.start != hours.end),
            "camera_sleep.active_hours",
            "start and end must be different times",
        );
        self.check_wallpapers(&config.wallpapers);
    }

    fn check_raid_arrays(&mut self, arrays: &[RaidConfig]) {
        let mut devices = HashSet::new();
        for (index, array) in arrays.iter().enumerate() {
            let path = format!("scrutiny.raid[{index}]");
            let level = array.level;
            self.require(
                matches!(level, 0 | 1 | 4 | 5 | 6 | 10),
                &format!("{path}.level"),
                format!("{level} is not allowed, use 0, 1, 4, 5, 6 or 10"),
            );
            let least = if level == 6 { 3 } else { 2 };
            let name = array.name.clone().unwrap_or(format!("RAID {level}"));
            self.require(
                array.devices.len() >= least,
                &format!("{path}.devices"),
                format!("{name} needs at least {least} devices"),
            );
            for (index, device) in array.devices.iter().enumerate() {
                self.require(
                    devices.insert(device),
                    &format!("{path}.devices[{index}]"),
                    format!("{device:?} is listed more than once in the RAID arrays"),
                );
            }
        }
    }

    fn check_wallpapers(&mut self, wallpapers: &WallpapersConfig) {
        for (index, image) in wallpapers.images.iter().enumerate() {
            let path = format!("wallpapers.images[{index}]");
            let earlier = &wallpapers.images[..index];
            let is_used = earlier.iter().any(|other| other.id == image.id);
            let problem = image_id_problem(image.id.text(), is_used);
            self.require_ok(problem, &format!("{path}.id"));
            let name = image.name.as_deref().map_or(Ok(()), check_image_name);
            self.require_ok(name, &format!("{path}.name"));
            let has_path = !image.path.as_os_str().is_empty();
            let problem = "enter the path of the image";
            self.require(has_path, &format!("{path}.path"), problem);
        }

        self.check_wallpaper_list("wallpapers.favorites", &wallpapers.favorites, wallpapers);
        for (index, list) in wallpapers.slideshows.iter().enumerate() {
            let path = format!("wallpapers.slideshows[{index}]");
            self.check_wallpaper_list(&format!("{path}.items"), &list.items, wallpapers);
            let earlier = wallpapers.slideshows[..index].iter();
            let earlier = earlier.map(|list| list.name.as_str());
            let problem = slideshow_name_problem(&list.name, earlier);
            let key = format!("{path}.name");
            self.require(problem.is_none(), &key, problem.unwrap_or_default());
        }

        if let Some(id) = wallpapers.show {
            self.require_known_wallpaper("wallpapers.show", id, wallpapers);
        }
        if let Some(PlaylistChoice::Custom(name)) = &wallpapers.play {
            self.require(
                wallpapers.slideshows.iter().any(|list| &list.name == name),
                "wallpapers.play",
                format!(
                    r#"{name:?} is not a slideshow, use "all", "favorites" or a slideshow name"#
                ),
            );
        }
        self.require(
            wallpapers.show.is_none() || wallpapers.play.is_none(),
            "wallpapers.play",
            "use only one of show and play",
        );
    }

    fn check_wallpaper_list(
        &mut self,
        path: &str,
        list: &[WallpaperId],
        wallpapers: &WallpapersConfig,
    ) {
        for (index, id) in list.iter().enumerate() {
            let key = format!("{path}[{index}]");
            if list[..index].contains(id) {
                let message = format!("{:?} is listed twice", id.wallpaper_key());
                self.require(false, &key, message);
            } else {
                self.require_known_wallpaper(&key, *id, wallpapers);
            }
        }
    }

    fn require_known_wallpaper(
        &mut self,
        key: &str,
        id: WallpaperId,
        wallpapers: &WallpapersConfig,
    ) {
        let is_known = match id {
            WallpaperId::Preset(_) => true,
            WallpaperId::Imported(id) => wallpapers.images.iter().any(|image| image.id == id),
        };
        let message = format!(
            "{:?} is not an id in [[wallpapers.images]] or a preset id from WALLPAPERS.md",
            id.wallpaper_key()
        );
        self.require(is_known, key, message);
    }
}

/// The start of the table that an error of `hosts` names, and the rest of the message.
fn table_place(message: &str) -> Option<(usize, &str)> {
    let (start, problem) = message.strip_prefix("at ")?.split_once(": ")?;
    Some((start.parse().ok()?, problem))
}

/// The key that an error names, and the rest of the message.
fn named_key<'a>(message: &'a str, start: &str) -> Option<(&'a str, &'a str)> {
    message.strip_prefix(start)?.split_once('`')
}

/// Serde's message in the words of the documentation. It leaves out a value of
/// the wrong type, because that can be a pasted token or a URL with a password.
fn plain_message(message: &str) -> String {
    let wrong_value =
        message.starts_with("invalid type: ") || message.starts_with("invalid value: string");
    if wrong_value && let Some((found, expected)) = message.rsplit_once(", expected ") {
        let found = found.split(['`', '"']).next().unwrap_or_default();
        let expected = match expected {
            "a boolean" => "true or false",
            table if table.starts_with("struct ") => "a table",
            other => other,
        };
        return format!("{}, expected {expected}", found.trim_end());
    }
    if let Some(variant) = message.strip_prefix("unknown variant ") {
        return variant.replacen(", expected ", " is not allowed, use ", 1);
    }
    let message = message.replacen("unknown field", "unknown key", 1);
    message.trim().replace('\n', ", ")
}

fn image_id_problem(id: &str, is_used: bool) -> anyhow::Result<()> {
    ensure!(
        !id.is_empty() && id.trim() == id && id.chars().count() <= MAX_IMAGE_ID_LENGTH,
        "use 1 to {MAX_IMAGE_ID_LENGTH} characters, without spaces at the ends"
    );
    ensure!(
        !is_reserved_image_id(id),
        "{id:?} is a name of the app, choose another id"
    );
    ensure!(!is_used, "{id:?} is used more than once");
    Ok(())
}

/// Preset IDs and the words with a meaning of their own cannot name an image.
pub(crate) fn is_reserved_image_id(id: &str) -> bool {
    matches!(id, "all" | "favorites")
        || matches!(WallpaperId::from_text(id), WallpaperId::Preset(_))
}

pub(crate) fn check_image_name(name: &str) -> anyhow::Result<()> {
    ensure!(
        !name.trim().is_empty() && name.chars().count() <= MAX_IMAGE_NAME_LENGTH,
        "use 1 to {MAX_IMAGE_NAME_LENGTH} characters"
    );
    Ok(())
}

/// Why a slideshow cannot have this name next to the `others`.
pub(crate) fn slideshow_name_problem<'a>(
    name: &str,
    others: impl Iterator<Item = &'a str>,
) -> Option<&'static str> {
    let normalized = name.trim().to_lowercase();
    let mut taken = others.chain(["all", "favorites"]);
    if normalized.is_empty() {
        Some("Enter a slideshow name.")
    } else if taken.any(|other| other.trim().to_lowercase() == normalized) {
        Some("A slideshow already uses this name.")
    } else {
        None
    }
}
