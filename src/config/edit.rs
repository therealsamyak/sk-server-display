//! Writes changed settings into the text of a configuration. It replaces only
//! the text of those settings, so comments, order and line endings stay.

use std::ops::Range;

use anyhow::{Context as _, ensure};
use serde::Serialize as _;
use toml::{Table as Settings, Value as Setting};
use toml_edit::{Array, ArrayOfTables, Document, Item, Table, Value, ser::ValueSerializer};

use super::{StatusConfig, check::parse_status_config};

/// Settings that the app writes in one line, not as a table with a header.
const INLINE_TABLE: &str = "active_hours";

/// The text of a new file with every setting that differs from its default.
pub(crate) fn status_config_text(config: &StatusConfig) -> anyhow::Result<String> {
    edit_status_config("", &StatusConfig::default(), config)
}

/// Changes `text`, which holds the `old` settings, so that it holds the `new` ones.
pub(super) fn edit_status_config(
    text: &str,
    old: &StatusConfig,
    new: &StatusConfig,
) -> anyhow::Result<String> {
    if old == new {
        return Ok(text.to_owned());
    }
    let settings =
        |config| Settings::try_from(config).context("cannot write these settings as TOML");
    // The places in the text count from the first letter, and a line ends with \n.
    let without_mark = text.trim_start_matches('\u{feff}');
    let mark = &text[..text.len() - without_mark.len()];
    let mut lines = without_mark.replace("\r\n", "\n");
    if !lines.is_empty() && !lines.ends_with('\n') {
        lines.push('\n');
    }
    let document = Document::parse(lines.as_str()).context("cannot edit the configuration")?;
    let mut edit = TextEdit {
        text: &lines,
        replaced: Vec::new(),
        new_tables: String::new(),
    };
    edit.change_table("", document.as_table(), &settings(old)?, &settings(new)?)?;
    let mut edited = edit.finish();
    if text.contains("\r\n") {
        edited = edited.replace('\n', "\r\n");
    }
    edited.insert_str(0, mark);
    let written = parse_status_config(&edited).map_err(|problems| {
        let problems: Vec<_> = problems.iter().map(ToString::to_string).collect();
        anyhow::anyhow!("{}", problems.join("\n"))
    })?;
    ensure!(written == *new, "the edited configuration has other values");
    Ok(edited)
}

struct TextEdit<'a> {
    /// Empty, or complete lines.
    text: &'a str,
    replaced: Vec<(Range<usize>, String)>,
    /// They go to the end of the file. Above a comment at the end, a commented
    /// key of the table before them would change its table.
    new_tables: String,
}

