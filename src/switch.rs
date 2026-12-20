//! Raise an app's window on KDE Plasma 6, or launch the app.
//!
//! Like `ww`: KWin runs a one-shot script, loaded over D-Bus, that activates the
//! app's most recent window, or cycles its windows when one is already active.
//! KWin scripts cannot run commands, so when there is no window the script calls
//! back voicy over D-Bus, and voicy has Plasma launch the app.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

use zbus::Connection;
use zbus::connection::Builder;

use crate::kwin::Kwin;
use crate::notify::{self, Alerts};
use crate::sys;

/// Owned by the one voicy that runs.
const NAME: &str = "com.tomsquest.voicy";
const OBJECT: &str = "/com/tomsquest/voicy";
const INTERFACE: &str = "com.tomsquest.voicy.Launcher";

/// How long an app has to come to the front, launch included.
const TO_FRONT: Duration = Duration::from_secs(5);
const ASK_AGAIN: Duration = Duration::from_millis(15);

pub struct Switcher {
    kwin: Kwin,
}

/// What the KWin script calls back, and `voicy status` asks.
#[derive(Default)]
struct Launcher {
    listening: bool,
}

#[zbus::interface(name = "com.tomsquest.voicy.Launcher")]
impl Launcher {
    #[zbus(property)]
    fn listening(&self) -> bool {
        self.listening
    }

    #[expect(clippy::unused_self, reason = "zbus calls it on the served object")]
    fn launch(&self, desktop_id: String, #[zbus(connection)] bus: &Connection) {
        let alerts = Alerts::new(bus.clone());
        // Away from the thread that reads the bus.
        std::thread::spawn(move || launch(&desktop_id, &alerts));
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
            .serve_at(OBJECT, Launcher::default())?
            .name(NAME)?
            // zbus's defaults would take the name from the voicy that runs.
            .allow_name_replacements(false)
            .replace_existing_names(false)
            .build()
            .await
    })
    .map_err(|e| match e {
        zbus::Error::NameTaken => "already running. To stop it: Quit in its tray icon's menu, \
                                   or `voicy stop` if it is the service"
            .into(),
        e => format!("session D-Bus: {e}"),
    })
}

/// Tells `voicy status`, on the [`session_bus`], whether voicy listens.
pub fn set_listening(bus: &Connection, listening: bool) {
    let launcher = zbus::block_on(bus.object_server().interface::<_, Launcher>(OBJECT));
    if let Ok(launcher) = launcher {
        zbus::block_on(launcher.get_mut()).listening = listening;
    }
}

/// Whether the voicy that runs, the service or not, listens; None if none runs.
pub fn listening() -> Result<Option<bool>, String> {
    zbus::block_on(Connection::session())
        .and_then(|bus| listening_on(&bus))
        .map_err(|e| match e {
            zbus::Error::FDO(e) if matches!(*e, zbus::fdo::Error::UnknownProperty(_)) => {
                "another version of voicy runs: quit it, or run `voicy install`".into()
            }
            e => format!("session D-Bus: {e}"),
        })
}

