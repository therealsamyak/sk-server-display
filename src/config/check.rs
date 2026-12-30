//! Reads configuration text and reports each problem with its line, column and key.

use std::{collections::HashSet, fmt, ops::Range};

use anyhow::{Context as _, ensure};
use serde::Deserialize as _;
use toml_edit::{Document, DocumentMut, Item, Table, TableLike, Value, de::Deserializer};
use ureq::http::Uri;

use super::{HostConfig, HostSource, RaidConfig, StatusConfig, WallpapersConfig};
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
        let before = text.get(..offset).unwrap_or(text);
        let line_start = before.rfind('\n').map_or(0, |newline| newline + 1);
        Self {
            line: before.matches('\n').count() + 1,
            column: before[line_start..]
                .trim_start_matches('\u{feff}')
                .chars()
                .count()
                + 1,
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
        write!(f, "{}:{}: ", self.line, self.column)?;
        if !self.key.is_empty() {
            write!(f, "{}: ", self.key)?;
        }
        f.write_str(&self.message)
    }
}

/// Reads and checks a configuration, or lists its problems from top to bottom.
pub(crate) fn parse_status_config(text: &str) -> Result<StatusConfig, Vec<ConfigProblem>> {
    read_and_check(text).map_err(|mut problems| {
        problems.sort_by_key(|problem| (problem.line, problem.column));
        problems
    })
}

/// The checks between keys run only when every key can be read.
fn read_and_check(text: &str) -> Result<StatusConfig, Vec<ConfigProblem>> {
    let document = Document::parse(text).map_err(|error| {
        let offset = error.span().map_or(0, |span| span.start);
        let message = error.message().trim().replace('\n', ", ");
        vec![ConfigProblem::new(text, offset, String::new(), message)]
    })?;
    let config = read_tables(text, document.as_table())?;
    let problems: Vec<_> = check_status_config(&config)
        .into_iter()
        .map(|(key, message)| {
            let offset = key_offset(document.as_table(), &key);
            ConfigProblem::new(text, offset, key, message)
        })
        .collect();
    if problems.is_empty() {
        Ok(config)
    } else {
        Err(problems)
    }
}

/// Reads the keys into their types. After a bad key, this reads the rest
/// without it, to find all bad keys at once.
fn read_tables(text: &str, original: &Table) -> Result<StatusConfig, Vec<ConfigProblem>> {
    let mut table = original.clone();
    let mut problems = Vec::new();
    loop {
        let document = DocumentMut::from(table.clone());
        let error = match StatusConfig::deserialize(Deserializer::from(document)) {
            Ok(config) if problems.is_empty() => return Ok(config),
            Ok(_) => return Err(problems),
            Err(error) => error,
        };
        let span = error.span().unwrap_or_default();
        let mut key = find_key(original, &span).unwrap_or_default();
        let missing = error
            .message()
            .strip_prefix("missing field `")
            .and_then(|rest| rest.split('`').next());
        if let Some(name) = missing {
            key = [key.as_str(), name]
                .into_iter()
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
                .join(".");
        }
        // A required key with a bad value is reported once, and then missing.
        if missing.is_none() || !has_key(original, &key) {
            let message = match missing {
                Some(_) => "this key is required".into(),
                None => plain_message(error.message()),
            };
            problems.push(ConfigProblem::new(text, span.start, key, message));
        }
        let removed = find_key(&table, &span).is_some_and(|key| remove_key(&mut table, &key));
        if !removed {
            return Err(problems);
        }
    }
}

/// Serde's message in the words of the documentation. It leaves out a value of
/// the wrong type, because that can be a pasted token or a URL with a password.
fn plain_message(message: &str) -> String {
    let wrong_value =
        message.starts_with("invalid type: ") || message.starts_with("invalid value: string");
    if wrong_value && let Some((found, expected)) = message.rsplit_once(", expected ") {
        let found = found
            .split(['`', '"'])
            .next()
            .unwrap_or_default()
            .trim_end();
        let expected = match expected {
            "a boolean" => "true or false",
            table if table.starts_with("struct ") => "a table",
            other => other,
        };
        return format!("{found}, expected {expected}");
    }
    if let Some((value, allowed)) = message
        .strip_prefix("unknown variant ")
        .and_then(|rest| rest.split_once(", expected "))
    {
        return format!("{value} is not allowed, use {allowed}");
    }
    message
        .replacen("unknown field", "unknown key", 1)
        .trim()
        .replace('\n', ", ")
}

