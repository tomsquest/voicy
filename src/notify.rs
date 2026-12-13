//! What voicy shows when it hears a command, or almost one: Plasma's
//! on-screen display, as for the volume, or a desktop notification.
//!
//! Neither waits: their D-Bus calls expect no reply, so a failure shows
//! nowhere; voicy checks, when it starts listening, that something answers.
//! A desktop notification expires by itself, after `duration`.

use std::collections::HashMap;
use std::time::Duration;

use zbus::Connection;
use zbus::zvariant::Value;

use crate::config::{Config, NotificationKind};
use crate::switch::{desktop_entry, entry_key};

const PLASMA: &str = "org.kde.plasmashell";
const NOTIFICATIONS: &str = "org.freedesktop.Notifications";

pub struct Notifier {
    bus: Connection,
    kind: NotificationKind,
    /// How long a desktop notification stays.
    duration: Duration,
    /// Each command's icon and name, from its desktop file.
    shown: Vec<(String, String)>,
}

impl Notifier {
    /// As the config asks, over `bus`; none when notifications are off.
    pub fn new(config: &Config, bus: &Connection) -> Option<Self> {
        let notification = &config.notification;
        if !notification.enabled {
            return None;
        }
        let shown = config
            .commands
            .iter()
            .map(|command| {
                let entry = desktop_entry(&command.switch).unwrap_or_default();
                (
                    entry_key(&entry, "Icon").unwrap_or_else(|| "application-x-executable".into()),
                    entry_key(&entry, "Name").unwrap_or_else(|| command.name().into()),
                )
            })
            .collect();
        let service = match notification.kind {
            NotificationKind::Kde => PLASMA,
            NotificationKind::Freedesktop => NOTIFICATIONS,
        };
        if !has_owner(bus, service) {
            eprintln!("warning: nothing owns {service} on D-Bus: notifications may not show");
        }
        Some(Self {
            bus: bus.clone(),
            kind: notification.kind,
            duration: notification.duration,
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
        let sent = match self.kind {
            NotificationKind::Kde => send(
                &self.bus,
                (PLASMA, "/org/kde/osdService"),
                ("org.kde.osdService", "showText"),
                &(icon, text),
            ),
            NotificationKind::Freedesktop => {
                // Transient: it stays out of the history.
                let hints = HashMap::from([
                    ("transient", Value::from(true)),
                    ("urgency", Value::from(0_u8)),
                ]);
                let timeout = i32::try_from(self.duration.as_millis()).unwrap_or(i32::MAX);
                let no_actions: &[&str] = &[];
                send(
                    &self.bus,
                    (NOTIFICATIONS, "/org/freedesktop/Notifications"),
                    (NOTIFICATIONS, "Notify"),
                    &("voicy", 0_u32, icon, text, "", no_actions, hints, timeout),
                )
            }
        };
        if let Err(e) = sent {
            eprintln!("notification: {e}");
        }
    }
}

/// Whether a client owns `name` on the bus.
fn has_owner(bus: &Connection, name: &str) -> bool {
    let reply = zbus::block_on(bus.call_method(
        Some("org.freedesktop.DBus"),
        "/org/freedesktop/DBus",
        Some("org.freedesktop.DBus"),
        "NameHasOwner",
        &(name,),
    ));
    reply
        .and_then(|reply| reply.body().deserialize())
        .unwrap_or(false)
}

/// Calls a D-Bus method, without waiting for its reply.
fn send<B>(
    bus: &Connection,
    (destination, path): (&str, &str),
    (interface, method): (&str, &str),
    body: &B,
) -> zbus::Result<()>
where
    B: serde::Serialize + zbus::zvariant::DynamicType,
{
    let message = zbus::Message::method_call(path, method)?
        .destination(destination)?
        .interface(interface)?
        .with_flags(zbus::message::Flags::NoReplyExpected)?
        .build(body)?;
    zbus::block_on(bus.send(&message))
}