impl TextEdit<'_> {
    fn finish(mut self) -> String {
        self.replaced
            .sort_by_key(|(place, _)| (place.start, place.end));
        let mut edited = self.text.to_owned();
        for (place, new) in self.replaced.into_iter().rev() {
            edited.replace_range(place, &new);
        }
        if edited.is_empty() {
            return self.new_tables.trim_start().to_owned();
        }
        edited + &self.new_tables
    }

    fn change_table(
        &mut self,
        path: &str,
        table: &Table,
        old: &Settings,
        new: &Settings,
    ) -> anyhow::Result<()> {
        let mut new_keys = Vec::new();
        for (key, value) in changed_settings(old, new) {
            let path = join_path(path, key);
            match (table.get(key), old.get(key), value) {
                (Some(Item::Value(item)), old, new) => {
                    let place = item.span().context("the setting has no place")?;
                    let mut item: Value = self.text[place.clone()].parse()?;
                    change_value(&mut item, old, new);
                    self.replaced.push((place, item.to_string()));
                }
                (Some(Item::Table(table)), Some(Setting::Table(old)), Setting::Table(new)) => {
                    self.change_table(&path, table, old, new)?;
                }
                (
                    Some(Item::ArrayOfTables(tables)),
                    Some(Setting::Array(old)),
                    Setting::Array(new),
                ) => self.change_array_of_tables(&path, tables, old, new)?,
                (_, old, new) if has_header(key, new) => {
                    self.new_tables += &new_tables(&path, old, new);
                }
                (_, _, new) => new_keys.push(format!("{key} = {}\n", plain_value(new))),
            }
        }
        for key in old.keys().filter(|key| !new.contains_key(*key)) {
            self.remove_key(table, key);
        }
        self.insert_keys(path, table, &new_keys);
        Ok(())
    }

    /// Adds lines below the last key of the table.
    fn insert_keys(&mut self, path: &str, table: &Table, lines: &[String]) {
        if lines.is_empty() {
            return;
        }
        let (place, line_start) = if let Some(key) = last_key(table) {
            // The indentation, or the first part of a dotted key.
            let line_start = &self.text[self.line_start(key.start)..key.start];
            (self.line_end(key.end), line_start)
        } else if path.is_empty() {
            (0, "")
        } else if table.is_implicit() {
            self.new_tables += &format!("\n[{path}]\n{}", lines.concat());
            return;
        } else {
            let header = table.span().unwrap_or_default();
            (self.line_end(header.end), "")
        };
        let lines = lines.iter().map(|line| format!("{line_start}{line}"));
        self.replaced.push((place..place, lines.collect()));
    }

    fn change_array_of_tables(
        &mut self,
        path: &str,
        tables: &ArrayOfTables,
        old: &[Setting],
        new: &[Setting],
    ) -> anyhow::Result<()> {
        let removed = removed_range(old, new);
        for table in tables.iter().skip(removed.start).take(removed.len()) {
            self.remove_table(table);
        }
        let kept = |index: &usize| !removed.contains(index);
        let mut old = (0..old.len())
            .filter(kept)
            .map(|index| (tables.get(index), &old[index]));
        for new in new {
            match (old.next(), new) {
                (Some((Some(table), Setting::Table(old))), Setting::Table(new)) => {
                    self.change_table(path, table, old, new)?;
                }
                (_, new) => {
                    let new = Setting::Array(vec![new.clone()]);
                    self.new_tables += &new_tables(path, None, &new);
                }
            }
        }
        Ok(())
    }

    fn remove_key(&mut self, table: &Table, key: &str) {
        let Some((key, item)) = table.get_key_value(key) else {
            return;
        };
        match item {
            Item::None => {}
            Item::Value(value) => {
                let end = value.span().unwrap_or_default().end;
                self.remove_line(key.span().unwrap_or_default().start..end);
            }
            Item::Table(table) => self.remove_table(table),
            Item::ArrayOfTables(tables) => {
                tables.iter().for_each(|table| self.remove_table(table));
            }
        }
    }

    fn remove_table(&mut self, table: &Table) {
        if !table.is_implicit() && !table.is_dotted() {
            self.remove_line(table.span().unwrap_or_default());
        }
        for (key, _) in table {
            self.remove_key(table, key);
        }
    }

    /// Removes the line of a key or header, but not the comment at its end.
    fn remove_line(&mut self, place: Range<usize>) {
        let line_end = self.line_end(place.end);
        let comment = self.text[place.end..line_end].find('#');
        let end = comment.map_or(line_end, |comment| place.end + comment);
        self.replaced
            .push((self.line_start(place.start)..end, String::new()));
    }

    fn line_start(&self, place: usize) -> usize {
        self.text[..place].rfind('\n').map_or(0, |end| end + 1)
    }

    fn line_end(&self, place: usize) -> usize {
        let line = self.text[place..].find('\n');
        line.map_or(self.text.len(), |end| place + end + 1)
    }
}

fn changed_settings<'a>(
    old: &'a Settings,
    new: &'a Settings,
) -> impl Iterator<Item = (&'a String, &'a Setting)> {
    new.iter()
        .filter(|(key, value)| old.get(*key) != Some(*value))
}

pub(super) fn join_path(table: &str, key: &str) -> String {
    if table.is_empty() {
        key.to_owned()
    } else {
        format!("{table}.{key}")
    }
}

/// From the start of the last key of a table to the end of its value. Tables
/// with their own header do not count.
fn last_key(table: &Table) -> Option<Range<usize>> {
    let places = table.iter().filter_map(|(key, item)| {
        let start = table.key(key)?.span()?.start;
        let end = match item {
            Item::Value(value) => value.span()?.end,
            Item::Table(table) if table.is_dotted() => last_key(table)?.end,
            Item::None | Item::Table(_) | Item::ArrayOfTables(_) => return None,
        };
        Some(start..end)
    });
    places.max_by_key(|place| place.end)
}

