//! A virtual keyboard, to press keys in the window in front: Wayland lets no
//! app send keys to another, but the kernel's uinput makes a keyboard of any.

use std::fs::{File, OpenOptions};
use std::io;
use std::str::FromStr;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use input_linux::{
    EventKind, EventTime, InputId, Key, KeyEvent, KeyState, SynchronizeEvent, UInputHandle,
};

/// How long `KWin` takes, at most, to see a new keyboard.
const PLUG_IN: Duration = Duration::from_millis(500);
/// Between two key events: some apps drop faster ones.
const BETWEEN: Duration = Duration::from_millis(8);
/// How long the last key of a chord is held.
const HOLD: Duration = Duration::from_millis(16);

/// The last of the keyboard keys; the codes that follow are buttons, with
/// which the system would take the device for a mouse or a gamepad.
const LAST_KEY: u16 = 248;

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
    /// Pressed in this order: the modifiers first.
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

fn find(keys: &[(&str, Key)], name: &str) -> Option<Key> {
    let name = name.trim();
    keys.iter()
        .find(|(known, _)| *known == name)
        .map(|&(_, key)| key)
}

/// Unplugged when dropped.
pub struct Keyboard {
    /// Locked for a whole chord: two would mix their modifiers.
    device: Mutex<UInputHandle<File>>,
    plugged: Instant,
}

impl Keyboard {
    pub fn new() -> Result<Self, String> {
        plug_in()
            .map(|device| Self {
                device: Mutex::new(device),
                plugged: Instant::now(),
            })
            .map_err(|e| {
                format!("/dev/uinput: {e}: \"keys\" needs write access to it (see `voicy doctor`)")
            })
    }

    pub fn press(&self, chord: &Chord) -> Result<(), String> {
        std::thread::sleep(PLUG_IN.saturating_sub(self.plugged.elapsed()));
        let device = self.device.lock().unwrap_or_else(PoisonError::into_inner);
        let pressed = chord.keys.iter().enumerate().try_for_each(|(i, &key)| {
            if i > 0 {
                std::thread::sleep(BETWEEN);
            }
            send(&device, key, KeyState::PRESSED)
        });
        std::thread::sleep(HOLD);
        // All of them, even after an error: a key left down would repeat.
        let mut released = Ok(());
        for &key in chord.keys.iter().rev() {
            released = released.and(send(&device, key, KeyState::RELEASED));
            std::thread::sleep(BETWEEN);
        }
        pressed.and(released).map_err(|e| format!("uinput: {e}"))
    }
}

impl Drop for Keyboard {
    fn drop(&mut self) {
        let device = self
            .device
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner);
        let _ = device.dev_destroy();
    }
}

fn plug_in() -> io::Result<UInputHandle<File>> {
    let device = UInputHandle::new(OpenOptions::new().write(true).open("/dev/uinput")?);
    device.set_evbit(EventKind::Key)?;
    for key in (1..=LAST_KEY).filter_map(|code| Key::from_code(code).ok()) {
        device.set_keybit(key)?;
    }
    let id = InputId {
        bustype: input_linux::sys::BUS_VIRTUAL,
        ..InputId::default()
    };
    device.create(&id, b"voicy virtual keyboard", 0, &[])?;
    Ok(device)
}

fn send(device: &UInputHandle<File>, key: Key, state: KeyState) -> io::Result<()> {
    // The kernel puts its own time.
    let time = EventTime::new(0, 0);
    let key = KeyEvent::new(time, key, state);
    let sync = SynchronizeEvent::report(time);
    device.write(&[*key.as_ref(), *sync.as_ref()]).map(drop)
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
    fn the_device_has_every_key() {
        for (name, key) in KEYS.into_iter().chain(MODIFIERS) {
            assert!(key.code() <= LAST_KEY, "{name}");
        }
    }
}
