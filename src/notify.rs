//! What voicy shows when it hears a command, or almost one: Plasma's
//! on-screen display, as for the volume, or a desktop notification.
//!
//! Neither waits: their D-Bus calls expect no reply, so a failure shows
//! nowhere; voicy checks, when it starts listening, that something answers.
//! A desktop notification expires by itself, after `duration`. Plasma has no
//! setting for its display: voicy has `KWin` close it.
//!
//! Errors are always desktop notifications: there is more to read, and they
//! stay in the history.

use std::collections::HashMap;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

use zbus::Connection;
use zbus::zvariant::Value;

use crate::config::{self, Action, Command, Config, Notification, NotificationKind};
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
        let hints = HashMap::from([("urgency", Value::from(urgency as u8))]);
        let sent = desktop_notification(
            &self.bus,
            "dialog-error",
            (summary, &escaped(body)),
            hints,
            SERVER_DURATION,
        );
        if let Err(e) = sent {
            eprintln!("notification: {e}");
        }
    }
}

/// As the notification specification numbers them.
#[derive(Clone, Copy)]
enum Urgency {
    Low = 0,
    Normal = 1,
    Critical = 2,
}

/// The notification server chooses how long to show it.
const SERVER_DURATION: i32 = -1;

/// A notification's body is markup.
fn escaped(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

pub struct Notifier {
    bus: Connection,
    /// Told when voicy must close each on-screen display; None when Plasma
    /// does.
    closer: mpsc::Sender<Option<Duration>>,
    /// Each command's.
    shown: Vec<Shown>,
}

struct Shown {
    icon: String,
    /// What the command does.
    text: String,
    how: Notification,
}

impl Notifier {
    /// As the config asks, on `kwin`'s bus; none when notifications are off.
    /// `browser` is the default browser's desktop id, for its icon.
    pub fn new(config: &Config, kwin: &Kwin, browser: Option<&str>) -> Option<Self> {
        let shown: Vec<Shown> = config
            .commands
            .iter()
            .map(|command| {
                let (icon, text) = shown(command, browser);
                let how = config.notification(command);
                Shown { icon, text, how }
            })
            .collect();
        if !shown.iter().any(|shown| shown.how.enabled) {
            return None;
        }
        let bus = kwin.connection();
        for kind in [NotificationKind::Kde, NotificationKind::Freedesktop] {
            let service = service(kind);
            if config.shows(kind) && !has_owner(bus, service).unwrap_or(false) {
                eprintln!("warning: nothing owns {service} on D-Bus: notifications may not show");
            }
        }
        Some(Self {
            bus: bus.clone(),
            closer: closer(kwin.clone()),
            shown,
        })
    }

    /// Command `i` is heard. Says what it does, not only the app.
    pub fn done(&self, i: usize) {
        let Shown { icon, text, how } = &self.shown[i];
        self.show(how, icon, text);
    }

    /// Command `i` is heard, too unsure.
    pub fn unsure(&self, i: usize) {
        let Shown { text, how, .. } = &self.shown[i];
        self.show(how, "dialog-question", &format!("{text}?"));
    }

    fn show(&self, how: &Notification, icon: &str, text: &str) {
        if !how.enabled {
            return;
        }
        let sent = match how.kind {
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
                    ("urgency", Value::from(Urgency::Low as u8)),
                ]);
                let timeout = i32::try_from(how.duration.as_millis()).unwrap_or(i32::MAX);
                desktop_notification(&self.bus, icon, (text, ""), hints, timeout)
            }
        };
        if let Err(e) = sent {
            eprintln!("notification: {e}");
        }
        if how.kind == NotificationKind::Kde {
            let close = (how.duration < PLASMA_DURATION).then_some(how.duration);
            let _ = self.closer.send(close);
        }
    }
}

/// Closes Plasma's on-screen display some time after the last one shown, on a
/// thread of its own, which ends with the sender.
fn closer(kwin: Kwin) -> mpsc::Sender<Option<Duration>> {
    let (tx, shown) = mpsc::channel();
    std::thread::spawn(move || {
        while let Ok(mut close) = shown.recv() {
            // Another one shown meanwhile: wait for that one's time.
            while let Some(after) = close {
                match shown.recv_timeout(after) {
                    Ok(next) => close = next,
                    Err(RecvTimeoutError::Timeout) => {
                        if let Err(e) = kwin.run(CLOSE_OSD) {
                            eprintln!("closing the notification: {e}");
                        }
                        break;
                    }
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
        }
    });
    tx
}

/// A command's icon, and its text, by default what its first action does:
/// "Switch to Firefox", with the desktop file's Name and Icon; "Open
/// github.com", with the browser's icon.
fn shown(command: &Command, browser: Option<&str>) -> (String, String) {
    let icon =
        |entry: &str, default: &str| entry_key(entry, "Icon").unwrap_or_else(|| default.into());
    let (icon, text) = match &command.actions[0] {
        Action::Switch { app, .. } => {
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
        Action::Wait(_) => ("chronometer".into(), "Wait".into()),
    };
    (icon, command.notification.text.clone().unwrap_or(text))
}

/// The URL's host, without "www.": "github.com".
fn site(url: &str) -> &str {
    let host = config::host(url).unwrap_or(url);
    host.strip_prefix("www.").unwrap_or(host)
}

/// What shows notifications of this kind, on D-Bus.
pub fn service(kind: NotificationKind) -> &'static str {
    match kind {
        NotificationKind::Kde => PLASMA,
        NotificationKind::Freedesktop => NOTIFICATIONS,
    }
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
    hints: HashMap<&str, Value<'_>>,
    timeout: i32,
) -> zbus::Result<()> {
    let no_actions: &[&str] = &[];
    send(
        bus,
        (NOTIFICATIONS, "/org/freedesktop/Notifications"),
        (NOTIFICATIONS, "Notify"),
        &(
            "voicy", 0_u32, icon, summary, body, no_actions, hints, timeout,
        ),
    )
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
            trigger: vec!["git hub".into()],
            actions: vec![action],
            min_confidence: None,
            listen: config::CommandListen::default(),
            notification: config::CommandNotification::default(),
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
    fn a_command_may_have_its_own_text() {
        let mut command = command(Action::Run("murmure --transcription".into()));
        assert_eq!(shown(&command, None).1, "Run murmure");
        command.notification.text = Some("Dictate".into());
        assert_eq!(shown(&command, None).1, "Dictate");
    }
}
