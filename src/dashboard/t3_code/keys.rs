//! Converts GPUI keystrokes to Chrome DevTools key events.

use gpui::{Keystroke, Modifiers};
use serde_json::{Value, json};

/// DevTools modifier bits.
pub(super) fn devtools_modifiers(modifiers: Modifiers) -> u8 {
    u8::from(modifiers.alt)
        | u8::from(modifiers.control) << 1
        | u8::from(modifiers.platform) << 2
        | u8::from(modifiers.shift) << 3
}

/// The `keyDown` event of a keystroke, or `None` for a key without a browser equivalent.
pub(super) fn devtools_key_event(keystroke: &Keystroke, repeat: bool) -> Option<Value> {
    let mut modifiers = keystroke.modifiers;
    if types_with_alt_gr(keystroke) {
        modifiers.control = false;
        modifiers.alt = false;
    }
    let shortcut = modifiers.control || modifiers.platform;
    let (key, code, key_code, text) = match named_browser_key(&keystroke.key) {
        Some((key, key_code, text)) => {
            let code = if key == " " { "Space" } else { key };
            (key.to_owned(), code.to_owned(), key_code, text.to_owned())
        }
        None if is_function_key(&keystroke.key) => {
            let number = keystroke.key[1..].parse::<u32>().ok()?;
            let key = format!("F{number}");
            (key.clone(), key, 111 + number, String::new())
        }
        None => {
            let base = single_char(&keystroke.key)?;
            let typed = match keystroke.key_char.as_deref() {
                Some(text) => text.to_owned(),
                None if modifiers.shift => base.to_uppercase().to_string(),
                None => base.to_string(),
            };
            let (code, key_code) = us_key(base).unwrap_or_default();
            (typed.clone(), code, key_code, typed)
        }
    };
    let mut event = json!({
        "type": "keyDown",
        "key": key,
        "code": code,
        "windowsVirtualKeyCode": key_code,
        "modifiers": devtools_modifiers(modifiers),
        "autoRepeat": repeat,
    });
    if !shortcut && !text.is_empty() {
        event["text"] = json!(text);
    }
    // macOS has no built-in editing shortcuts for events from DevTools.
    if cfg!(target_os = "macos") && modifiers.platform {
        let command = match keystroke.key.as_str() {
            "a" => Some("selectAll"),
            "c" => Some("copy"),
            "x" => Some("cut"),
            "z" if modifiers.shift => Some("redo"),
            "z" => Some("undo"),
            _ => None,
        };
        if let Some(command) = command {
            event["commands"] = json!([command]);
        }
    }
    Some(event)
}

/// Windows reports AltGr as Ctrl+Alt. On many keyboards it types `@` or `{`.
fn types_with_alt_gr(keystroke: &Keystroke) -> bool {
    let modifiers = keystroke.modifiers;
    modifiers.control
        && modifiers.alt
        && !modifiers.platform
        && keystroke
            .key_char
            .as_deref()
            .is_some_and(|text| !text.is_empty() && !text.chars().any(char::is_control))
}

fn single_char(key: &str) -> Option<char> {
    let mut chars = key.chars();
    chars.next().filter(|_| chars.next().is_none())
}

fn is_function_key(key: &str) -> bool {
    key.len() > 1 && key.starts_with('f') && key[1..].bytes().all(|byte| byte.is_ascii_digit())
}

/// Browser name, Windows key code and typed text of a named GPUI key.
fn named_browser_key(key: &str) -> Option<(&'static str, u32, &'static str)> {
    Some(match key {
        "backspace" => ("Backspace", 8, ""),
        "tab" => ("Tab", 9, ""),
        "enter" => ("Enter", 13, "\r"),
        "escape" => ("Escape", 27, ""),
        "space" => (" ", 32, " "),
        "pageup" => ("PageUp", 33, ""),
        "pagedown" => ("PageDown", 34, ""),
        "end" => ("End", 35, ""),
        "home" => ("Home", 36, ""),
        "left" => ("ArrowLeft", 37, ""),
        "up" => ("ArrowUp", 38, ""),
        "right" => ("ArrowRight", 39, ""),
        "down" => ("ArrowDown", 40, ""),
        "insert" => ("Insert", 45, ""),
        "delete" => ("Delete", 46, ""),
        _ => return None,
    })
}