/// Path of the key, value or table at this place in the text.
fn find_key(table: &dyn TableLike, span: &Range<usize>) -> Option<String> {
    table.iter().find_map(|(name, item)| {
        let key = table.get_key_value(name)?.0;
        // The place of a list with one table is the place of that table.
        let item_span = item.span().filter(|_| !item.is_array_of_tables());
        if key.span().as_ref() == Some(span) || item_span.as_ref() == Some(span) {
            return Some(name.to_owned());
        }
        let child = if let Some(tables) = item.as_array_of_tables() {
            tables.iter().enumerate().find_map(|(index, table)| {
                find_in_element(table, table.span(), span).map(|path| format!("[{index}]{path}"))
            })
        } else if let Some(array) = item.as_array() {
            array.iter().enumerate().find_map(|(index, value)| {
                let path = match value.as_inline_table() {
                    Some(table) => find_in_element(table, value.span(), span),
                    None => (value.span().as_ref() == Some(span)).then(String::new),
                }?;
                Some(format!("[{index}]{path}"))
            })
        } else {
            find_key(item.as_table_like()?, span).map(|path| format!(".{path}"))
        }?;
        Some(format!("{name}{child}"))
    })
}

fn find_in_element(
    table: &dyn TableLike,
    element: Option<Range<usize>>,
    span: &Range<usize>,
) -> Option<String> {
    if element.as_ref() == Some(span) {
        return Some(String::new());
    }
    find_key(table, span).map(|path| format!(".{path}"))
}

/// Splits `host[1]` into its name and index.
fn key_part(part: &str) -> (&str, Option<usize>) {
    match part.strip_suffix(']').and_then(|part| part.split_once('[')) {
        Some((name, index)) => (name, index.parse().ok()),
        None => (part, None),
    }
}

/// Place of the deepest part of a key path that the text has.
fn key_offset(root: &Table, path: &str) -> usize {
    let mut offset = 0;
    let mut table: &dyn TableLike = root;
    for part in path.split('.') {
        let (name, index) = key_part(part);
        let Some((key, item)) = table.get_key_value(name) else {
            break;
        };
        let mut span = key.span();
        let next: Option<&dyn TableLike> = match (item, index) {
            (Item::ArrayOfTables(tables), Some(index)) => {
                let element = tables.get(index);
                span = element.and_then(Table::span).or(span);
                element.map(|table| table as _)
            }
            (Item::Value(Value::Array(array)), Some(index)) => {
                let element = array.get(index);
                span = element.and_then(Value::span).or(span);
                element
                    .and_then(Value::as_inline_table)
                    .map(|table| table as _)
            }
            _ => item.as_table_like(),
        };
        offset = span.map_or(offset, |span| span.start);
        let Some(next) = next else { break };
        table = next;
    }
    offset
}

fn has_key(root: &Table, path: &str) -> bool {
    let mut table: &dyn TableLike = root;
    let mut parts = path.split('.').peekable();
    while let Some(part) = parts.next() {
        let (name, index) = key_part(part);
        let Some(item) = table.get(name) else {
            return false;
        };
        if parts.peek().is_none() {
            return true;
        }
        let next = match (item, index) {
            (Item::ArrayOfTables(tables), Some(index)) => tables.get(index).map(|table| table as _),
            (Item::Value(Value::Array(array)), Some(index)) => array
                .get(index)
                .and_then(Value::as_inline_table)
                .map(|table| table as _),
            _ => item.as_table_like(),
        };
        let Some(next) = next else { return false };
        table = next;
    }
    false
}

/// Removes a key or an array element. Returns `false` if there is none.
fn remove_key(table: &mut dyn TableLike, path: &str) -> bool {
    let (part, rest) = match path.split_once('.') {
        Some((part, rest)) => (part, Some(rest)),
        None => (path, None),
    };
    let (name, index) = key_part(part);
    let Some(item) = table.get_mut(name) else {
        return false;
    };
    match (item, index, rest) {
        (_, None, None) => table.remove(name).is_some(),
        (Item::ArrayOfTables(tables), Some(index), None) if index < tables.len() => {
            tables.remove(index);
            true
        }
        (Item::Value(Value::Array(array)), Some(index), None) if index < array.len() => {
            array.remove(index);
            true
        }
        (Item::ArrayOfTables(tables), Some(index), Some(rest)) => tables
            .get_mut(index)
            .is_some_and(|table| remove_key(table, rest)),
        (Item::Value(Value::Array(array)), Some(index), Some(rest)) => array
            .get_mut(index)
            .and_then(Value::as_inline_table_mut)
            .is_some_and(|table| remove_key(table, rest)),
        (item, None, Some(rest)) => item
            .as_table_like_mut()
            .is_some_and(|table| remove_key(table, rest)),
        _ => false,
    }
}

