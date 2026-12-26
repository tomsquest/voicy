//! voicy's own icons, in the panel's text color: theme icons vary too much (Papirus
//! draws a muted microphone at 35% opacity).

use std::path::PathBuf;

use ksni::blocking::TrayMethods as _;
use ksni::menu::{MenuItem, StandardItem};

use super::paused::Paused;
use super::requests::{Request, Requests};
use crate::desktop::alerts::Alerts;
use crate::desktop::{icons, opener};
use crate::sys::{files, warn};

pub struct Tray {
    pub listening: bool,
    requests: Requests,
    config: PathBuf,
    icons: Icons,
    alerts: Alerts,
}

struct Icons {
    theme: PathBuf,
    listening: String,
    stopped: String,
}

pub type Handle = ksni::blocking::Handle<Tray>;

const LISTENING: &str = include_str!("icons/voicy-listening.svg");
const STOPPED: &str = include_str!("icons/voicy-stopped.svg");

fn write_icons() -> Result<Icons, String> {
    let theme = files::runtime_dir()?.join("icons");
    let dir = theme.join("hicolor/scalable/status");
    let _ = std::fs::remove_dir_all(&dir); // older drawings
    Ok(Icons {
        listening: icons::write(&dir, "voicy-listening", LISTENING)?,
        stopped: icons::write(&dir, "voicy-stopped", STOPPED)?,
        theme,
    })
}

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
            warn(format_args!(
                "the next start won't remember this: {message}"
            ));
        }
        self.requests.send(if self.listening {
            Request::Pause
        } else {
            Request::Resume
        });
    }

    fn open_config(&self) {
        let (config, alerts) = (self.config.clone(), self.alerts.clone());
        // Away from the thread that reads the bus: an alert there would panic.
        std::thread::spawn(move || {
            let what = "open the config";
            if let Err(message) = opener::open(&config, what, &alerts) {
                alerts.failed(what, &message);
            }
        });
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

    fn activate(&mut self, _x: i32, _y: i32, _xdg_token: Option<String>) {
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
        activate: Box::new(move |tray, _xdg_token| activate(tray)),
        ..StandardItem::default()
    }
    .into()
}
