//! What voicy shows when it hears a command, or almost one: Plasma's
//! on-screen display, as for the volume, or a desktop notification.
//!
//! Neither waits: the OSD's D-Bus call expects no reply, and the notification
//! is sent, then closed, on a thread of its own.

use std::collections::HashMap;
use std::time::Duration;

use zbus::Connection;
use zbus::zvariant::Value;

use crate::config::{Config, NotificationKind};
use crate::switch;

pub struct Notifier {
    bus: Connection,
    kind: Kind,
    /// Each command's icon and name, from its desktop file.
    shown: Vec<(String, String)>,
}

enum Kind {
    /// Plasma's on-screen display: it stays 1.8 s, which Plasma sets.
    Kde,
    /// A desktop notification, closed after the duration.
    Freedesktop(Duration),
}

impl Notifier {
    /// As the config asks, over `bus`; none when notifications are off.
    pub fn new(config: &Config, bus: &Connection) -> Option<Self> {
        let notification = &config.notification;
        if !notification.enabled {
            return None;
        }
        let kind = match notification.kind {
            NotificationKind::Kde => Kind::Kde,
            NotificationKind::Freedesktop => {
                Kind::Freedesktop(Duration::from_millis(notification.duration_ms.into()))
            }
        };
        let shown = config
            .commands
            .iter()
            .map(|command| {
                let key = |key| switch::desktop_key(&command.switch, key);
                (
                    key("Icon").unwrap_or_else(|| "application-x-executable".into()),
                    key("Name").unwrap_or_else(|| command.name().into()),
                )
            })
            .collect();
        Some(Self {
            bus: bus.clone(),
            kind,
            shown,
        })
    }

    /// Command `i` is heard. Says what it does, not only the app.
    pub fn done(&self, i: usize) {
        let (icon, name) = &self.shown[i];
        self.show(icon, &format!("Switch to {name}"));
    }

    /// Command `i` is heard, too unsure; or, with none, the prefix then
    /// something else.
    pub fn unsure(&self, i: Option<usize>) {
        let text = match i {
            Some(i) => format!("Switch to {}?", self.shown[i].1),
            None => "Which app?".into(),
        };
        self.show("dialog-question", &text);
    }

    fn show(&self, icon: &str, text: &str) {
        match self.kind {
            Kind::Kde => {
                if let Err(e) = osd(&self.bus, icon, text) {
                    eprintln!("notification: {e}");
                }
            }
            Kind::Freedesktop(duration) => {
                let bus = self.bus.clone();
                let (icon, text) = (icon.to_string(), text.to_string());
                std::thread::spawn(move || {
                    if let Err(e) = notify(&bus, &icon, &text, duration) {
                        eprintln!("notification: {e}");
                    }
                });
            }
        }
    }
}

/// Shows a desktop notification, then closes it after `duration`. Transient:
/// it stays out of the history.
fn notify(bus: &Connection, icon: &str, text: &str, duration: Duration) -> zbus::Result<()> {
    let hints = HashMap::from([
        ("transient", Value::from(true)),
        ("urgency", Value::from(0_u8)),
    ]);
    let timeout = i32::try_from(duration.as_millis()).unwrap_or(i32::MAX);
    let body = (
        "voicy",
        0_u32,
        icon,
        text,
        "",
        Vec::<&str>::new(),
        hints,
        timeout,
    );
    let (destination, path, interface) = (
        Some("org.freedesktop.Notifications"),
        "/org/freedesktop/Notifications",
        Some("org.freedesktop.Notifications"),
    );
    let reply = zbus::block_on(bus.call_method(destination, path, interface, "Notify", &body))?;
    let id: u32 = reply.body().deserialize()?;
    std::thread::sleep(duration);
    zbus::block_on(bus.call_method(destination, path, interface, "CloseNotification", &(id,)))?;
    Ok(())
}

/// Asks Plasma to show `text`, without waiting for it.
fn osd(bus: &Connection, icon: &str, text: &str) -> zbus::Result<()> {
    let message = zbus::Message::method_call("/org/kde/osdService", "showText")?
        .destination("org.kde.plasmashell")?
        .interface("org.kde.osdService")?
        .with_flags(zbus::message::Flags::NoReplyExpected)?
        .build(&(icon, text))?;
    zbus::block_on(bus.send(&message))
}