/// Key paths and messages of values that do not work, alone or together.
#[derive(Default)]
struct Problems(Vec<(String, String)>);

impl Problems {
    fn add(&mut self, key: impl Into<String>, message: impl Into<String>) {
        self.0.push((key.into(), message.into()));
    }

    fn check<T>(&mut self, key: impl Into<String>, result: anyhow::Result<T>) {
        if let Err(error) = result {
            self.add(key, format!("{error:#}"));
        }
    }
}

fn check_status_config(config: &StatusConfig) -> Vec<(String, String)> {
    let mut problems = Problems::default();
    for (index, host) in config.hosts.iter().flatten().enumerate() {
        check_host(host, &format!("host[{index}]"), &mut problems);
    }
    if let Some(kuma) = &config.uptime_kuma {
        problems.check("uptime_kuma.url", metrics_url(&kuma.url));
    }
    if let Some(scrutiny) = &config.scrutiny {
        problems.check("scrutiny.url", metrics_url(&scrutiny.url));
        if let Some(url) = &scrutiny.glances_url {
            problems.check("scrutiny.glances_url", metrics_url(url));
        }
        check_raid_arrays(&scrutiny.raid, &mut problems);
    }
    let usage = &config.ai_usage;
    if let Some(t3) = &usage.t3 {
        problems.check("ai_usage.t3.time_zone", check_t3_time_zone(&t3.time_zone));
        for (index, message) in check_t3_servers(t3) {
            let index = index.map_or(String::new(), |index| format!("[{index}]"));
            problems.add(format!("ai_usage.t3.servers{index}"), message);
        }
    }
    if let Some(proxy) = &usage.proxy {
        problems.check("ai_usage.proxy.url", proxy.endpoint());
        if usage.t3.is_some() {
            problems.add(
                "ai_usage.proxy",
                "use only one of [ai_usage.t3] and [ai_usage.proxy]",
            );
        }
    }
    if let Some(hours) = &config.camera_sleep.active_hours
        && hours.start == hours.end
    {
        problems.add(
            "camera_sleep.active_hours",
            "start and end must be different times",
        );
    }
    check_wallpapers(&config.wallpapers, &mut problems);
    problems.0
}

