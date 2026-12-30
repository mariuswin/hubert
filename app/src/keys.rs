//! Key names and the Rust copy of Scheme's keymaps.
//!
//! Keys are named by position as in the W3C KeyboardEvent.code standard
//! ("Ctrl+KeyZ", "Alt+ArrowUp", "F2"), with modifiers in the order Ctrl,
//! Alt, Shift, Super. A binding whose key is a single character (".", "(")
//! matches the character the key produces instead, so it follows the
//! keyboard layout; Shift is implied by the character.
//!
//! Scheme owns the keymaps and publishes them (`%set-keymaps`) whenever they
//! change. Every key is looked up here, on the UI thread, so a key bound to
//! a built-in command runs without waiting for the Scheme thread.

use std::collections::{HashMap, HashSet};

use gpui::Keystroke;
use hubert_guile::Value;

/// Where the keyboard focus is; each has its own keymap stack.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focus {
    Text,
    Picker,
    Dired,
    DiredRename,
    Image,
}

impl Focus {
    pub fn name(self) -> &'static str {
        match self {
            Focus::Text => "text",
            Focus::Picker => "picker",
            Focus::Dired => "dired",
            Focus::DiredRename => "dired-rename",
            Focus::Image => "image",
        }
    }

    /// From GPUI's key contexts, outermost first. `None` for anything that
    /// is not Hubert's (a dialog), whose keys pass through untouched.
    pub fn from_contexts(contexts: &[gpui::KeyContext]) -> Option<Focus> {
        let mut editor = false;
        for c in contexts.iter().rev() {
            if c.contains("Picker") {
                return Some(Focus::Picker);
            }
            if c.contains("DiredRename") {
                return Some(Focus::DiredRename);
            }
            if c.contains("Dired") {
                return Some(Focus::Dired);
            }
            if c.contains("Image") {
                return Some(Focus::Image);
            }
            editor |= c.contains("Editor");
        }
        editor.then_some(Focus::Text)
    }
}

/// A parsed key: modifiers and the key itself.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Key {
    ctrl: bool,
    alt: bool,
    shift: bool,
    sup: bool,
    /// A W3C code name, or a single character.
    base: String,
}

impl Key {
    fn is_char(&self) -> bool {
        self.base.chars().count() == 1
    }

    fn canonical(&self) -> String {
        let mut s = String::new();
        if self.ctrl {
            s.push_str("Ctrl+");
        }
        if self.alt {
            s.push_str("Alt+");
        }
        // A character already says whether Shift was down.
        if self.shift && !self.is_char() {
            s.push_str("Shift+");
        }
        if self.sup {
            s.push_str("Super+");
        }
        s.push_str(&self.base);
        s
    }

    fn parse(token: &str) -> Option<Key> {
        let (mods, base) = if token == "+" {
            ("", "+")
        } else if let Some(m) = token.strip_suffix("++") {
            (m, "+")
        } else {
            match token.rsplit_once('+') {
                Some((m, b)) => (m, b),
                None => ("", token),
            }
        };
        if base.is_empty() {
            return None;
        }
        let mut k = Key { ctrl: false, alt: false, shift: false, sup: false, base: base.to_string() };
        for m in mods.split('+').filter(|m| !m.is_empty()) {
            match m.to_ascii_lowercase().as_str() {
                "ctrl" | "control" | "c" => k.ctrl = true,
                "alt" | "meta" | "m" => k.alt = true,
                "shift" | "s" => k.shift = true,
                "super" | "win" | "cmd" => k.sup = true,
                _ => return None,
            }
        }
        Some(k)
    }
}

/// Parses "Alt+KeyO KeyB" into canonical key names.
pub fn parse_sequence(s: &str) -> Option<Vec<String>> {
    s.split(' ').filter(|t| !t.is_empty()).map(|t| Key::parse(t).map(|k| k.canonical())).collect()
}