/// The old elements to take out where the lists begin to differ. The others
/// change in place, and new ones go to the end.
fn removed_range(old: &[Setting], new: &[Setting]) -> Range<usize> {
    let pairs = old.iter().zip(new);
    let start = pairs.take_while(|(old, new)| old == new).count();
    start..start + old.len().saturating_sub(new.len())
}

fn has_header(key: &str, value: &Setting) -> bool {
    match value.as_array() {
        Some(values) => values.iter().any(Setting::is_table),
        None => value.is_table() && key != INLINE_TABLE,
    }
}

/// The text of a table, or of each table in an array, with what differs from `old`.
fn new_tables(path: &str, old: Option<&Setting>, new: &Setting) -> String {
    let (header, tables) = match new.as_array() {
        Some(tables) => (format!("[[{path}]]"), tables.as_slice()),
        None => (format!("[{path}]"), std::slice::from_ref(new)),
    };
    let empty = Settings::new();
    let old = old.and_then(Setting::as_table).unwrap_or(&empty);
    let mut text = String::new();
    for table in tables.iter().filter_map(Setting::as_table) {
        text += &format!("\n{header}\n");
        let (below, keys): (Vec<_>, Vec<_>) =
            changed_settings(old, table).partition(|(key, value)| has_header(key, value));
        for (key, value) in keys {
            text += &format!("{key} = {}\n", plain_value(value));
        }
        for (key, value) in below {
            text += &new_tables(&join_path(path, key), old.get(key), value);
        }
    }
    text
}

fn plain_value(setting: &Setting) -> Value {
    setting
        .serialize(ValueSerializer::new())
        .expect("each setting is a TOML value")
}

fn change_value(value: &mut Value, old: Option<&Setting>, new: &Setting) {
    match (&mut *value, old, new) {
        (Value::InlineTable(table), Some(Setting::Table(old)), Setting::Table(new)) => {
            for (key, new) in changed_settings(old, new) {
                match table.get_mut(key) {
                    Some(value) => change_value(value, old.get(key), new),
                    None => drop(table.insert(key, plain_value(new))),
                }
            }
            for key in old.keys().filter(|key| !new.contains_key(*key)) {
                table.remove(key);
            }
        }
        (Value::Array(array), Some(Setting::Array(old)), Setting::Array(new)) => {
            change_array(array, old, new);
        }
        _ => {
            let decor = value.decor().clone();
            *value = plain_value(new);
            *value.decor_mut() = decor;
        }
    }
}

fn change_array(array: &mut Array, old: &[Setting], new: &[Setting]) {
    // The line break and indentation of an array with one value per line.
    let last = array.iter().last().and_then(|value| prefix_of(value));
    let line_start = last.and_then(|text| Some(text[text.rfind('\n')?..].to_owned()));
    let line_start = line_start.unwrap_or_default();

    let removed = removed_range(old, new);
    for _ in removed.clone() {
        remove_element(array, removed.start);
    }
    let kept = |index: &usize| !removed.contains(index);
    let mut old = (0..old.len()).filter(kept).map(|index| &old[index]);
    for (index, new) in new.iter().enumerate() {
        let old = old.next();
        match array.get_mut(index) {
            Some(_) if old == Some(new) => {}
            Some(value) => change_value(value, old, new),
            None => array.push_formatted(plain_value(new).decorated(line_start.as_str(), "")),
        }
    }
    if !array.to_string().contains(['\n', '#']) {
        array.fmt();
    }
}

/// Removes an element. Its comments go to the next one, or to the end.
fn remove_element(array: &mut Array, index: usize) {
    let removed = array.remove(index);
    let suffix = removed.decor().suffix().and_then(|text| text.as_str());
    let comments = [prefix_of(&removed), suffix].map(Option::unwrap_or_default);
    let comments = comments.concat();
    if !comments.contains('#') {
        return;
    }
    let next = match array.get(index) {
        Some(next) => prefix_of(next),
        None => array.trailing().as_str(),
    };
    let next = next.unwrap_or_default();
    let line_end = if next.contains('\n') { "" } else { "\n" };
    let text = format!("{}{line_end}{next}", comments.trim_end());
    match array.get_mut(index) {
        Some(next) => next.decor_mut().set_prefix(text),
        None => array.set_trailing(text),
    }
}

fn prefix_of(value: &Value) -> Option<&str> {
    value.decor().prefix()?.as_str()
}
