//! The tray icon: a microphone in a ring, barred in red when voicy isn't
//! listening. The ring tells it from the desktop's own microphone icon. They
//! are voicy's own icons, in the panel's text color: theme icons vary too much
//! (Papirus draws a muted microphone at 35% opacity).
//!
//! Left click pauses or resumes listening; the menu also opens the config and
//! quits. Built on ksni, which runs on zbus 5: move voicy to zbus 6 once ksni
//! does, so that the binary keeps a single D-Bus library.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

use ksni::blocking::TrayMethods as _;
use ksni::menu::{MenuItem, StandardItem};

use crate::notify::Alerts;
use crate::paused::Paused;
use crate::sys;

/// What the tray, Ctrl+C or SIGHUP ask of the main loop.
pub enum Request {
    Resume,
    Pause,
    /// Listens again, with the config read again, if listening.
    Reload,
    Quit,
}

/// Requests to the main loop. One other than Resume waiting ends the
/// listening session.
#[derive(Clone, Default)]
pub struct Requests(Arc<(Mutex<VecDeque<Request>>, Condvar)>);

impl Requests {
    pub fn send(&self, request: Request) {
        let (queue, sent) = &*self.0;
        lock(queue).push_back(request);
        sent.notify_one();
    }

    pub fn interrupting(&self) -> bool {
        lock(&self.0.0)
            .iter()
            .any(|request| !matches!(request, Request::Resume))
    }

    pub fn take(&self) -> Vec<Request> {
        lock(&self.0.0).drain(..).collect()
    }

    pub fn wait(&self) -> Vec<Request> {
        let (queue, sent) = &*self.0;
        sent.wait_while(lock(queue), |queue| queue.is_empty())
            .unwrap_or_else(PoisonError::into_inner)
            .drain(..)
            .collect()
    }
}

/// Poisoned or not: the queue stays usable.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub struct Tray {
    /// Shown, and set by the main loop: true while it listens.
    pub listening: bool,
    requests: Requests,
    config: PathBuf,
    icons: Icons,
    alerts: Alerts,
}

/// Where the tray host finds the icons, and their names.
struct Icons {
    theme: PathBuf,
    listening: String,
    stopped: String,
}

pub type Handle = ksni::blocking::Handle<Tray>;

/// The listening and stopped icons.
const ICONS: [(&str, &str); 2] = [
    ("voicy-listening", include_str!("icons/voicy-listening.svg")),
    ("voicy-stopped", include_str!("icons/voicy-stopped.svg")),
];

/// Writes the icons into `$XDG_RUNTIME_DIR/voicy/icons`, an icon theme
/// directory, and returns it with their names. A name ends with a hash of the
/// icon, so that the tray host can't show a cached older drawing.
fn write_icons() -> Result<Icons, String> {
    let theme = sys::runtime_dir()?.join("icons");
    let dir = theme.join("hicolor/scalable/status");
    let _ = std::fs::remove_dir_all(&dir); // older drawings
    let [listening, stopped] = ICONS.map(|(name, svg)| format!("{name}-{:08x}", fnv1a(svg)));
    for (name, (_, svg)) in [&listening, &stopped].into_iter().zip(ICONS) {
        sys::write(&dir.join(format!("{name}.svg")), svg)?;
    }
    Ok(Icons {
        theme,
        listening,
        stopped,
    })
}

/// FNV-1a, 32 bits: stable across builds, unlike std's hasher.
fn fnv1a(text: &str) -> u32 {
    text.bytes().fold(0x811c_9dc5, |hash, byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    })
}

/// Shows the tray icon, or says why it can't.
pub fn spawn(requests: Requests, config: PathBuf, alerts: Alerts) -> Result<Handle, String> {
    Tray {
        listening: false,
        requests,
        config,
        icons: write_icons()?,
        alerts,
    }
    .spawn()
    .map_err(|e| format!("tray icon: {e}"))
}

impl Tray {
    fn toggle(&self) {
        // Saved here, not by the main loop: only the user's choice is, never a
        // stop for another reason, and a Quit that follows can't lose it.
        if let Err(message) = Paused::file().set(self.listening) {
            eprintln!("warning: the next start won't remember this: {message}");
        }
        self.requests.send(if self.listening {
            Request::Pause
        } else {
            Request::Resume
        });
    }

    fn open_config(&self) {
        let what = "open the config";
        let mut open = Command::new("xdg-open");
        open.arg(&self.config);
        if let Err(message) = sys::spawn_quiet(&mut open, self.alerts.on_failure(what.into())) {
            self.alerts.failed(what, &message);
        }
    }
}

impl ksni::Tray for Tray {
    fn id(&self) -> String {
        "voicy".into()
    }

    fn title(&self) -> String {
        "voicy".into()
    }

    fn icon_theme_path(&self) -> String {
        self.icons.theme.to_string_lossy().into_owned()
    }

    fn icon_name(&self) -> String {
        let icons = &self.icons;
        if self.listening {
            icons.listening.clone()
        } else {
            icons.stopped.clone()
        }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        self.toggle();
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let (label, icon) = if self.listening {
            ("Pause", "media-playback-pause")
        } else {
            ("Resume", "media-playback-start")
        };
        vec![
            item(label, icon, |tray| tray.toggle()),
            item("Open config", "document-edit", |tray| tray.open_config()),
            MenuItem::Separator,
            item("Quit", "application-exit", |tray| {
                tray.requests.send(Request::Quit);
            }),
        ]
    }
}

fn item(label: &str, icon: &str, activate: fn(&mut Tray)) -> MenuItem<Tray> {
    StandardItem {
        label: label.into(),
        icon_name: icon.into(),
        activate: Box::new(activate),
        ..StandardItem::default()
    }
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_names_change_with_the_drawing() {
        assert_eq!(fnv1a(""), 0x811c_9dc5);
        assert_eq!(fnv1a("a"), 0xe40c_292c);
        assert_ne!(fnv1a(ICONS[0].1), fnv1a(ICONS[1].1));
    }
}