/// The W3C code for an evdev scancode (xkb keycode minus 8), for the keys
/// whose position matters for shortcuts.
pub fn code_for_evdev(scancode: u32) -> Option<&'static str> {
    const LETTERS: [(u32, &str); 26] = [
        (30, "KeyA"),
        (48, "KeyB"),
        (46, "KeyC"),
        (32, "KeyD"),
        (18, "KeyE"),
        (33, "KeyF"),
        (34, "KeyG"),
        (35, "KeyH"),
        (23, "KeyI"),
        (36, "KeyJ"),
        (37, "KeyK"),
        (38, "KeyL"),
        (50, "KeyM"),
        (49, "KeyN"),
        (24, "KeyO"),
        (25, "KeyP"),
        (16, "KeyQ"),
        (19, "KeyR"),
        (31, "KeyS"),
        (20, "KeyT"),
        (22, "KeyU"),
        (47, "KeyV"),
        (17, "KeyW"),
        (45, "KeyX"),
        (21, "KeyY"),
        (44, "KeyZ"),
    ];
    if let Some((_, n)) = LETTERS.iter().find(|(c, _)| *c == scancode) {
        return Some(n);
    }
    Some(match scancode {
        1 => "Escape",
        2 => "Digit1",
        3 => "Digit2",
        4 => "Digit3",
        5 => "Digit4",
        6 => "Digit5",
        7 => "Digit6",
        8 => "Digit7",
        9 => "Digit8",
        10 => "Digit9",
        11 => "Digit0",
        12 => "Minus",
        13 => "Equal",
        14 => "Backspace",
        15 => "Tab",
        26 => "BracketLeft",
        27 => "BracketRight",
        28 => "Enter",
        39 => "Semicolon",
        40 => "Quote",
        41 => "Backquote",
        43 => "Backslash",
        51 => "Comma",
        52 => "Period",
        53 => "Slash",
        57 => "Space",
        59..=68 => return Some(["F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10"][scancode as usize - 59]),
        86 => "IntlBackslash",
        87 => "F11",
        88 => "F12",
        96 => "NumpadEnter",
        102 => "Home",
        103 => "ArrowUp",
        104 => "PageUp",
        105 => "ArrowLeft",
        106 => "ArrowRight",
        107 => "End",
        108 => "ArrowDown",
        109 => "PageDown",
        110 => "Insert",
        111 => "Delete",
        _ => return None,
    })
}

/// The W3C code guessed from GPUI's layout-dependent key name, for when the
/// physical key is unknown (US layout positions).
fn code_for_gpui_key(key: &str) -> Option<String> {
    let k = key.to_ascii_lowercase();
    if k.len() == 1 {
        let c = k.chars().next().unwrap();
        if c.is_ascii_lowercase() {
            return Some(format!("Key{}", c.to_ascii_uppercase()));
        }
        if c.is_ascii_digit() {
            return Some(format!("Digit{c}"));
        }
        return Some(
            match c {
                ',' => "Comma",
                '.' => "Period",
                '/' => "Slash",
                ';' => "Semicolon",
                '\'' => "Quote",
                '[' => "BracketLeft",
                ']' => "BracketRight",
                '\\' => "Backslash",
                '-' => "Minus",
                '=' => "Equal",
                '`' => "Backquote",
                _ => return None,
            }
            .to_string(),
        );
    }
    if let Some(n) = k.strip_prefix('f')
        && let Ok(n) = n.parse::<u32>()
    {
        return Some(format!("F{n}"));
    }
    Some(
        match k.as_str() {
            "enter" => "Enter",
            "escape" => "Escape",
            "tab" => "Tab",
            "backspace" => "Backspace",
            "delete" => "Delete",
            "insert" => "Insert",
            "home" => "Home",
            "end" => "End",
            "pageup" => "PageUp",
            "pagedown" => "PageDown",
            "left" => "ArrowLeft",
            "right" => "ArrowRight",
            "up" => "ArrowUp",
            "down" => "ArrowDown",
            "space" => "Space",
            _ => return None,
        }
        .to_string(),
    )
}

/// Codes of keys that type a character (letters, digits, punctuation).
fn is_character_position(code: &str) -> bool {
    code.starts_with("Key")
        || code.starts_with("Digit")
        || matches!(
            code,
            "Minus"
                | "Equal"
                | "BracketLeft"
                | "BracketRight"
                | "Semicolon"
                | "Quote"
                | "Backquote"
                | "Backslash"
                | "Comma"
                | "Period"
                | "Slash"
                | "IntlBackslash"
        )
}

/// The names one keystroke can match: by character (an explicit,
/// layout-aware binding), then by position.
///
/// Named keys (Enter, Escape, arrows, F-keys) are taken from the key's name,
/// which does not depend on the layout. Only character keys use the physical
/// code, and only when it is a character position: virtual keyboards such
/// as wtype make up their own keycodes, and a typed "a" must never look
/// like Enter.
pub fn names(ks: &Keystroke, physical: Option<u32>) -> Vec<String> {
    let m = &ks.modifiers;
    let mut out = Vec::new();
    let code = if ks.key.chars().count() > 1 {
        code_for_gpui_key(&ks.key)
    } else {
        physical
            .and_then(code_for_evdev)
            .filter(|c| is_character_position(c))
            .map(str::to_string)
            .or_else(|| code_for_gpui_key(&ks.key))
    };
    // The produced character: with Ctrl or Alt held GPUI reports none, so
    // use the key's own (layout) name when it is one character.
    let ch = match &ks.key_char {
        Some(c) if c.chars().count() == 1 => Some(c.clone()),
        _ if ks.key.chars().count() == 1 => Some(ks.key.clone()),
        _ => None,
    };
    if let Some(c) = ch.filter(|c| !c.chars().next().is_some_and(|c| c.is_whitespace() || c.is_control())) {
        out.push(Key { ctrl: m.control, alt: m.alt, shift: false, sup: m.platform, base: c }.canonical());
    }
    if let Some(code) = code {
        let name = Key { ctrl: m.control, alt: m.alt, shift: m.shift, sup: m.platform, base: code }.canonical();
        if !out.contains(&name) {
            out.push(name);
        }
    }
    out
}

