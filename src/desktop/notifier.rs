//! What voicy shows when it hears a command, or almost one: on Plasma's on-screen
//! display, as for the volume, or on another desktop, as a notification.

use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

use zbus::Connection;

use crate::config::{self, Action, Command, Config};
use crate::desktop::apps::App;
use crate::desktop::bus::{self, BRIEF_MS, NOTIFICATIONS, PLASMA, Urgency, is_there};
use crate::desktop::icons;
use crate::desktop::kwin::Kwin;
use crate::sys::{files, warn};

/// Plasma would keep a command on display for 1.8 s, and has no setting for it:
/// voicy has `KWin` close it. A volume change just after a command shows in the same
/// display, and may be closed early too.
const CLOSE_OSD: &str = r#"
for (const w of workspace.stackingOrder) {
    if (w.onScreenDisplay && w.resourceClass === "org.kde.plasmashell") {
        w.closeWindow();
    }
}
"#;

/// Red, as nothing is done. voicy's own: the theme's "dialog-question" may be green
/// (Papirus), as if all went well.
const UNSURE: &str = include_str!("icons/voicy-unsure.svg");

pub struct Notifier {
    bus: Connection,
    /// Told of each on-screen display, to close it; None on another desktop than
    /// Plasma, which gets notifications.
    closer: Option<mpsc::Sender<()>>,
    /// Each command's icon, and what it does.
    shown: Vec<(String, String)>,
    unsure_icon: String,
}

impl Notifier {
    /// None when notifications are off. `browser` is the default browser's
    /// desktop id, for its icon.
    pub fn new(
        config: &Config,
        bus: &Connection,
        kwin: &Kwin,
        browser: Option<&str>,
    ) -> Option<Self> {
        if !config.notifications {
            return None;
        }
        let on_plasma = on_plasma(bus);
        if on_plasma && !is_there(bus, PLASMA) {
            warn(format_args!(
                "nothing owns {PLASMA} on D-Bus: notifications may not show"
            ));
        }
        let shown = (config.commands.iter())
            .map(|command| shown(command, browser))
            .collect();
        Some(Self {
            bus: bus.clone(),
            closer: on_plasma.then(|| closer(kwin.clone())),
            shown,
            unsure_icon: unsure_icon().unwrap_or_else(|message| {
                warn(format_args!("voicy's icon won't show: {message}"));
                "dialog-error".into()
            }),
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
        self.show(&self.unsure_icon, &format!("{text}?"));
    }

    fn show(&self, icon: &str, text: &str) {
        let Some(closer) = &self.closer else {
            bus::notify(&self.bus, icon, (text, ""), Urgency::Low);
            return;
        };
        bus::send(
            &self.bus,
            (PLASMA, "/org/kde/osdService"),
            ("org.kde.osdService", "showText"),
            &(icon, text),
        );
        let _ = closer.send(());
    }
}

/// Writes [`UNSURE`] where the desktop can read it, and returns its URL.
fn unsure_icon() -> Result<String, String> {
    let dir = files::runtime_dir()?.join("icons");
    let name = icons::write(&dir, "voicy-unsure", UNSURE)?;
    // Plasma adds "-rtl" to any icon, in a language written right to left.
    files::write(&dir.join(format!("{name}.svg-rtl")), UNSURE)?;
    Ok(format!("file://{}/{name}.svg", dir.display()))
}

/// Closes Plasma's on-screen display [`BRIEF_MS`] after the last one, on a thread of
/// its own, which ends with the sender.
fn closer(kwin: Kwin) -> mpsc::Sender<()> {
    let (tx, shown) = mpsc::channel();
    std::thread::spawn(move || {
        while shown.recv().is_ok() {
            // Another one shown meanwhile: wait for that one's time.
            let last = loop {
                if let Err(e) = shown.recv_timeout(Duration::from_millis(BRIEF_MS.into())) {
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
    let icon = |app: Option<&App>, default: &str| -> String {
        app.and_then(App::icon).unwrap_or(default).into()
    };
    let (icon, action) = match &command.actions[0] {
        Action::Switch(id) => {
            let app = App::find(id);
            let name = app.as_ref().and_then(App::name).unwrap_or(id);
            (
                icon(app.as_ref(), "application-x-executable"),
                format!("Switch to {name}"),
            )
        }
        Action::Open(url) => (
            icon(browser.and_then(App::find).as_ref(), "internet-web-browser"),
            format!("Open {}", site(url)),
        ),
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
