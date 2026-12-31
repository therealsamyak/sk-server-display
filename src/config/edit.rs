//! Writes changed settings into the text of a configuration. `toml_edit` keeps
//! the comments, order and spaces of all that this does not touch.

use std::ops::Range;

use anyhow::{Context as _, ensure};
use serde::Serialize as _;
use toml::{Table as Settings, Value as Setting};
use toml_edit::{
    Array, ArrayOfTables, DocumentMut, Item, RawString, Table, TableLike, Value,
    ser::ValueSerializer,
};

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
    let lines = text.trim_start_matches('\u{feff}').replace("\r\n", "\n");
    let mut document: DocumentMut = lines.parse().context("cannot edit the configuration")?;
    let mut edit = Edit {
        end_comments: raw_text(Some(document.trailing())).to_owned(),
        next_position: isize::MAX / 2,
    };
    edit.change_table(
        document.as_table_mut(),
        &settings(old)?,
        &settings(new)?,
        false,
    );
    document.set_trailing(edit.end_comments);

    let mut edited = document.to_string();
    if text.contains("\r\n") {
        edited = edited.replace('\n', "\r\n");
    }
    if text.starts_with('\u{feff}') {
        edited.insert(0, '\u{feff}');
    }
    let written = parse_status_config(&edited).map_err(|problems| {
        let problems: Vec<_> = problems.iter().map(ToString::to_string).collect();
        anyhow::anyhow!("{}", problems.join("\n"))
    })?;
    ensure!(written == *new, "the edited configuration has other values");
    Ok(edited)
}

struct Edit {
    /// Comments at the end of the file. They go above the first new table, so
    /// that a commented key stays with the table before it.
    end_comments: String,
    /// Higher than each position in the file, so new tables go to its end.
    next_position: isize,
}

impl Edit {
    /// An `inline` table is in one line, and so are the tables in it.
    fn change_table(
        &mut self,
        table: &mut dyn TableLike,
        old: &Settings,
        new: &Settings,
        inline: bool,
    ) {
        let changed = new.iter().filter(|(key, new)| old.get(*key) != Some(*new));
        for (key, new) in changed {
            let old = old.get(key);
            if let Some(item) = table.get_mut(key) {
                self.change_item(item, old, new);
                continue;
            }
            let item = if inline {
                Item::Value(plain_value(new))
            } else if let Setting::Table(new) = new
                && key != INLINE_TABLE
            {
                Item::Table(self.new_table(old, new))
            } else if let Setting::Array(new) = new
                && new.iter().any(Setting::is_table)
            {
                let tables = new.iter().filter_map(Setting::as_table);
                Item::ArrayOfTables(tables.map(|new| self.new_table(None, new)).collect())
            } else {
                Item::Value(plain_value(new))
            };
            table.insert(key, item);
        }
        // New keys come first, because one of them can take the comments of a removed key.
        for key in old.keys().filter(|key| !new.contains_key(*key)) {
            self.remove_key(table, key);
        }
    }

    /// Removes a key. The comments above a value go to the next one or below the
    /// last one, because they can be commented settings of the same table.
    fn remove_key(&mut self, table: &mut dyn TableLike, key: &str) {
        let above = table.key(key).and_then(|key| key.leaf_decor().prefix());
        let above = raw_text(above).to_owned();
        let is_value = |(key, item): (&str, &Item)| item.is_value().then(|| key.to_owned());
        let next = table.iter().skip_while(|(other, _)| *other != key).skip(1);
        let next = next.filter_map(is_value).next();
        match table.remove(key) {
            Some(Item::Table(table)) => {
                self.end_comments.insert_str(0, &comments_to_keep(&table));
            }
            Some(Item::Value(_)) if above.contains('#') => {
                let last = table.iter().filter_map(is_value).last();
                if let Some(mut next) = next.and_then(|next| table.key_mut(&next)) {
                    let prefix = above + raw_text(next.leaf_decor().prefix());
                    next.leaf_decor_mut().set_prefix(prefix);
                } else if let Some(Item::Value(last)) = last.and_then(|key| table.get_mut(&key)) {
                    let suffix = raw_text(last.decor().suffix());
                    let suffix = format!("{suffix}\n{}", above.trim_end());
                    last.decor_mut().set_suffix(suffix);
                } else {
                    self.end_comments.insert_str(0, &above);
                }
            }
            Some(Item::Value(_) | Item::ArrayOfTables(_) | Item::None) | None => {}
        }
    }

    fn change_item(&mut self, item: &mut Item, old: Option<&Setting>, new: &Setting) {
        match (item, old, new) {
            (Item::Table(table), Some(Setting::Table(old)), Setting::Table(new)) => {
                self.change_table(table, old, new, false);
                let has_values = table.iter().any(|(_, item)| item.is_value());
                if table.is_implicit() && !table.is_dotted() && has_values {
                    // Only a table below it had a header until now.
                    table.set_implicit(false);
                    self.place_at_end(table);
                }
            }
            (
                Item::Value(Value::InlineTable(table)),
                Some(Setting::Table(old)),
                Setting::Table(new),
            ) => self.change_table(table, old, new, true),
            (Item::ArrayOfTables(tables), Some(Setting::Array(old)), Setting::Array(new)) => {
                self.change_tables(tables, old, new);
            }
            (Item::Value(Value::Array(array)), Some(Setting::Array(old)), Setting::Array(new)) => {
                change_array(array, old, new);
            }
            (Item::Value(value), _, new) => replace_value(value, new),
            (item, _, new) => *item = Item::Value(plain_value(new)),
        }
    }

