//! Raise an app's window on KDE Plasma 6, or launch the app.
//!
//! Like `ww`: KWin runs a one-shot script, loaded over D-Bus, that activates the
//! app's most recent window, or cycles its windows when one is already active.
//! KWin scripts cannot run commands, so when there is no window the script calls
//! back voicy over D-Bus, and voicy has Plasma launch the app.

use std::path::PathBuf;
use std::process::Command;

use zbus::Connection;
use zbus::connection::Builder;

use crate::kwin::Kwin;
use crate::sys;

/// Owned by the one voicy that runs.
const NAME: &str = "com.tomsquest.voicy";
const OBJECT: &str = "/com/tomsquest/voicy";
const INTERFACE: &str = "com.tomsquest.voicy.Launcher";

pub struct Switcher {
    kwin: Kwin,
}

/// What the KWin script calls back.
struct Launcher;

#[zbus::interface(name = "com.tomsquest.voicy.Launcher")]
impl Launcher {
    #[expect(clippy::unused_self, reason = "zbus calls it on the served object")]
    fn launch(&self, desktop_id: &str) {
        if let Err(message) = launch(desktop_id) {
            eprintln!("launching {desktop_id}: {message}");
        }
    }
}

/// Connects to the session bus, where the KWin script will call back. Fails
/// if another voicy runs: the connection holds [`NAME`] until it closes.
pub fn session_bus() -> Result<Connection, String> {
    connect(Builder::session())
}

fn connect(builder: zbus::Result<Builder<'_>>) -> Result<Connection, String> {
    zbus::block_on(async {
        builder?
            .serve_at(OBJECT, Launcher)?
            .name(NAME)?
            // zbus's defaults would take the name from the voicy that runs.
            .allow_name_replacements(false)
            .replace_existing_names(false)
            .build()
            .await
    })
    .map_err(|e| match e {
        zbus::Error::NameTaken => "already running. To stop it: Quit in its tray icon's menu, \
                                   or `systemctl --user stop voicy` if it is the service"
            .into(),
        e => format!("session D-Bus: {e}"),
    })
}

impl Switcher {
    /// Switches through `kwin`, on the [`session_bus`].
    pub fn new(kwin: Kwin) -> Self {
        Self { kwin }
    }

    /// Raises the app's window, or cycles its windows, or launches it. Its
    /// windows are those of the desktop id, or of `class`, by default the
    /// desktop file's `StartupWMClass`.
    pub fn switch(&self, desktop_id: &str, class: Option<&str>) -> Result<(), String> {
        self.run(desktop_id, class, true)
    }

    /// Raises the app's most recent window, if it has one; nothing else.
    pub fn raise(&self, desktop_id: &str) -> Result<(), String> {
        self.run(desktop_id, None, false)
    }

    /// `switching`: cycle the app's windows, or launch it; else only raise.
    fn run(&self, desktop_id: &str, class: Option<&str>, switching: bool) -> Result<(), String> {
        let me = self
            .kwin
            .connection()
            .unique_name()
            .ok_or("no D-Bus name")?;
        let wm_class =
            desktop_entry(desktop_id).and_then(|text| entry_key(&text, "StartupWMClass"));
        let class = class.or(wm_class.as_deref()).unwrap_or(desktop_id);
        let script = script(desktop_id, class, me.as_str(), switching);
        self.kwin.run(desktop_id, &script)
    }
}

/// The one-shot KWin script for one app. `voicy` is voicy's D-Bus name.
/// Without `switching`, it only raises the app's most recent window.
fn script(desktop_id: &str, wm_class: &str, voicy: &str, switching: bool) -> String {
    let js = |s: &str| serde_json::Value::from(s).to_string();
    let (id, class, voicy) = (js(desktop_id), js(wm_class), js(voicy));
    format!(
        r#"// Bottom to top: the last one is the most recently active.
const windows = Array.from(workspace.stackingOrder).filter(
    (w) => w.normalWindow && (w.desktopFileName === {id} || w.resourceClass === {class}),
);
const switching = {switching};
if (windows.length === 0) {{
    if (switching) {{
        callDBus({voicy}, "{OBJECT}", "{INTERFACE}", "Launch", {id});
    }}
}} else {{
    // Already in the app: cycle, by raising the window at the bottom.
    const inApp = switching && windows.includes(workspace.activeWindow);
    workspace.activeWindow = inApp ? windows[0] : windows[windows.length - 1];
}}
"#
    )
}

