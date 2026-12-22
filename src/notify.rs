//! What voicy shows when it hears a command, or almost one: on Plasma's on-screen
//! display, as for the volume, or on another desktop, as a notification. Errors
//! are always notifications: there is more to read, and they stay in the history.
//!
//! None waits: the D-Bus calls expect no reply, so a failure shows nowhere;
//! voicy checks, when it starts listening, that something answers.

use std::collections::HashMap;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

use zbus::Connection;
use zbus::zvariant::Value;

use crate::config::{self, Action, Command, Config};
use crate::kwin::Kwin;
use crate::switch::{desktop_entry, entry_key};

pub const PLASMA: &str = "org.kde.plasmashell";
pub const NOTIFICATIONS: &str = "org.freedesktop.Notifications";

/// How long a command shows. Plasma would keep it 1.8 s, and has no setting for
/// it: voicy has `KWin` close it. A volume change just after a command shows in
/// the same display, and may be closed early too.
const SHOWN_MS: u16 = 1000;

const CLOSE_OSD: &str = r#"
for (const w of workspace.stackingOrder) {
    if (w.onScreenDisplay && w.resourceClass === "org.kde.plasmashell") {
        w.closeWindow();
    }
}
"#;

/// Says what went wrong, in the log and in a desktop notification.
#[derive(Clone)]
pub struct Alerts {
    bus: Connection,
}

impl Alerts {
    pub fn new(bus: Connection) -> Self {
        Self { bus }
    }

    /// voicy couldn't do `what`, e.g. "switch to firefox".
    pub fn failed(&self, what: &str, why: &str) {
        eprintln!("failed to {what}: {why}");
        self.show(Urgency::Normal, &format!("Failed to {what}"), why);
    }

    /// [`Self::failed`], for later: told why once known.
    pub fn on_failure(&self, what: String) -> impl FnOnce(&str) + Send + use<> {
        let alerts = self.clone();
        move |why| alerts.failed(&what, why)
    }

    /// voicy no longer listens: shown until the user closes it.
    pub fn stopped(&self, why: &str) {
        eprintln!("voicy: {why}");
        self.show(Urgency::Critical, "voicy stopped listening", why);
    }

    /// voicy can't tell the user's voice, though it learnt it: shown until the
    /// user closes it.
    pub fn any_voice(&self, why: &str) {
        eprintln!("warning: any voice is obeyed: {why}");
        self.show(
            Urgency::Critical,
            "voicy obeys any voice, not only yours",
            why,
        );
    }

    fn show(&self, urgency: Urgency, summary: &str, body: &str) {
        let text = (summary, &*escaped(body));
        desktop_notification(&self.bus, "dialog-error", text, urgency);
    }
}

/// As the notification specification numbers them.
#[derive(Clone, Copy, PartialEq)]
enum Urgency {
    /// What a command does.
    Low = 0,
    Normal = 1,
    Critical = 2,
}

