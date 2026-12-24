//! The keys an action presses, as the config writes them.

use std::str::FromStr;

use input_linux::Key;

/// The last of the keyboard keys; the codes that follow are buttons, with
/// which the system would take the device for a mouse or a gamepad.
pub const LAST_KEY: u16 = 248;

const MODIFIERS: [(&str, Key); 7] = [
    ("ctrl", Key::LeftCtrl),
    ("shift", Key::LeftShift),
    ("alt", Key::LeftAlt),
    ("altgr", Key::RightAlt),
    ("super", Key::LeftMeta),
    ("meta", Key::LeftMeta),
    ("win", Key::LeftMeta),
];

#[rustfmt::skip]
const KEYS: [(&str, Key); 93] = [
    ("a", Key::A), ("b", Key::B), ("c", Key::C), ("d", Key::D), ("e", Key::E),
    ("f", Key::F), ("g", Key::G), ("h", Key::H), ("i", Key::I), ("j", Key::J),
    ("k", Key::K), ("l", Key::L), ("m", Key::M), ("n", Key::N), ("o", Key::O),
    ("p", Key::P), ("q", Key::Q), ("r", Key::R), ("s", Key::S), ("t", Key::T),
    ("u", Key::U), ("v", Key::V), ("w", Key::W), ("x", Key::X), ("y", Key::Y),
    ("z", Key::Z),
    ("1", Key::Num1), ("2", Key::Num2), ("3", Key::Num3), ("4", Key::Num4),
    ("5", Key::Num5), ("6", Key::Num6), ("7", Key::Num7), ("8", Key::Num8),
    ("9", Key::Num9), ("0", Key::Num0),
    ("f1", Key::F1), ("f2", Key::F2), ("f3", Key::F3), ("f4", Key::F4),
    ("f5", Key::F5), ("f6", Key::F6), ("f7", Key::F7), ("f8", Key::F8),
    ("f9", Key::F9), ("f10", Key::F10), ("f11", Key::F11), ("f12", Key::F12),
    ("enter", Key::Enter), ("return", Key::Enter), ("esc", Key::Esc),
    ("escape", Key::Esc), ("tab", Key::Tab), ("space", Key::Space),
    ("backspace", Key::Backspace), ("delete", Key::Delete), ("insert", Key::Insert),
    ("home", Key::Home), ("end", Key::End), ("pageup", Key::PageUp),
    ("pagedown", Key::PageDown), ("up", Key::Up), ("down", Key::Down),
    ("left", Key::Left), ("right", Key::Right), ("print", Key::Sysrq),
    ("menu", Key::Compose),
    ("minus", Key::Minus), ("-", Key::Minus), ("equal", Key::Equal), ("=", Key::Equal),
    ("[", Key::LeftBrace), ("]", Key::RightBrace), (";", Key::Semicolon),
    ("'", Key::Apostrophe), ("`", Key::Grave), ("\\", Key::Backslash),
    (",", Key::Comma), ("comma", Key::Comma), (".", Key::Dot), ("dot", Key::Dot),
    ("/", Key::Slash), ("slash", Key::Slash),
    ("volumeup", Key::VolumeUp), ("volumedown", Key::VolumeDown), ("mute", Key::Mute),
    ("micmute", Key::MicMute), ("playpause", Key::PlayPause), ("next", Key::NextSong),
    ("previous", Key::PreviousSong), ("stop", Key::StopCD),
    ("brightnessup", Key::BrightnessUp), ("brightnessdown", Key::BrightnessDown),
];

/// Keys pressed together: `ctrl+shift+e`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chord {
    text: String,
    keys: Vec<Key>,
}

impl FromStr for Chord {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        let text = text.trim().to_lowercase();
        let mut names: Vec<&str> = text.split('+').collect();
        let last = names.pop().unwrap_or_default();
        let mut keys = names
            .into_iter()
            .map(|name| {
                find(&MODIFIERS, name)
                    .ok_or_else(|| format!("\"{name}\" isn't ctrl, shift, alt, altgr or super"))
            })
            .collect::<Result<Vec<Key>, String>>()?;
        // A modifier alone too: super opens the launcher.
        let last = find(&KEYS, last)
            .or_else(|| find(&MODIFIERS, last))
            .ok_or_else(|| format!("unknown key \"{}\"", last.trim()))?;
        keys.push(last);
        Ok(Self { text, keys })
    }
}

impl std::fmt::Display for Chord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}

impl Chord {
    /// In the order to press them: the modifiers first.
    pub fn keys(&self) -> &[Key] {
        &self.keys
    }
}

fn find(keys: &[(&str, Key)], name: &str) -> Option<Key> {
    let name = name.trim();
    keys.iter()
        .find(|(known, _)| *known == name)
        .map(|&(_, key)| key)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(text: &str) -> Result<Vec<Key>, String> {
        text.parse().map(|chord: Chord| chord.keys)
    }

    #[test]
    fn a_chord_is_modifiers_then_a_key() {
        assert_eq!(keys("enter"), Ok(vec![Key::Enter]));
        assert_eq!(keys("Alt+F4"), Ok(vec![Key::LeftAlt, Key::F4]));
        assert_eq!(
            keys("ctrl + shift + e"),
            Ok(vec![Key::LeftCtrl, Key::LeftShift, Key::E])
        );
        assert_eq!(keys("super"), Ok(vec![Key::LeftMeta]));
    }

    #[test]
    fn other_chords_are_refused() {
        for text in ["", "ctrl+", "e+ctrl", "ctrl+nope", "a b"] {
            assert!(keys(text).is_err(), "{text:?}");
        }
    }

    #[test]
    fn every_key_is_a_keyboards() {
        for (name, key) in KEYS.into_iter().chain(MODIFIERS) {
            assert!(key.code() <= LAST_KEY, "{name}");
        }
    }
}
