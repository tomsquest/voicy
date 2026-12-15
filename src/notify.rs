//! What voicy shows when it hears a command, or almost one: Plasma's
//! on-screen display, as for the volume, or a desktop notification.
//!
//! Neither waits: their D-Bus calls expect no reply, so a failure shows
//! nowhere; voicy checks, when it starts listening, that something answers.
//! A desktop notification expires by itself, after `duration`. Plasma has no
//! setting for its display: voicy has `KWin` close it.

use std::collections::HashMap;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

use zbus::Connection;
use zbus::zvariant::Value;

use crate::config::{self, Action, Command, Config, NotificationKind};
use crate::kwin::Kwin;
use crate::switch::{desktop_entry, entry_key};

const PLASMA: &str = "org.kde.plasmashell";
const NOTIFICATIONS: &str = "org.freedesktop.Notifications";

/// How long Plasma keeps its on-screen display.
const PLASMA_DURATION: Duration = Duration::from_millis(1800);

const CLOSE_OSD: &str = r#"
for (const w of workspace.stackingOrder) {
    if (w.onScreenDisplay && w.resourceClass === "org.kde.plasmashell") {
        w.closeWindow();
    }
}
"#;

pub struct Notifier {
    bus: Connection,
    kind: NotificationKind,
    /// How long a desktop notification stays.
    duration: Duration,
    /// Told of each on-screen display, when voicy must close it.
    closer: Option<mpsc::Sender<()>>,
    /// Each command's icon, and what it does.
    shown: Vec<(String, String)>,
}

impl Notifier {
    /// As the config asks, on `kwin`'s bus; none when notifications are off.
    /// `browser` is the default browser's desktop id, for its icon.
    pub fn new(config: &Config, kwin: &Kwin, browser: Option<&str>) -> Option<Self> {
        let notification = &config.notification;
        if !notification.enabled {
            return None;
        }
        let bus = kwin.connection();
        let shown = config
            .commands
            .iter()
            .map(|command| shown(command, browser))
            .collect();
        let service = match notification.kind {
            NotificationKind::Kde => PLASMA,
            NotificationKind::Freedesktop => NOTIFICATIONS,
        };
        if !has_owner(bus, service) {
            eprintln!("warning: nothing owns {service} on D-Bus: notifications may not show");
        }
        let closes =
            notification.kind == NotificationKind::Kde && notification.duration < PLASMA_DURATION;
        Some(Self {
            bus: bus.clone(),
            kind: notification.kind,
            duration: notification.duration,
            closer: closes.then(|| closer(kwin.clone(), notification.duration)),
            shown,
        })
    }

    /// Command `i` is heard. Says what it does, not only the app.
    pub fn done(&self, i: usize) {
        let (icon, text) = &self.shown[i];
        self.show(icon, text);
    }

    /// Command `i` is heard, too unsure; or, with none, the prefix then
    /// something else.
    pub fn unsure(&self, i: Option<usize>) {
        let text = match i {
            Some(i) => format!("{}?", self.shown[i].1),
            None => "Which one?".into(),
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
        if let Some(closer) = &self.closer {
            let _ = closer.send(());
        }
    }
}

/// Closes Plasma's on-screen display `duration` after the last one shown, on a
/// thread of its own, which ends with the sender.
fn closer(kwin: Kwin, duration: Duration) -> mpsc::Sender<()> {
    let (tx, shown) = mpsc::channel();
    std::thread::spawn(move || {
        while shown.recv().is_ok() {
            loop {
                match shown.recv_timeout(duration) {
                    Ok(()) => {} // another one: wait again
                    Err(RecvTimeoutError::Timeout) => break,
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
            if let Err(e) = kwin.run("close-osd", CLOSE_OSD) {
                eprintln!("closing the notification: {e}");
            }
        }
    });
    tx
}

/// A command's icon, and what it does: "Switch to Firefox", with the
/// desktop file's Name and Icon; "Open github.com", with the browser's icon.
fn shown(command: &Command, browser: Option<&str>) -> (String, String) {
    let icon =
        |entry: &str, default: &str| entry_key(entry, "Icon").unwrap_or_else(|| default.into());
    match &command.action {
        Action::Switch { app, .. } => {
            let entry = desktop_entry(app).unwrap_or_default();
            let name = entry_key(&entry, "Name").unwrap_or_else(|| command.name().into());
            (
                icon(&entry, "application-x-executable"),
                format!("Switch to {name}"),
            )
        }
        Action::Open(url) => {
            let entry = browser.and_then(desktop_entry).unwrap_or_default();
            (
                icon(&entry, "internet-web-browser"),
                format!("Open {}", site(url)),
            )
        }
    }
}

/// The URL's host, without "www.": "github.com".
fn site(url: &str) -> &str {
    let host = config::host(url).unwrap_or(url);
    host.strip_prefix("www.").unwrap_or(host)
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

#[cfg(test)]
mod tests {
    use super::*;

    fn command(action: Action) -> Command {
        Command {
            say: vec!["git hub".into()],
            action,
        }
    }

    #[test]
    fn the_text_says_the_action() {
        let open = |url: &str| shown(&command(Action::Open(url.into())), None);
        assert_eq!(
            open("https://github.com"),
            ("internet-web-browser".into(), "Open github.com".into())
        );
        assert_eq!(open("https://www.google.com/").1, "Open google.com");
        assert_eq!(
            open("https://chat.google.com/u/0?x#y").1,
            "Open chat.google.com"
        );
        assert_eq!(open("http://localhost:8080").1, "Open localhost:8080");
        assert_eq!(open("https://me@example.com").1, "Open example.com");
        let switch = Action::Switch {
            app: "voicy-test-no-such-app".into(),
            class: None,
        };
        // No desktop file: the command's name, and a generic icon.
        assert_eq!(
            shown(&command(switch), None),
            (
                "application-x-executable".into(),
                "Switch to git hub".into()
            )
        );
    }
}