/// What a key sequence is bound to.
#[derive(Clone, Debug, PartialEq)]
pub struct Binding {
    pub command: String,
    /// Carried out in Rust (no Scheme thread involved).
    pub builtin: bool,
}

#[derive(Default, Debug)]
struct Keymap {
    bindings: HashMap<Vec<String>, Binding>,
    prefixes: HashSet<Vec<String>>,
}

/// Scheme's keymaps, as last published.
#[derive(Default, Debug)]
pub struct Keymaps {
    stacks: HashMap<String, Vec<String>>,
    maps: HashMap<String, Keymap>,
    /// Buffers without a file that have a keymap of their own (the shell
    /// page), searched before the stack: buffer name -> keymap name.
    buffers: HashMap<String, String>,
    /// Match code names ("KeyZ") by physical position (the default), or by
    /// the layout's label (`(set-key-positions! 'layout)`).
    pub layout_positions: bool,
}

pub enum Lookup {
    Bound(Binding),
    Prefix,
    None,
}

impl Keymaps {
    /// From `((stacks (ctx map ...) ...) (maps (name ("keys" cmd kind) ...) ...))`.
    /// Bindings that do not parse are reported in the returned list.
    pub fn from_value(v: &Value) -> (Keymaps, Vec<String>) {
        let mut km = Keymaps::default();
        let mut bad = Vec::new();
        for section in v.items() {
            let items = section.items();
            let Some(kind) = items.first().and_then(Value::as_str) else { continue };
            if kind == "positions" {
                km.layout_positions = items.get(1).and_then(Value::as_str) == Some("layout");
                continue;
            }
            for entry in &items[1..] {
                let e = entry.items();
                let Some(name) = e.first().and_then(Value::as_str) else { continue };
                match kind {
                    "buffers" => {
                        if let Some(map) = e.get(1).and_then(Value::as_str) {
                            km.buffers.insert(name.to_string(), map.to_string());
                        }
                    }
                    "stacks" => {
                        km.stacks.insert(
                            name.to_string(),
                            e[1..].iter().filter_map(|x| x.as_str().map(str::to_string)).collect(),
                        );
                    }
                    "maps" => {
                        let mut map = Keymap::default();
                        for b in &e[1..] {
                            let b = b.items();
                            let (Some(keys), Some(cmd)) =
                                (b.first().and_then(Value::as_str), b.get(1).and_then(Value::as_str))
                            else {
                                continue;
                            };
                            let Some(seq) = parse_sequence(keys) else {
                                bad.push(format!("{keys} in {name}"));
                                continue;
                            };
                            for i in 1..seq.len() {
                                map.prefixes.insert(seq[..i].to_vec());
                            }
                            let builtin = b.get(2).and_then(Value::as_str) == Some("builtin");
                            map.bindings.insert(seq, Binding { command: cmd.to_string(), builtin });
                        }
                        km.maps.insert(name.to_string(), map);
                    }
                    _ => {}
                }
            }
        }
        (km, bad)
    }