fn listening_on(bus: &Connection) -> zbus::Result<Option<bool>> {
    if !notify::has_owner(bus, NAME)? {
        return Ok(None);
    }
    zbus::block_on(async {
        let voicy = zbus::Proxy::new(bus, NAME, OBJECT, INTERFACE).await?;
        voicy.get_property("Listening").await.map(Some)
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
        let class = wm_class(desktop_id, class);
        let script = script(desktop_id, &class, self.kwin.me()?, switching);
        self.kwin.run(&script)
    }

    /// Waits for a window of the app to be in front; an error if none comes:
    /// keys would go to another app.
    pub fn wait_for_front(&self, desktop_id: &str, class: Option<&str>) -> Result<(), String> {
        let class = wm_class(desktop_id, class);
        let asked = Instant::now();
        while !self.in_front(desktop_id, &class)? {
            if asked.elapsed() > TO_FRONT {
                return Err(format!("not in front after {} s", TO_FRONT.as_secs()));
            }
            std::thread::sleep(ASK_AGAIN);
        }
        Ok(())
    }

    fn in_front(&self, desktop_id: &str, class: &str) -> Result<bool, String> {
        self.kwin.ask(&format!(
            "[workspace.activeWindow].some((w) => w && {})",
            is_app(desktop_id, class)
        ))
    }
}

/// The app's window class: `class`, else the desktop file's, else its id.
fn wm_class(desktop_id: &str, class: Option<&str>) -> String {
    class
        .map(String::from)
        .or_else(|| entry_key(&desktop_entry(desktop_id)?, "StartupWMClass"))
        .unwrap_or_else(|| desktop_id.into())
}

/// A string, for JavaScript.
fn js(text: &str) -> String {
    serde_json::Value::from(text).to_string()
}

/// Whether the window `w` is the app's, in JavaScript.
fn is_app(desktop_id: &str, wm_class: &str) -> String {
    format!(
        "(w.desktopFileName === {} || w.resourceClass === {})",
        js(desktop_id),
        js(wm_class)
    )
}

/// The one-shot KWin script for one app. `voicy` is voicy's D-Bus name.
/// Without `switching`, it only raises the app's most recent window.
fn script(desktop_id: &str, wm_class: &str, voicy: &str, switching: bool) -> String {
    let (id, voicy, is_app) = (js(desktop_id), js(voicy), is_app(desktop_id, wm_class));
    format!(
        r#"// Bottom to top: the last one is the most recently active.
const windows = Array.from(workspace.stackingOrder).filter(
    (w) => w.normalWindow && {is_app},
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
fn launch(desktop_id: &str, alerts: &Alerts) {
    let what = format!("launch {desktop_id}");
    // kstart never exits when it finds no such app.
    let launched = if desktop_file(desktop_id).is_none() {
        Err(format!("no desktop file {desktop_id}.desktop"))
    } else {
        sys::spawn_quiet(
            Command::new("kstart").args(["--application", desktop_id]),
            alerts.on_failure(what.clone()),
        )
    };
    if let Err(message) = launched {
        alerts.failed(&what, &message);
    }
}

/// The app's desktop file, read: [`entry_key`] finds its keys.
pub fn desktop_entry(desktop_id: &str) -> Option<String> {
    std::fs::read_to_string(desktop_file(desktop_id)?).ok()
}

/// The apps a menu shows: each one's desktop file id and name, by name.
pub fn apps() -> Vec<(String, String)> {
    let mut apps = BTreeMap::new();
    for dir in application_dirs() {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let file = entry.file_name();
            let Some(id) = file.to_str().and_then(|file| file.strip_suffix(".desktop")) else {
                continue;
            };
            // The user's file hides the system's, even when it hides the app.
            apps.entry(id.to_owned())
                .or_insert_with(|| std::fs::read_to_string(entry.path()).unwrap_or_default());
        }
    }
    let mut apps: Vec<_> = apps
        .into_iter()
        .filter(|(_, text)| {
            ["NoDisplay", "Hidden"]
                .iter()
                .all(|key| entry_key(text, key).as_deref() != Some("true"))
        })
        .filter_map(|(id, text)| Some((id, entry_key(&text, "Name")?)))
        .collect();
    apps.sort_by_key(|(_, name)| name.to_lowercase());
    apps
}

/// The apps whose id or name holds `part`, case ignored.
pub fn matching<'a>(apps: &'a [(String, String)], part: &str) -> Vec<&'a (String, String)> {
    let part = part.to_lowercase();
    apps.iter()
        .filter(|(id, name)| {
            !part.is_empty()
                && (name.to_lowercase().contains(&part) || id.to_lowercase().contains(&part))
        })
        .collect()
}

/// `<id>.desktop`, in the XDG data dirs, the user's first.
fn desktop_file(desktop_id: &str) -> Option<PathBuf> {
    application_dirs()
        .into_iter()
        .map(|dir| dir.join(format!("{desktop_id}.desktop")))
        .find(|path| path.is_file())
}

fn application_dirs() -> Vec<PathBuf> {
    let system = std::env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|dirs| !dirs.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    std::iter::once(sys::xdg_dir("XDG_DATA_HOME", ".local/share"))
        .chain(system.split(':').map(PathBuf::from))
        .map(|dir| dir.join("applications"))
        .collect()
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
    use std::future::poll_fn;
    use std::io::{BufRead as _, BufReader};
    use std::pin::Pin;
    use std::process::{Child, Stdio};

    use zbus::export::futures_core::Stream as _;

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
    fn tells_whether_it_listens() {
        let bus = PrivateBus::start();
        let asker = zbus::block_on(Builder::address(bus.address.as_str()).unwrap().build());
        let asker = asker.unwrap();
        assert_eq!(listening_on(&asker), Ok(None));
        let voicy = bus.connect().unwrap();
        for listening in [false, true, false] {
            set_listening(&voicy, listening);
            assert_eq!(listening_on(&asker), Ok(Some(listening)));
        }
    }

    #[test]
    fn an_app_without_a_desktop_file_is_notified() {
        let bus = PrivateBus::start();
        let desktop = zbus::block_on(async {
            Builder::address(bus.address.as_str())?
                .name("org.freedesktop.Notifications")?
                .build()
                .await
        })
        .unwrap();
        let mut received = zbus::MessageStream::from(&desktop);
        let _voicy = bus.connect().unwrap();
        // As the KWin script does.
        zbus::block_on(desktop.call_method(
            Some(NAME),
            OBJECT,
            Some(INTERFACE),
            "Launch",
            &"voicy-test-no-such-app",
        ))
        .unwrap();
        let (tx, notify) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut next = || zbus::block_on(poll_fn(|cx| Pin::new(&mut received).poll_next(cx)));
            while let Some(Ok(message)) = next() {
                if message.header().member().is_some_and(|m| m == "Notify") {
                    let _ = tx.send(message);
                }
            }
        });
        let notify = notify.recv_timeout(Duration::from_secs(5)).unwrap();
        let body = notify.body();
        let fields: zbus::zvariant::Structure = body.deserialize().unwrap();
        let text = |i: usize| fields.fields()[i].downcast_ref::<&str>().unwrap();
        assert_eq!(text(3), "Failed to launch voicy-test-no-such-app");
        assert_eq!(text(4), "no desktop file voicy-test-no-such-app.desktop");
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
