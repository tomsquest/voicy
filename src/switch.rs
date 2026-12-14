//! Raise an app's window on KDE Plasma 6, or launch the app.
//!
//! Like `ww`: KWin runs a one-shot script, loaded over D-Bus, that activates the
//! app's most recent window, or cycles its windows when one is already active.
//! KWin scripts cannot run commands, so when there is no window the script calls
//! back voicy over D-Bus, and voicy has Plasma launch the app.

use std::path::PathBuf;
use std::process::Command;

use zbus::Connection;

use crate::sys;

const OBJECT: &str = "/org/voicy";
const INTERFACE: &str = "org.voicy.Launcher";

pub struct Switcher {
    connection: Connection,
    scripts: PathBuf,
}

/// What the KWin script calls back.
struct Launcher;

#[zbus::interface(name = "org.voicy.Launcher")]
impl Launcher {
    #[expect(clippy::unused_self, reason = "zbus calls it on the served object")]
    fn launch(&self, desktop_id: &str) {
        if let Err(message) = launch(desktop_id) {
            eprintln!("launching {desktop_id}: {message}");
        }
    }
}

/// Connects to the session bus, where the KWin script will call back.
pub fn session_bus() -> Result<Connection, String> {
    zbus::block_on(async {
        zbus::connection::Builder::session()?
            .serve_at(OBJECT, Launcher)?
            .build()
            .await
    })
    .map_err(|e| format!("session D-Bus: {e}"))
}

impl Switcher {
    /// Switches over `connection`, from [`session_bus`].
    pub fn new(connection: Connection) -> Result<Self, String> {
        Ok(Self {
            connection,
            scripts: sys::runtime_dir()?,
        })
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
        let name = script_name(desktop_id);
        let me = self.connection.unique_name().ok_or("no D-Bus name")?;
        let wm_class =
            desktop_entry(desktop_id).and_then(|text| entry_key(&text, "StartupWMClass"));
        let class = class.or(wm_class.as_deref()).unwrap_or(desktop_id);
        let path = self.scripts.join(format!("{name}.js"));
        let temp = path.with_extension("js.tmp");
        std::fs::write(&temp, script(&name, desktop_id, class, me.as_str(), switching))
            .and_then(|()| std::fs::rename(&temp, &path)) // KWin may be reading the last one
            .map_err(sys::at(&path))?;
        let path = path.to_str().ok_or("XDG_RUNTIME_DIR isn't UTF-8")?;

        zbus::block_on(async {
            // A script of this name may still be loaded, left by a run that
            // failed: KWin wouldn't load another.
            self.scripting("unloadScript", &(&name,)).await?;
            let id: i32 = self
                .scripting("loadScript", &(path, &name))
                .await?
                .body()
                .deserialize()?;
            if id == -1 {
                return Err(zbus::Error::Failure("KWin won't load the script".into()));
            }
            let script = format!("/Scripting/Script{id}");
            let kwin = Some("org.kde.KWin");
            self.connection
                .call_method(
                    kwin,
                    script.as_str(),
                    Some("org.kde.kwin.Script"),
                    "run",
                    &(),
                )
                .await?;
            Ok(())
        })
        .map_err(|e| format!("KWin: {e}"))
    }

    async fn scripting<B>(&self, method: &str, body: &B) -> zbus::Result<zbus::Message>
    where
        B: serde::Serialize + zbus::zvariant::DynamicType,
    {
        self.connection
            .call_method(
                Some("org.kde.KWin"),
                "/Scripting",
                Some("org.kde.kwin.Scripting"),
                method,
                body,
            )
            .await
    }
}

/// A KWin script name, from characters any desktop id is safe with.
fn script_name(desktop_id: &str) -> String {
    let safe: String = desktop_id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    format!("voicy-{safe}")
}

/// The one-shot KWin script for one app. `voicy` is voicy's D-Bus name.
/// Without `switching`, it only raises the app's most recent window.
fn script(name: &str, desktop_id: &str, wm_class: &str, voicy: &str, switching: bool) -> String {
    let js = |s: &str| serde_json::Value::from(s).to_string();
    let (name, id, class, voicy) = (js(name), js(desktop_id), js(wm_class), js(voicy));
    format!(
        r#"// One-shot: unload this script once it has run.
callDBus("org.kde.KWin", "/Scripting", "org.kde.kwin.Scripting", "unloadScript", {name});

// Bottom to top: the last one is the most recently active.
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
    use super::*;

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
    fn script_names_are_safe() {
        assert_eq!(script_name("GitHub Copilot"), "voicy-GitHub_Copilot");
        assert_eq!(
            script_name("com.anthropic.Claude"),
            "voicy-com_anthropic_Claude"
        );
    }

    #[test]
    fn script_quotes_what_it_is_given() {
        let js = script("voicy-x", r#"a"b"#, "github", ":1.42", true);
        assert!(js.contains(r#"w.desktopFileName === "a\"b""#));
        assert!(js.contains(r#"w.resourceClass === "github""#));
        assert!(js.contains(
            r#"callDBus(":1.42", "/org/voicy", "org.voicy.Launcher", "Launch", "a\"b")"#
        ));
        assert!(js.contains("const switching = true;"));
        // Raising only: kde-open starts the browser if needed, not KWin.
        assert!(script("voicy-x", "x", "x", ":1.42", false).contains("const switching = false;"));
    }
}
