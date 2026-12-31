//! Writes changed settings into the text of a configuration. `toml_edit` keeps
//! the comments, order and spaces of all that this does not touch.

use std::ops::Range;

use anyhow::{Context as _, ensure};
use serde::Serialize as _;
use toml::{Table as Settings, Value as Setting};
use toml_edit::{
    Array, ArrayOfTables, DocumentMut, Item, Key, RawString, Table, TableLike, Value,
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
    let comments = edit.change_table(
        document.as_table_mut(),
        &settings(old)?,
        &settings(new)?,
        false,
    );
    document.set_trailing(comments + &edit.end_comments);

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
    ) -> String {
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
        old.keys()
            .filter(|key| !new.contains_key(*key))
            .map(|key| Self::remove_key(table, key, inline))
            .collect()
    }

    /// Moves comments to a neighboring value or returns them for the table header.
    fn remove_key(table: &mut dyn TableLike, key: &str, inline: bool) -> String {
        let Some((name, item)) = table.get_key_value(key) else {
            return String::new();
        };
        let comments = key_comments(name, item);
        let next = table
            .iter()
            .skip_while(|(name, _)| *name != key)
            .skip(1)
            .find(|(_, item)| item.is_value())
            .map(|(name, _)| name.to_owned());
        let was_value = table.remove(key).is_some_and(|item| item.is_value());
        if comments.is_empty() || !was_value || inline {
            return comments;
        }
        if let Some(mut next) = next.and_then(|name| table.key_mut(&name)) {
            let prefix = comments + raw_text(next.leaf_decor().prefix());
            next.leaf_decor_mut().set_prefix(prefix);
            return String::new();
        }
        let last = table.iter().filter(|(_, item)| item.is_value()).last();
        let Some((name, _)) = last else {
            return comments;
        };
        let name = name.to_owned();
        if let Some(Item::Value(last)) = table.get_mut(&name) {
            let suffix = raw_text(last.decor().suffix());
            let suffix = format!("{suffix}\n{}", comments.trim_end());
            last.decor_mut().set_suffix(suffix);
        }
        String::new()
    }

    fn change_item(&mut self, item: &mut Item, old: Option<&Setting>, new: &Setting) {
        match (item, old, new) {
            (Item::Table(table), Some(Setting::Table(old)), Setting::Table(new)) => {
                let comments = self.change_table(table, old, new, false);
                if table.is_implicit() || table.is_dotted() {
                    self.end_comments.insert_str(0, &comments);
                } else {
                    add_table_comments(table, &comments);
                }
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
            ) => {
                let comments = self.change_table(table, old, new, true);
                self.end_comments.insert_str(0, &comments);
            }
            (Item::ArrayOfTables(tables), Some(Setting::Array(old)), Setting::Array(new)) => {
                self.change_tables(tables, old, new);
            }
            (Item::Value(Value::Array(array)), Some(Setting::Array(old)), Setting::Array(new)) => {
                self.change_array(array, old, new);
            }
            (Item::Value(value), _, new) => replace_value(value, new),
            (item, _, new) => *item = Item::Value(plain_value(new)),
        }
    }

    fn change_tables(&mut self, tables: &mut ArrayOfTables, old: &[Setting], new: &[Setting]) {
        let (removed, kept) = split_removed(old, new);
        let above: String = (0..removed.len())
            .map(|_| table_comments(&tables.remove(removed.start)))
            .collect();
        if !above.is_empty() {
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
                (Some(table), Some(old)) => {
                    let comments = self.change_table(table, old, new, false);
                    add_table_comments(table, &comments);
                }
                _ => tables.push(self.new_table(None, new)),
            }
        }
    }

    fn change_array(&mut self, array: &mut Array, old: &[Setting], new: &[Setting]) {
        let (removed, kept) = split_removed(old, new);
        for _ in removed.clone() {
            remove_value(array, removed.start);
        }
        for (index, new) in new.iter().enumerate() {
            let old = kept.get(index);
            if old == Some(new) {
                continue;
            }
            let Some(value) = array.get_mut(index) else {
                push_value(array, plain_value(new));
                continue;
            };
            if let (Some(table), Some(old), Some(new)) = (
                value.as_inline_table_mut(),
                old.and_then(Setting::as_table),
                new.as_table(),
            ) {
                let comments = self.change_table(table, old, new, true);
                self.end_comments.insert_str(0, &comments);
            } else {
                replace_value(value, new);
            }
        }
        if !array.to_string().contains('\n') {
            array.fmt();
        }
    }

    /// A table at the end of the file with the settings that differ from `old`.
    fn new_table(&mut self, old: Option<&Setting>, new: &Settings) -> Table {
        let mut table = Table::new();
        self.place_at_end(&mut table);
        let empty = Settings::new();
        let old = old.and_then(Setting::as_table).unwrap_or(&empty);
        let comments = self.change_table(&mut table, old, new, false);
        add_table_comments(&mut table, &comments);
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

fn add_table_comments(table: &mut Table, comments: &str) {
    if !comments.is_empty() {
        let prefix = raw_text(table.decor().prefix());
        let prefix = format!("{prefix}{comments}");
        table.decor_mut().set_prefix(prefix);
    }
}

fn decor_comments(decor: &toml_edit::Decor) -> String {
    comment_lines([decor.prefix(), decor.suffix()])
}

fn comment_lines<'a>(parts: impl IntoIterator<Item = Option<&'a RawString>>) -> String {
    parts
        .into_iter()
        .flat_map(|text| raw_text(text).lines())
        .map(str::trim)
        .filter(|line| line.starts_with('#'))
        .map(|line| format!("{line}\n"))
        .collect()
}