    fn change_tables(&mut self, tables: &mut ArrayOfTables, old: &[Setting], new: &[Setting]) {
        let (removed, kept) = split_removed(old, new);
        for _ in removed.clone() {
            let above = comments_to_keep(&tables.remove(removed.start));
            if let Some(next) = tables.get_mut(removed.start) {
                let prefix = above + raw_text(next.decor().prefix());
                next.decor_mut().set_prefix(prefix);
            } else {
                self.end_comments.insert_str(0, &above);
            }
        }
        for (index, new) in new.iter().enumerate() {
            let old = kept.get(index).and_then(Setting::as_table);
            let Some(new) = new.as_table() else { continue };
            match (tables.get_mut(index), old) {
                (Some(table), Some(old)) => self.change_table(table, old, new, false),
                _ => tables.push(self.new_table(None, new)),
            }
        }
    }

    /// A table at the end of the file with the settings that differ from `old`.
    fn new_table(&mut self, old: Option<&Setting>, new: &Settings) -> Table {
        let mut table = Table::new();
        self.place_at_end(&mut table);
        let empty = Settings::new();
        let old = old.and_then(Setting::as_table).unwrap_or(&empty);
        self.change_table(&mut table, old, new, false);
        table
    }

    fn place_at_end(&mut self, table: &mut Table) {
        table.set_position(Some(self.next_position));
        self.next_position += 1;
        let comments = std::mem::take(&mut self.end_comments);
        if comments.contains('#') {
            let prefix = format!("{}\n\n", comments.trim_end());
            table.decor_mut().set_prefix(prefix);
        }
    }
}

/// The comments above a removed table, without the one directly above it.
fn comments_to_keep(table: &Table) -> String {
    let above = raw_text(table.decor().prefix()).rsplit_once("\n\n");
    above.map_or(String::new(), |(comments, _)| format!("{comments}\n"))
}

/// The old elements to take out, where the lists begin to differ, and the rest.
/// The rest changes in place, and new elements go to the end.
fn split_removed(old: &[Setting], new: &[Setting]) -> (Range<usize>, Vec<Setting>) {
    let pairs = old.iter().zip(new);
    let start = pairs.take_while(|(old, new)| old == new).count();
    let removed = start..start + old.len().saturating_sub(new.len());
    let kept = [&old[..start], &old[removed.end..]].concat();
    (removed, kept)
}

fn change_array(array: &mut Array, old: &[Setting], new: &[Setting]) {
    let (removed, kept) = split_removed(old, new);
    for _ in removed.clone() {
        remove_value(array, removed.start);
    }
    for (index, new) in new.iter().enumerate() {
        match array.get_mut(index) {
            Some(_) if kept.get(index) == Some(new) => {}
            Some(value) => replace_value(value, new),
            None => push_value(array, plain_value(new)),
        }
    }
    if !array.to_string().contains('\n') {
        array.fmt();
    }
}

fn replace_value(value: &mut Value, new: &Setting) {
    let decor = value.decor().clone();
    *value = plain_value(new);
    *value.decor_mut() = decor;
}

/// Removes a value with the comment above it. A comment in the line before it
/// belongs to the value there.
fn remove_value(array: &mut Array, index: usize) {
    let removed = array.remove(index);
    let comment = raw_text(removed.decor().prefix()).split('\n').next();
    let below = match array.get(index) {
        Some(next) => raw_text(next.decor().prefix()),
        None => raw_text(Some(array.trailing())),
    };
    let below = below.find('\n').map_or("", |line_end| &below[line_end..]);
    let text = format!("{}{below}", comment.unwrap_or_default().trim_end());
    match array.get_mut(index) {
        Some(next) => next.decor_mut().set_prefix(text),
        None => array.set_trailing(text),
    }
}

/// Adds a value below the last one and its comment, with the same indentation.
fn push_value(array: &mut Array, value: Value) {
    let trailing = raw_text(Some(array.trailing())).to_owned();
    let (comments, line_end) = trailing.split_at(trailing.trim_end().len());
    let last = array
        .iter()
        .last()
        .map(|value| raw_text(value.decor().prefix()));
    let line_start = match last.and_then(|text| Some(&text[text.rfind('\n')?..])) {
        Some(line_start) => line_start,
        None if trailing.contains('\n') => "\n",
        None => " ",
    };
    let value = value.decorated(format!("{comments}{line_start}"), "");
    array.push_formatted(value);
    array.set_trailing(line_end);
}

fn plain_value(setting: &Setting) -> Value {
    setting
        .serialize(ValueSerializer::new())
        .expect("each setting is a TOML value")
}

fn raw_text(text: Option<&RawString>) -> &str {
    text.and_then(RawString::as_str).unwrap_or_default()
}
