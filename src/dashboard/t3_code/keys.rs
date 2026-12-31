//! Converts GPUI keystrokes to Chrome DevTools key events.

use gpui::{Keystroke, Modifiers};

use crate::t3_code::{KeyInput, KeyInputType};

/// GPUI name, browser name and Windows key code of the keys that have a name.
const NAMED_KEYS: [(&str, &str, u32); 14] = [
    ("backspace", "Backspace", 8),
    ("tab", "Tab", 9),
    ("enter", "Enter", 13),
    ("escape", "Escape", 27),
    ("pageup", "PageUp", 33),
    ("pagedown", "PageDown", 34),
    ("end", "End", 35),
    ("home", "Home", 36),
    ("left", "ArrowLeft", 37),
    ("up", "ArrowUp", 38),
    ("right", "ArrowRight", 39),
    ("down", "ArrowDown", 40),
    ("insert", "Insert", 45),
    ("delete", "Delete", 46),
];

/// Characters, physical key name and Windows key code of a US keyboard.
const US_SYMBOL_KEYS: [(&str, &str, u32); 11] = [
    (";:", "Semicolon", 186),
    ("=+", "Equal", 187),
    (",<", "Comma", 188),
    ("-_", "Minus", 189),
    (".>", "Period", 190),
    ("/?", "Slash", 191),
    ("`~", "Backquote", 192),
    ("[{", "BracketLeft", 219),
    ("\\|", "Backslash", 220),
    ("]}", "BracketRight", 221),
    ("'\"", "Quote", 222),
];

/// DevTools modifier bits.
pub(super) fn devtools_modifiers(modifiers: Modifiers) -> u8 {
    u8::from(modifiers.alt)
        | u8::from(modifiers.control) << 1
        | u8::from(modifiers.platform) << 2
        | u8::from(modifiers.shift) << 3
}

/// The event of a pressed key, or `None` for a key without a browser equivalent.
pub(super) fn devtools_key_down(keystroke: &Keystroke, auto_repeat: bool) -> Option<KeyInput> {
    let mut modifiers = keystroke.modifiers;
    if types_with_alt_gr(keystroke) {
        modifiers.control = false;
        modifiers.alt = false;
    }
    let (key, code, windows_virtual_key_code, text) = browser_key(keystroke)?;
    let shortcut = modifiers.control || modifiers.platform;
    Some(KeyInput {
        r#type: KeyInputType::KeyDown,
        key,
        code,
        windows_virtual_key_code,
        modifiers: devtools_modifiers(modifiers),
        auto_repeat,
        text: text.filter(|_| !shortcut),
        commands: macos_edit_command(keystroke).into_iter().collect(),
    })
}

/// Browser name, physical key, Windows key code and typed text of a key.
fn browser_key(keystroke: &Keystroke) -> Option<(String, String, u32, Option<String>)> {
    let name = keystroke.key.as_str();
    if let Some((_, key, key_code)) = NAMED_KEYS.iter().find(|(gpui, ..)| *gpui == name) {
        let text = (name == "enter").then(|| "\r".to_owned());
        return Some(((*key).to_owned(), (*key).to_owned(), *key_code, text));
    }
    if name == "space" {
        return Some((" ".into(), "Space".into(), 32, Some(" ".into())));
    }
    let function_key = name.strip_prefix('f').and_then(|it| it.parse::<u32>().ok());
    if let Some(number) = function_key {
        let key = format!("F{number}");
        return Some((key.clone(), key, 111 + number, None));
    }
    let mut characters = name.chars();
    let (Some(base), None) = (characters.next(), characters.next()) else {
        return None;
    };
    let typed = match &keystroke.key_char {
        Some(text) => text.clone(),
        None if keystroke.modifiers.shift => name.to_uppercase(),
        None => name.to_owned(),
    };
    // A letter of another keyboard layout has no US key, but it still types.
    let (code, key_code) = us_key(base).unwrap_or_default();
    Some((typed.clone(), code, key_code, Some(typed)))
}

/// Windows reports AltGr as Ctrl+Alt. On many keyboards it types `@` or `{`.
fn types_with_alt_gr(keystroke: &Keystroke) -> bool {
    let modifiers = keystroke.modifiers;
    let types = |text: &String| !text.is_empty() && !text.chars().any(char::is_control);
    modifiers.control
        && modifiers.alt
        && !modifiers.platform
        && keystroke.key_char.as_ref().is_some_and(types)
}

/// macOS has no built-in editing shortcuts for events from DevTools.
fn macos_edit_command(keystroke: &Keystroke) -> Option<&'static str> {
    if !cfg!(target_os = "macos") || !keystroke.modifiers.platform {
        return None;
    }
    match keystroke.key.as_str() {
        "a" => Some("selectAll"),
        "c" => Some("copy"),
        "x" => Some("cut"),
        "z" if keystroke.modifiers.shift => Some("redo"),
        "z" => Some("undo"),
        _ => None,
    }
}

/// Physical key name and Windows key code of a character on a US keyboard.
fn us_key(character: char) -> Option<(String, u32)> {
    if character.is_ascii_alphabetic() {
        let letter = character.to_ascii_uppercase();
        return Some((format!("Key{letter}"), letter.into()));
    }
    let shifted_digit = ")!@#$%^&*(".find(character).map(|digit| digit as u32);
    if let Some(digit) = character.to_digit(10).or(shifted_digit) {
        return Some((format!("Digit{digit}"), 48 + digit));
    }
    US_SYMBOL_KEYS
        .iter()
        .find(|(characters, ..)| characters.contains(character))
        .map(|(_, code, key_code)| ((*code).to_owned(), *key_code))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keystrokes_become_browser_keys() {
        let (none, shift, control) = (Modifiers::none(), Modifiers::shift(), Modifiers::control());
        let alt_gr = Modifiers {
            control: true,
            alt: true,
            ..none
        };
        for (key, key_char, modifiers, expected) in [
            ("a", Some("A"), shift, ("A", "KeyA", 65, 8, Some("A"))),
            ("é", Some("é"), none, ("é", "", 0, 0, Some("é"))),
            ("?", None, shift, ("?", "Slash", 191, 8, Some("?"))),
            ("f", Some("f"), none, ("f", "KeyF", 70, 0, Some("f"))),
            ("f5", None, none, ("F5", "F5", 116, 0, None)),
            ("up", None, none, ("ArrowUp", "ArrowUp", 38, 0, None)),
            (
                "enter",
                Some("\n"),
                none,
                ("Enter", "Enter", 13, 0, Some("\r")),
            ),
            ("space", Some(" "), none, (" ", "Space", 32, 0, Some(" "))),
            // Shortcuts type nothing.
            ("k", None, control, ("k", "KeyK", 75, 2, None)),
            // AltGr types a character. The same modifiers without one are a shortcut.
            ("q", Some("@"), alt_gr, ("@", "KeyQ", 81, 0, Some("@"))),
            ("q", None, alt_gr, ("q", "KeyQ", 81, 3, None)),
        ] {
            let keystroke = Keystroke {
                modifiers,
                key: key.to_owned(),
                key_char: key_char.map(str::to_owned),
            };
            let event = devtools_key_down(&keystroke, false).unwrap();
            let actual = (
                event.key.as_str(),
                event.code.as_str(),
                event.windows_virtual_key_code,
                event.modifiers,
                event.text.as_deref(),
            );
            assert_eq!(actual, expected);
        }
    }
}