fn table_comments(table: &Table) -> String {
    decor_comments(table.decor()) + &child_comments(table)
}

fn child_comments(table: &dyn TableLike) -> String {
    table
        .iter()
        .filter_map(|(name, item)| Some(key_comments(table.key(name)?, item)))
        .collect()
}

fn key_comments(key: &Key, item: &Item) -> String {
    let mut comments = decor_comments(key.leaf_decor());
    comments.push_str(&match item {
        Item::Value(value) => value_comments(value),
        Item::Table(table) => table_comments(table),
        Item::ArrayOfTables(tables) => tables.iter().map(table_comments).collect(),
        Item::None => String::new(),
    });
    comments
}

fn value_comments(value: &Value) -> String {
    decor_comments(value.decor()) + &value_child_comments(value)
}

fn value_child_comments(value: &Value) -> String {
    if let Some(array) = value.as_array() {
        let mut comments: String = array.iter().map(value_comments).collect();
        comments.push_str(&comment_lines([Some(array.trailing())]));
        comments
    } else if let Some(table) = value.as_inline_table() {
        child_comments(table)
    } else {
        String::new()
    }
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

fn replace_value(value: &mut Value, new: &Setting) {
    let decor = value.decor().clone();
    *value = plain_value(new);
    *value.decor_mut() = decor;
}

/// Removes a value, but none of its comments.
fn remove_value(array: &mut Array, index: usize) {
    let removed = array.remove(index);
    let nested = value_child_comments(&removed);
    let comments = [
        raw_text(removed.decor().prefix()),
        nested.as_str(),
        raw_text(removed.decor().suffix()),
    ]
    .into_iter()
    .filter(|text| text.contains('#'))
    .map(str::trim_end)
    .collect::<Vec<_>>()
    .join("\n");
    if comments.is_empty() {
        return;
    }
    let below = match array.get(index) {
        Some(next) => raw_text(next.decor().prefix()),
        None => raw_text(Some(array.trailing())),
    };
    // A comment ends at the line end, so the next text starts a new line.
    let line_end = if below.trim_start_matches([' ', '\t']).starts_with('\n') {
        ""
    } else {
        "\n"
    };
    let text = format!("{comments}{line_end}{below}");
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
