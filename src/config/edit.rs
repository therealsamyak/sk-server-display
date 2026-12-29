//! Writes changed settings into the text of a configuration. Comments, order
//! and all other keys stay as the user wrote them.

use anyhow::{Context as _, ensure};
use toml::Value as Setting;
use toml_edit::{Array, ArrayOfTables, DocumentMut, InlineTable, Item, Table, TableLike, Value};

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
        |config| toml::Table::try_from(config).context("cannot write these settings as TOML");
    let mut document: DocumentMut = text.parse().context("cannot edit the configuration")?;
    edit_table(
        document.as_table_mut(),
        &settings(old)?,
        &settings(new)?,
        false,
    );
    let mut edited = document.to_string();
    // `toml_edit` ends its own lines with \n.
    if text.contains("\r\n") && !text.replace("\r\n", "").contains('\n') {
        edited = edited.replace("\r\n", "\n").replace('\n', "\r\n");
    }
    if text.starts_with('\u{feff}') && !edited.starts_with('\u{feff}') {
        edited.insert(0, '\u{feff}');
    }
    let written = parse_status_config(&edited).map_err(|problems| {
        let problems: Vec<_> = problems.iter().map(ToString::to_string).collect();
        anyhow::anyhow!("{}", problems.join("\n"))
    })?;
    ensure!(written == *new, "the edited configuration has other values");
    Ok(edited)
}

fn edit_table(target: &mut dyn TableLike, old: &toml::Table, new: &toml::Table, inline: bool) {
    for key in old.keys().filter(|key| !new.contains_key(*key)) {
        if !inline {
            keep_comments(target, key);
        }
        target.remove(key);
    }
    for (key, value) in new {
        if old.get(key) == Some(value) {
            continue;
        }
        let empty = toml::Table::new();
        let old = old.get(key);
        match (target.get_mut(key), value) {
            (Some(item), Setting::Table(new)) if item.is_table_like() => {
                let inline = inline || item.is_inline_table();
                if let Some(table) = item.as_table_like_mut() {
                    let old = old.and_then(Setting::as_table).unwrap_or(&empty);
                    edit_table(table, old, new, inline);
                }
            }
            (Some(item), Setting::Array(new)) if item.is_array_of_tables() || item.is_array() => {
                let old = old
                    .and_then(Setting::as_array)
                    .map_or(&[][..], Vec::as_slice);
                edit_array(item, old, new);
            }
            (Some(item), value) => {
                let mut value = plain_value(value);
                if let Some(old) = item.as_value() {
                    *value.decor_mut() = old.decor().clone();
                }
                *item = Item::Value(value);
            }
            (None, Setting::Table(new)) if !inline && key != INLINE_TABLE => {
                let old = old.and_then(Setting::as_table).unwrap_or(&empty);
                target.insert(key, Item::Table(new_table(old, new)));
            }
            (None, Setting::Array(new)) if !inline && new.iter().any(Setting::is_table) => {
                let mut tables = ArrayOfTables::new();
                for table in new.iter().filter_map(Setting::as_table) {
                    tables.push(new_table(&empty, table));
                }
                target.insert(key, Item::ArrayOfTables(tables));
            }
            (None, value) => {
                target.insert(key, Item::Value(plain_value(value)));
            }
        }
    }
}

/// A table with only the keys that differ from `old`.
fn new_table(old: &toml::Table, new: &toml::Table) -> Table {
    let mut table = Table::new();
    edit_table(&mut table, old, new, false);
    table
}

fn plain_value(value: &Setting) -> Value {
    match value {
        Setting::String(text) => text.as_str().into(),
        Setting::Integer(number) => (*number).into(),
        Setting::Float(number) => (*number).into(),
        Setting::Boolean(on) => (*on).into(),
        Setting::Datetime(time) => time.to_string().into(),
        Setting::Array(values) => Value::Array(values.iter().map(plain_value).collect()),
        Setting::Table(table) => Value::InlineTable(
            table
                .iter()
                .map(|(key, value)| (key.as_str(), plain_value(value)))
                .collect::<InlineTable>(),
        ),
    }
}

fn edit_array(item: &mut Item, old: &[Setting], new: &[Setting]) {
    if let Some(tables) = item.as_array_of_tables_mut() {
        while tables.len() > new.len() {
            tables.remove(tables.len() - 1);
        }
        let empty = toml::Table::new();
        for (index, new) in new.iter().enumerate() {
            let Some(new) = new.as_table() else { continue };
            let old = old.get(index).and_then(Setting::as_table).unwrap_or(&empty);
            match tables.get_mut(index) {
                Some(table) => edit_table(table, old, new, false),
                None => tables.push(new_table(&empty, new)),
            }
        }
    } else if let Some(array) = item.as_array_mut() {
        edit_plain_array(array, old, new);
    }
}