/// Has Plasma start the app, as its launcher does: in a systemd scope of its
/// own, so that it outlives voicy, with what the desktop file asks for.
fn launch(desktop_id: &str) -> Result<(), String> {
    // kstart never exits when it finds no such app.
    desktop_file(desktop_id).ok_or("no desktop file")?;
    sys::spawn(Command::new("kstart").args(["--application", desktop_id]))
}

/// The app's desktop file, read: [`entry_key`] finds its keys.
pub fn desktop_entry(desktop_id: &str) -> Option<String> {
    std::fs::read_to_string(desktop_file(desktop_id)?).ok()
}

/// `<id>.desktop`, in the XDG data dirs, the user's first.
fn desktop_file(desktop_id: &str) -> Option<PathBuf> {
    let system = std::env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|dirs| !dirs.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    std::iter::once(sys::xdg_dir("XDG_DATA_HOME", ".local/share"))
        .chain(system.split(':').map(PathBuf::from))
        .map(|dir| {
            dir.join("applications")
                .join(format!("{desktop_id}.desktop"))
        })
        .find(|path| path.is_file())
}

/// `key`, from a desktop file's [Desktop Entry] group.
pub fn entry_key(text: &str, key: &str) -> Option<String> {
    let mut in_main_group = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            in_main_group = line == "[Desktop Entry]";
        } else if in_main_group
            && let Some((name, value)) = line.split_once('=')
            && name.trim() == key
        {
            return Some(value.trim().to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead as _, BufReader};
    use std::process::{Child, Stdio};

    use super::*;

    /// A bus of the test's own, never the session's.
    struct PrivateBus {
        daemon: Child,
        address: String,
    }

    impl PrivateBus {
        fn start() -> Self {
            let mut daemon = Command::new("dbus-daemon")
                .args(["--session", "--nofork", "--print-address"])
                .stdout(Stdio::piped())
                .spawn()
                .expect("dbus-daemon");
            let mut address = String::new();
            BufReader::new(daemon.stdout.take().unwrap())
                .read_line(&mut address)
                .unwrap();
            Self {
                daemon,
                address: address.trim().into(),
            }
        }

        fn connect(&self) -> Result<Connection, String> {
            connect(Builder::address(self.address.as_str()))
        }
    }

    impl Drop for PrivateBus {
        fn drop(&mut self) {
            let _ = self.daemon.kill();
            let _ = self.daemon.wait();
        }
    }

    #[test]
    fn a_single_voicy_runs() {
        let bus = PrivateBus::start();
        let first = bus.connect().unwrap();
        let refused = bus.connect().unwrap_err();
        assert!(refused.starts_with("already running"), "{refused}");
        zbus::block_on(first.close()).unwrap();
        assert!(bus.connect().is_ok());
    }

    #[test]
    fn keys_are_read_from_the_main_group() {
        let wm_class = |text| entry_key(text, "StartupWMClass");
        let desktop = "[Desktop Entry]\nName=Firefox\nExec=firefox %u\nStartupWMClass=firefox\n\n\
                       [Desktop Action new-window]\nStartupWMClass=other\n";
        assert_eq!(wm_class(desktop).as_deref(), Some("firefox"));
        assert_eq!(wm_class("[Desktop Action a]\nStartupWMClass=other\n"), None);
        assert_eq!(wm_class("[Desktop Entry]\nName=App\n"), None);
        assert_eq!(entry_key(desktop, "Name").as_deref(), Some("Firefox"));
    }

    #[test]
    fn script_quotes_what_it_is_given() {
        let js = script(r#"a"b"#, "github", ":1.42", true);
        assert!(js.contains(r#"w.desktopFileName === "a\"b""#));
        assert!(js.contains(r#"w.resourceClass === "github""#));
        assert!(js.contains(
            r#"callDBus(":1.42", "/com/tomsquest/voicy", "com.tomsquest.voicy.Launcher", "Launch", "a\"b")"#
        ));
        assert!(js.contains("const switching = true;"));
        // Raising only: kde-open starts the browser if needed, not KWin.
        assert!(script("x", "x", ":1.42", false).contains("const switching = false;"));
    }
}
