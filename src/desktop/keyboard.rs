//! A virtual keyboard, to press keys in the window in front: Wayland lets no
//! app send keys to another, but the kernel's uinput makes a keyboard of any.

use std::fs::{File, OpenOptions};
use std::io;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use input_linux::{
    EventKind, EventTime, InputId, Key, KeyEvent, KeyState, SynchronizeEvent, UInputHandle,
};

use crate::config::chord::{Chord, LAST_KEY};

/// How long `KWin` takes, at most, to see a new keyboard.
const PLUG_IN: Duration = Duration::from_millis(500);
/// Between two key events: some apps drop faster ones.
const BETWEEN: Duration = Duration::from_millis(8);
/// How long the last key of a chord is held.
const HOLD: Duration = Duration::from_millis(16);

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
        let pressed = chord.keys().iter().enumerate().try_for_each(|(i, &key)| {
            if i > 0 {
                std::thread::sleep(BETWEEN);
            }
            send(&device, key, KeyState::PRESSED)
        });
        std::thread::sleep(HOLD);
        // All of them, even after an error: a key left down would repeat.
        let mut released = Ok(());
        for &key in chord.keys().iter().rev() {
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

/// An error if this user may not press keys.
pub fn open() -> io::Result<File> {
    OpenOptions::new().write(true).open("/dev/uinput")
}

fn plug_in() -> io::Result<UInputHandle<File>> {
    let device = UInputHandle::new(open()?);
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