/// Replaces the part of an array that changed. The values before and after it
/// keep their text.
fn edit_plain_array(array: &mut Array, old: &[Setting], new: &[Setting]) {
    let same = |(old, new): &(&Setting, &Setting)| old == new;
    let start = old.iter().zip(new).take_while(same).count();
    let end = old[start..]
        .iter()
        .rev()
        .zip(new[start..].iter().rev())
        .take_while(same)
        .count();
    let (removed, added) = (&old[start..old.len() - end], &new[start..new.len() - end]);
    let changed_in_place = removed.len() == added.len();
    if changed_in_place {
        for (index, (old, new)) in removed.iter().zip(added).enumerate() {
            let Some(value) = array.get_mut(start + index) else {
                continue;
            };
            if let (Some(table), Some(old), Some(new)) =
                (value.as_inline_table_mut(), old.as_table(), new.as_table())
            {
                edit_table(table, old, new, true);
            } else {
                let decor = value.decor().clone();
                *value = plain_value(new);
                *value.decor_mut() = decor;
            }
        }
        return;
    }
    let line_start = array_line_start(array);
    for _ in removed {
        let decor = array.remove(start).decor().clone();
        let comments = [decor.prefix(), decor.suffix()]
            .into_iter()
            .flatten()
            .filter_map(|text| text.as_str())
            .filter(|text| text.contains('#'))
            .map(str::trim_end)
            .collect::<String>();
        if comments.is_empty() {
            continue;
        }
        // A comment ends at the line end, so the next text starts a new line.
        let join = |next: &str| {
            let new_line = if next.contains('\n') { "" } else { "\n" };
            format!("{comments}{new_line}{next}")
        };
        if let Some(next) = array.get_mut(start) {
            let prefix = join(
                next.decor()
                    .prefix()
                    .and_then(|text| text.as_str())
                    .unwrap_or(""),
            );
            next.decor_mut().set_prefix(prefix);
        } else {
            let trailing = join(array.trailing().as_str().unwrap_or(""));
            array.set_trailing(trailing);
        }
    }
    for (offset, value) in added.iter().enumerate() {
        let index = start + offset;
        let prefix = match &line_start {
            Some(line_start) => line_start.clone(),
            None if index == 0 => String::new(),
            None => " ".into(),
        };
        array.insert_formatted(index, plain_value(value).decorated(prefix, ""));
    }
    if line_start.is_none() {
        for (index, spaces) in [(0, ""), (1, " ")] {
            if let Some(value) = array.get_mut(index)
                && !value
                    .decor()
                    .prefix()
                    .and_then(|text| text.as_str())
                    .is_some_and(has_comment)
            {
                value.decor_mut().set_prefix(spaces);
            }
        }
    }
}

fn has_comment(text: &str) -> bool {
    text.contains('#')
}

/// The line break and indentation before the values of an array with one value per line.
fn array_line_start(array: &Array) -> Option<String> {
    let prefix = array.iter().last()?.decor().prefix()?.as_str()?;
    let line_start = prefix.rfind('\n')?;
    Some(prefix[line_start..].to_owned())
}

/// Moves the comments of a key that goes away to the key before or after it.
fn keep_comments(table: &mut dyn TableLike, key: &str) {
    let Some((name, item)) = table.get_key_value(key) else {
        return;
    };
    let text = |raw: Option<&toml_edit::RawString>| {
        raw.and_then(|raw| raw.as_str()).unwrap_or("").to_owned()
    };
    let before = text(name.leaf_decor().prefix());
    let after = item
        .as_value()
        .map_or(String::new(), |value| text(value.decor().suffix()));
    if !has_comment(&before) && !has_comment(&after) {
        return;
    }
    let mut comments: Vec<_> = before.trim_end().lines().map(str::to_owned).collect();
    if has_comment(&after) {
        comments.push(after.trim().to_owned());
    }
    let keys: Vec<_> = table
        .iter()
        .filter(|(_, item)| item.is_value())
        .map(|(key, _)| key.to_owned())
        .collect();
    let Some(index) = keys.iter().position(|name| name == key) else {
        return;
    };
    if let Some(previous) = index
        .checked_sub(1)
        .and_then(|index| table.get_mut(&keys[index])?.as_value_mut())
    {
        let suffix = text(previous.decor().suffix());
        let suffix = format!("{}\n{}", suffix.trim_end(), comments.join("\n"));
        previous.decor_mut().set_suffix(suffix);
    } else if let Some(mut next) = keys.get(index + 1).and_then(|key| table.key_mut(key)) {
        let prefix = text(next.leaf_decor().prefix());
        let prefix = format!("{}\n{prefix}", comments.join("\n"));
        next.leaf_decor_mut().set_prefix(prefix);
    }
}