/// A notification's body is markup.
fn escaped(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

pub struct Notifier {
    bus: Connection,
    /// Told of each on-screen display, to close it; None on another desktop than
    /// Plasma, which gets notifications.
    closer: Option<mpsc::Sender<()>>,
    /// Each command's icon, and what it does.
    shown: Vec<(String, String)>,
}

impl Notifier {
    /// None when notifications are off. `browser` is the default browser's
    /// desktop id, for its icon.
    pub fn new(config: &Config, kwin: &Kwin, browser: Option<&str>) -> Option<Self> {
        if !config.notifications {
            return None;
        }
        let bus = kwin.connection();
        let on_plasma = on_plasma(bus);
        if on_plasma && !is_there(bus, PLASMA) {
            eprintln!("warning: nothing owns {PLASMA} on D-Bus: notifications may not show");
        }
        let shown = (config.commands.iter())
            .map(|command| shown(command, browser))
            .collect();
        Some(Self {
            bus: bus.clone(),
            closer: on_plasma.then(|| closer(kwin.clone())),
            shown,
        })
    }

    /// Command `i` is heard. Says what it does, not only the app.
    pub fn done(&self, i: usize) {
        let (icon, text) = &self.shown[i];
        self.show(icon, text);
    }

    /// Command `i` is heard, too unsure.
    pub fn unsure(&self, i: usize) {
        let (_, text) = &self.shown[i];
        self.show("dialog-question", &format!("{text}?"));
    }

    fn show(&self, icon: &str, text: &str) {
        let Some(closer) = &self.closer else {
            desktop_notification(&self.bus, icon, (text, ""), Urgency::Low);
            return;
        };
        send(
            &self.bus,
            (PLASMA, "/org/kde/osdService"),
            ("org.kde.osdService", "showText"),
            &(icon, text),
        );
        let _ = closer.send(());
    }
}

/// Closes Plasma's on-screen display [`SHOWN_MS`] after the last one, on a thread of
/// its own, which ends with the sender.
fn closer(kwin: Kwin) -> mpsc::Sender<()> {
    let (tx, shown) = mpsc::channel();
    std::thread::spawn(move || {
        while shown.recv().is_ok() {
            // Another one shown meanwhile: wait for that one's time.
            let last = loop {
                if let Err(e) = shown.recv_timeout(Duration::from_millis(SHOWN_MS.into())) {
                    break e;
                }
            };
            if last == RecvTimeoutError::Disconnected {
                return;
            }
            if let Err(e) = kwin.run(CLOSE_OSD) {
                eprintln!("closing the notification: {e}");
            }
        }
    });
    tx
}

/// A command's icon, and its text, or else what its first action does: "Switch to
/// Firefox", with the desktop file's Name and Icon; "Open github.com", with the
/// browser's icon.
fn shown(command: &Command, browser: Option<&str>) -> (String, String) {
    let icon =
        |entry: &str, default: &str| entry_key(entry, "Icon").unwrap_or_else(|| default.into());
    let (icon, action) = match &command.actions[0] {
        Action::Switch(app) => {
            let entry = desktop_entry(app).unwrap_or_default();
            let name = entry_key(&entry, "Name").unwrap_or_else(|| app.clone());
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
        Action::Run(command) => {
            let program = command.split_whitespace().next().unwrap_or_default();
            ("system-run".into(), format!("Run {program}"))
        }
        Action::Keys(chord) => ("input-keyboard".into(), format!("Press {chord}")),
    };
    (icon, command.notification_text.clone().unwrap_or(action))
}

/// The URL's host, without "www.": "github.com".
fn site(url: &str) -> &str {
    let host = config::host(url).unwrap_or(url);
    host.strip_prefix("www.").unwrap_or(host)
}

/// Whether commands show on Plasma's display, not as notifications.
pub fn on_plasma(bus: &Connection) -> bool {
    // Neither is there: Plasma may still be starting.
    is_there(bus, PLASMA) || !is_there(bus, NOTIFICATIONS)
}

/// [`has_owner`], an error meaning no.
pub fn is_there(bus: &Connection, name: &str) -> bool {
    has_owner(bus, name).unwrap_or(false)
}

/// Whether a client owns `name` on the bus.
pub fn has_owner(bus: &Connection, name: &str) -> zbus::Result<bool> {
    let reply = zbus::block_on(bus.call_method(
        Some("org.freedesktop.DBus"),
        "/org/freedesktop/DBus",
        Some("org.freedesktop.DBus"),
        "NameHasOwner",
        &(name,),
    ))?;
    reply.body().deserialize()
}

fn desktop_notification(
    bus: &Connection,
    icon: &str,
    (summary, body): (&str, &str),
    urgency: Urgency,
) {
    let no_actions: &[&str] = &[];
    let brief = urgency == Urgency::Low;
    let hints = HashMap::from([
        ("urgency", Value::from(urgency as u8)),
        // Out of the history.
        ("transient", Value::from(brief)),
    ]);
    // -1: the server chooses how long to show it.
    let timeout = if brief { i32::from(SHOWN_MS) } else { -1 };
    send(
        bus,
        (NOTIFICATIONS, "/org/freedesktop/Notifications"),
        (NOTIFICATIONS, "Notify"),
        &(
            "voicy", 0_u32, icon, summary, body, no_actions, hints, timeout,
        ),
    );
}

/// Calls a D-Bus method, without waiting for its reply.
fn send<B>(
    bus: &Connection,
    (destination, path): (&str, &str),
    (interface, method): (&str, &str),
    body: &B,
) where
    B: serde::Serialize + zbus::zvariant::DynamicType,
{
    let sent = || {
        let message = zbus::Message::method_call(path, method)?
            .destination(destination)?
            .interface(interface)?
            .with_flags(zbus::message::Flags::NoReplyExpected)?
            .build(body)?;
        zbus::block_on(bus.send(&message))
    };
    if let Err(e) = sent() {
        eprintln!("notification: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command(action: Action) -> Command {
        Command {
            trigger: vec!["git hub".into()],
            actions: vec![action],
            min_confidence: None,
            notification_text: None,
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
        let switch = Action::Switch("voicy-test-no-such-app".into());
        // No desktop file: its id, and a generic icon.
        assert_eq!(
            shown(&command(switch), None),
            (
                "application-x-executable".into(),
                "Switch to voicy-test-no-such-app".into()
            )
        );
    }

    #[test]
    fn an_error_is_not_markup() {
        assert_eq!(escaped("a <b> && c"), "a &lt;b&gt; &amp;&amp; c");
    }

    #[test]
    fn a_shell_command_shows_its_program() {
        let command = command(Action::Run("murmure --transcription".into()));
        assert_eq!(shown(&command, None).1, "Run murmure");
    }

    #[test]
    fn a_command_shows_its_own_text() {
        let mut command = command(Action::Open("https://github.com".into()));
        command.notification_text = Some("My code".into());
        assert_eq!(
            shown(&command, None),
            ("internet-web-browser".into(), "My code".into())
        );
    }
}