    /// Looks `seq` up in the keymap of `buffer` (the name of a buffer
    /// without a file, when an editor has the focus), then in the keymap
    /// stack of `focus`. The first keymap with a binding or a prefix for it
    /// decides.
    pub fn lookup(&self, focus: Focus, buffer: Option<&str>, seq: &[String]) -> Lookup {
        let own = buffer.filter(|_| focus == Focus::Text).and_then(|b| self.buffers.get(b));
        for name in own.into_iter().chain(self.stacks.get(focus.name()).into_iter().flatten()) {
            let Some(map) = self.maps.get(name) else { continue };
            if let Some(b) = map.bindings.get(seq) {
                return Lookup::Bound(b.clone());
            }
            if map.prefixes.contains(seq) {
                return Lookup::Prefix;
            }
        }
        Lookup::None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ks(s: &'static str) -> Keystroke {
        Keystroke::parse(s).unwrap()
    }

    #[test]
    fn parses_and_canonicalises() {
        assert_eq!(parse_sequence("Shift+Ctrl+KeyO").unwrap(), vec!["Ctrl+Shift+KeyO"]);
        assert_eq!(parse_sequence("Alt+KeyO  KeyB").unwrap(), vec!["Alt+KeyO", "KeyB"]);
        assert_eq!(parse_sequence("Shift+(").unwrap(), vec!["("]);
        assert_eq!(parse_sequence("Ctrl++").unwrap(), vec!["Ctrl++"]);
        assert!(parse_sequence("Hyper+KeyA").is_none());
    }

    #[test]
    fn names_from_keystrokes() {
        assert_eq!(names(&ks("ctrl-shift-o"), None), vec!["Ctrl+o", "Ctrl+Shift+KeyO"]);
        assert_eq!(names(&ks("alt-."), None), vec!["Alt+.", "Alt+Period"]);
        assert_eq!(names(&ks("left"), None), vec!["ArrowLeft"]);
        assert_eq!(names(&ks("f2"), None), vec!["F2"]);
        // The position comes from the physical key: Z on QWERTZ sits where
        // Y is on QWERTY.
        assert_eq!(names(&ks("ctrl-z"), Some(21)), vec!["Ctrl+z", "Ctrl+KeyY"]);
        // A made-up keycode (virtual keyboard) never turns a letter into a
        // named key, and named keys ignore the keycode.
        assert_eq!(names(&ks("a"), Some(28)), vec!["a", "KeyA"]);
        assert_eq!(names(&ks("enter"), Some(30)), vec!["Enter"]);
    }

    #[test]
    fn lookup_follows_the_stack_and_prefixes() {
        let v = Value::List(vec![
            Value::List(vec![
                Value::sym("stacks"),
                Value::List(vec![Value::sym("dired"), Value::sym("dired-map"), Value::sym("global-map")]),
            ]),
            Value::List(vec![
                Value::sym("maps"),
                Value::List(vec![
                    Value::sym("dired-map"),
                    Value::List(vec![Value::str("Ctrl+KeyC"), Value::sym("dired-copy"), Value::sym("builtin")]),
                ]),
                Value::List(vec![
                    Value::sym("global-map"),
                    Value::List(vec![Value::str("Ctrl+KeyC"), Value::sym("copy"), Value::sym("builtin")]),
                    Value::List(vec![Value::str("Alt+KeyO KeyB"), Value::sym("switch-buffer"), Value::sym("scheme")]),
                ]),
            ]),
        ]);
        let (km, bad) = Keymaps::from_value(&v);
        assert!(bad.is_empty());
        let s = |x: &str| parse_sequence(x).unwrap();
        assert!(
            matches!(km.lookup(Focus::Dired, None, &s("Ctrl+KeyC")), Lookup::Bound(b) if b.command == "dired-copy" && b.builtin)
        );
        assert!(matches!(km.lookup(Focus::Dired, None, &s("Alt+KeyO")), Lookup::Prefix));
        assert!(
            matches!(km.lookup(Focus::Dired, None, &s("Alt+KeyO KeyB")), Lookup::Bound(b) if b.command == "switch-buffer" && !b.builtin)
        );
        assert!(matches!(km.lookup(Focus::Text, None, &s("Ctrl+KeyC")), Lookup::None));
    }

    #[test]
    fn a_buffer_keymap_comes_first() {
        let map = |name: &str, cmd: &str| {
            Value::List(vec![
                Value::sym(name),
                Value::List(vec![Value::str("Enter"), Value::sym(cmd), Value::sym("builtin")]),
            ])
        };
        let v = Value::List(vec![
            Value::List(vec![Value::sym("stacks"), Value::List(vec![Value::sym("text"), Value::sym("cua-map")])]),
            Value::List(vec![Value::sym("maps"), map("cua-map", "newline"), map("shell-map", "shell-run")]),
            Value::List(vec![Value::sym("buffers"), Value::List(vec![Value::str("*shell*"), Value::sym("shell-map")])]),
        ]);
        let (km, _) = Keymaps::from_value(&v);
        let enter = parse_sequence("Enter").unwrap();
        let cmd = |focus, buffer| match km.lookup(focus, buffer, &enter) {
            Lookup::Bound(b) => b.command,
            _ => String::new(),
        };
        assert_eq!(cmd(Focus::Text, Some("*shell*")), "shell-run");
        assert_eq!(cmd(Focus::Text, Some("*agent*")), "newline");
        assert_eq!(cmd(Focus::Text, None), "newline");
    }
}