fn check_host(host: &HostConfig, path: &str, problems: &mut Problems) {
    if host.name.trim().is_empty() {
        problems.add(format!("{path}.name"), "enter a name");
    }
    let mut not_used = |key: &str, set: bool, sources: &str| {
        if set {
            problems.add(format!("{path}.{key}"), format!("only for {sources}"));
        }
    };
    let glances = r#"source = "glances""#;
    if host.source != HostSource::Glances {
        not_used("url", host.url.is_some(), glances);
        not_used("fallback_device", host.fallback_device.is_some(), glances);
    }
    if host.source != HostSource::Tailscale {
        not_used("device", host.device.is_some(), r#"source = "tailscale""#);
    }
    if host.source == HostSource::Tailscale {
        not_used(
            "show_btop",
            host.show_btop.is_some(),
            r#"source = "local" or "glances""#,
        );
    }
    match (host.source, &host.url, &host.device) {
        (HostSource::Glances, Some(url), _) => {
            problems.check(format!("{path}.url"), metrics_url(url));
        }
        (HostSource::Glances, None, _) => {
            problems.add(format!("{path}.url"), r#"source = "glances" needs a URL"#);
        }
        (HostSource::Tailscale, _, None) => problems.add(
            format!("{path}.device"),
            r#"source = "tailscale" needs a device name"#,
        ),
        _ => {}
    }
}

fn check_raid_arrays(arrays: &[RaidConfig], problems: &mut Problems) {
    let mut devices = HashSet::new();
    for (index, array) in arrays.iter().enumerate() {
        let path = format!("scrutiny.raid[{index}]");
        let level = array.level;
        let name = array.name.clone().unwrap_or(format!("RAID {level}"));
        if !matches!(level, 0 | 1 | 4 | 5 | 6 | 10) {
            problems.add(
                format!("{path}.level"),
                format!("{level} is not allowed, use 0, 1, 4, 5, 6 or 10"),
            );
        }
        let least = if level == 6 { 3 } else { 2 };
        if array.devices.len() < least {
            problems.add(
                format!("{path}.devices"),
                format!("{name} needs at least {least} devices"),
            );
        }
        for (index, device) in array.devices.iter().enumerate() {
            if !devices.insert(device) {
                problems.add(
                    format!("{path}.devices[{index}]"),
                    format!("{device:?} is listed more than once in the RAID arrays"),
                );
            }
        }
    }
}

fn check_wallpapers(wallpapers: &WallpapersConfig, problems: &mut Problems) {
    let mut ids = HashSet::new();
    for (index, image) in wallpapers.images.iter().enumerate() {
        let path = format!("wallpapers.images[{index}]");
        let id = image.id.text();
        if id.trim().is_empty() || id.trim() != id || id.chars().count() > MAX_IMAGE_ID_LENGTH {
            problems.add(
                format!("{path}.id"),
                format!("use 1 to {MAX_IMAGE_ID_LENGTH} characters, without spaces at the ends"),
            );
        } else if is_reserved_image_id(id) {
            problems.add(
                format!("{path}.id"),
                format!("{id:?} is a name of the app, choose another id"),
            );
        } else if !ids.insert(image.id) {
            problems.add(
                format!("{path}.id"),
                format!("{id:?} is used more than once"),
            );
        }
        if let Some(name) = &image.name {
            problems.check(format!("{path}.name"), check_image_name(name));
        }
        if image.path.as_os_str().is_empty() {
            problems.add(format!("{path}.path"), "enter the path of the image");
        }
    }

    let mut check_ids = |key: &str, list: &[WallpaperId]| {
        let mut seen = HashSet::new();
        for (index, id) in list.iter().enumerate() {
            let key = format!("{key}[{index}]");
            if !seen.insert(id) {
                problems.add(key, format!("{:?} is listed twice", id.wallpaper_key()));
            } else if !is_known_wallpaper(*id, wallpapers) {
                problems.add(key, unknown_wallpaper(*id));
            }
        }
    };
    check_ids("wallpapers.favorites", &wallpapers.favorites);
    for (index, list) in wallpapers.slideshows.iter().enumerate() {
        check_ids(
            &format!("wallpapers.slideshows[{index}].items"),
            &list.items,
        );
    }

    for (index, list) in wallpapers.slideshows.iter().enumerate() {
        let others = &wallpapers.slideshows[..index];
        if let Some(problem) =
            slideshow_name_problem(&list.name, others.iter().map(|list| list.name.as_str()))
        {
            problems.add(format!("wallpapers.slideshows[{index}].name"), problem);
        }
    }
    if let Some(id) = wallpapers.show
        && !is_known_wallpaper(id, wallpapers)
    {
        problems.add("wallpapers.show", unknown_wallpaper(id));
    }
    if let Some(PlaylistChoice::Custom(name)) = &wallpapers.play
        && !wallpapers.slideshows.iter().any(|list| &list.name == name)
    {
        problems.add(
            "wallpapers.play",
            format!(r#"{name:?} is not a slideshow, use "all", "favorites" or a slideshow name"#),
        );
    }
    if wallpapers.show.is_some() && wallpapers.play.is_some() {
        problems.add("wallpapers.play", "use only one of show and play");
    }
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
    mut others: impl Iterator<Item = &'a str>,
) -> Option<&'static str> {
    let normalized = name.trim().to_lowercase();
    if normalized.is_empty() {
        Some("Enter a slideshow name.")
    } else if matches!(normalized.as_str(), "all" | "favorites")
        || others.any(|other| other.trim().to_lowercase() == normalized)
    {
        Some("A slideshow already uses this name.")
    } else {
        None
    }
}

fn is_known_wallpaper(id: WallpaperId, wallpapers: &WallpapersConfig) -> bool {
    match id {
        WallpaperId::Preset(_) => true,
        WallpaperId::Imported(id) => wallpapers.images.iter().any(|image| image.id == id),
    }
}

fn unknown_wallpaper(id: WallpaperId) -> String {
    format!(
        "{:?} is not an id in [[wallpapers.images]] or a preset id from WALLPAPERS.md",
        id.wallpaper_key()
    )
}

/// Base URL of Glances, Uptime Kuma or Scrutiny, without a slash at the end.
pub(crate) fn metrics_url(value: &str) -> anyhow::Result<String> {
    let uri: Uri = value.parse().context("expected an HTTP or HTTPS URL")?;
    ensure!(
        matches!(uri.scheme_str(), Some("http" | "https"))
            && uri
                .authority()
                .is_some_and(|host| !host.as_str().contains('@'))
            && uri.query().is_none()
            && !value.contains('#'),
        "use an HTTP or HTTPS base URL without credentials, query, or fragment"
    );
    Ok(value.trim_end_matches('/').into())
}