/// Physical key name and Windows key code of a character on a US keyboard.
fn us_key(character: char) -> Option<(String, u32)> {
    if character.is_ascii_alphabetic() {
        let letter = character.to_ascii_uppercase();
        return Some((format!("Key{letter}"), letter.into()));
    }
    if let Some(digit) = ")!@#$%^&*(".find(character) {
        return Some((format!("Digit{digit}"), 48 + digit as u32));
    }
    if character.is_ascii_digit() {
        return Some((format!("Digit{character}"), character.into()));
    }
    let (code, key_code) = match character {
        ';' | ':' => ("Semicolon", 186),
        '=' | '+' => ("Equal", 187),
        ',' | '<' => ("Comma", 188),
        '-' | '_' => ("Minus", 189),
        '.' | '>' => ("Period", 190),
        '/' | '?' => ("Slash", 191),
        '`' | '~' => ("Backquote", 192),
        '[' | '{' => ("BracketLeft", 219),
        '\\' | '|' => ("Backslash", 220),
        ']' | '}' => ("BracketRight", 221),
        '\'' | '"' => ("Quote", 222),
        _ => return None,
    };
    Some((code.to_owned(), key_code))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key_event(key: &str, key_char: Option<&str>, modifiers: Modifiers) -> Value {
        let keystroke = Keystroke {
            modifiers,
            key: key.to_owned(),
            key_char: key_char.map(str::to_owned),
        };
        devtools_key_event(&keystroke, false).unwrap()
    }

    #[test]
    fn typed_characters_carry_their_text() {
        let event = key_event("a", Some("A"), Modifiers::shift());
        assert_eq!(event["key"], "A");
        assert_eq!(event["code"], "KeyA");
        assert_eq!(event["windowsVirtualKeyCode"], 65);
        assert_eq!(event["text"], "A");
        assert_eq!(event["modifiers"], 8);
        // A letter from another keyboard layout has no US key, but it still types.
        assert_eq!(key_event("é", Some("é"), Modifiers::none())["text"], "é");
    }

    #[test]
    fn shortcuts_type_nothing() {
        let event = key_event("k", None, Modifiers::control());
        assert_eq!(event["key"], "k");
        assert_eq!(event["modifiers"], 2);
        assert_eq!(event.get("text"), None);
    }

    #[test]
    fn alt_gr_characters_are_typed() {
        let alt_gr = Modifiers {
            control: true,
            alt: true,
            ..Modifiers::none()
        };
        let event = key_event("q", Some("@"), alt_gr);
        assert_eq!(
            (&event["text"], &event["modifiers"]),
            (&json!("@"), &json!(0))
        );
        // The same modifiers without a character are a shortcut.
        let shortcut = key_event("q", None, alt_gr);
        assert_eq!(shortcut.get("text"), None);
        assert_eq!(shortcut["modifiers"], 3);
    }

    #[test]
    fn named_keys_use_browser_names() {
        let enter = key_event("enter", Some("\n"), Modifiers::none());
        assert_eq!(
            (&enter["key"], &enter["text"]),
            (&json!("Enter"), &json!("\r"))
        );
        let space = key_event("space", Some(" "), Modifiers::none());
        assert_eq!(
            (&space["key"], &space["code"]),
            (&json!(" "), &json!("Space"))
        );
        assert_eq!(
            key_event("f5", None, Modifiers::none())["windowsVirtualKeyCode"],
            116
        );
        assert_eq!(key_event("up", None, Modifiers::none())["key"], "ArrowUp");
        assert_eq!(key_event("f", Some("f"), Modifiers::none())["code"], "KeyF");
    }
}
