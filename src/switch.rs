//! Raise an app's window on KDE Plasma 6, or launch the app.
//!
//! Like `ww`: KWin runs a one-shot script, loaded over D-Bus, that activates the
//! app's most recent window, or cycles its windows when one is already active.
//! KWin scripts cannot run commands, so when there is no window the script calls
//! back voicy over D-Bus, and voicy launches the app from its desktop file.

use std::os::unix::process::CommandExt as _;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use zbus::Connection;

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

impl Switcher {
    /// Connects to the session bus, where the KWin script will call back.
    pub fn connect() -> Result<Self, String> {
        let connection = zbus::block_on(async {
            zbus::connection::Builder::session()?
                .serve_at(OBJECT, Launcher)?
                .build()
                .await
        })
        .map_err(|e| format!("session D-Bus: {e}"))?;
        let runtime = std::env::var_os("XDG_RUNTIME_DIR").ok_or("XDG_RUNTIME_DIR isn't set")?;
        let scripts = PathBuf::from(runtime).join("voicy");
        std::fs::create_dir_all(&scripts).map_err(|e| format!("{}: {e}", scripts.display()))?;
        Ok(Self {
            connection,
            scripts,
        })
    }

    /// Raises the app's window, or cycles its windows, or launches it. Its
    /// windows are those of the desktop id, or of `class`, by default the
    /// desktop file's `StartupWMClass`.
    pub fn switch(&self, desktop_id: &str, class: Option<&str>) -> Result<(), String> {
        let name = script_name(desktop_id);
        let me = self.connection.unique_name().ok_or("no D-Bus name")?;
        let entry = DesktopEntry::find(desktop_id);
        let class = class
            .or_else(|| entry.as_ref().and_then(|e| e.wm_class.as_deref()))
            .unwrap_or(desktop_id);
        let path = self.scripts.join(format!("{name}.js"));
        let temp = path.with_extension("js.tmp");
        std::fs::write(&temp, script(&name, desktop_id, class, me.as_str()))
            .and_then(|()| std::fs::rename(&temp, &path)) // KWin may be reading the last one
            .map_err(|e| format!("{}: {e}", path.display()))?;
        let path = path.to_str().ok_or("XDG_RUNTIME_DIR isn't UTF-8")?;

        zbus::block_on(async {
            let mut id = self.load(path, &name).await?;
            if id == -1 {
                // Left loaded by a run that failed: unload it, try once more.
                self.scripting("unloadScript", &(&name,)).await?;
                id = self.load(path, &name).await?;
            }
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

    async fn load(&self, path: &str, name: &str) -> zbus::Result<i32> {
        self.scripting("loadScript", &(path, name))
            .await?
            .body()
            .deserialize()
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
fn script(name: &str, desktop_id: &str, wm_class: &str, voicy: &str) -> String {
    let js = |s: &str| serde_json::Value::from(s).to_string();
    let (name, id, class, voicy) = (js(name), js(desktop_id), js(wm_class), js(voicy));
    format!(
        r#"// One-shot: unload this script once it has run.
callDBus("org.kde.KWin", "/Scripting", "org.kde.kwin.Scripting", "unloadScript", {name});

// Bottom to top: the last one is the most recently active.
const windows = Array.from(workspace.stackingOrder).filter(
    (w) => w.normalWindow && (w.desktopFileName === {id} || w.resourceClass === {class}),
);
if (windows.length === 0) {{
    callDBus({voicy}, "{OBJECT}", "{INTERFACE}", "Launch", {id});
}} else {{
    // Already in the app: cycle, by raising the window at the bottom.
    const inApp = windows.includes(workspace.activeWindow);
    workspace.activeWindow = inApp ? windows[0] : windows[windows.length - 1];
}}
"#
    )
}

/// Starts the app, in its own process group so that Ctrl+C on voicy spares it.
fn launch(desktop_id: &str) -> Result<(), String> {
    let entry = DesktopEntry::find(desktop_id).ok_or("no desktop file")?;
    let exec = entry.exec.ok_or("no Exec line")?;
    let command = exec_argv(&exec);
    let (program, args) = command.split_first().ok_or("empty Exec line")?;
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map_err(|e| format!("{program}: {e}"))?;
    std::thread::spawn(move || child.wait()); // reap it, whenever it exits
    Ok(())
}

#[derive(Debug, Default, PartialEq)]
struct DesktopEntry {
    exec: Option<String>,
    wm_class: Option<String>,
}

impl DesktopEntry {
    /// `<id>.desktop` in the XDG data dirs, the user's first.
    fn find(desktop_id: &str) -> Option<Self> {
        let home = std::env::var_os("XDG_DATA_HOME").map_or_else(
            || PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/share"),
            PathBuf::from,
        );
        let system = std::env::var("XDG_DATA_DIRS")
            .ok()
            .filter(|dirs| !dirs.is_empty())
            .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
        std::iter::once(home)
            .chain(system.split(':').map(PathBuf::from))
            .map(|dir| {
                dir.join("applications")
                    .join(format!("{desktop_id}.desktop"))
            })
            .find_map(|path| std::fs::read_to_string(path).ok())
            .map(|text| Self::parse(&text))
    }

    /// Reads the keys voicy needs from the [Desktop Entry] group.
    fn parse(text: &str) -> Self {
        let mut entry = Self::default();
        let mut in_main_group = false;
        for line in text.lines().map(str::trim) {
            if line.starts_with('[') {
                in_main_group = line == "[Desktop Entry]";
            } else if in_main_group && let Some((key, value)) = line.split_once('=') {
                match key.trim() {
                    "Exec" => entry.exec = Some(value.trim().to_string()),
                    "StartupWMClass" => entry.wm_class = Some(value.trim().to_string()),
                    _ => {}
                }
            }
        }
        entry
    }
}

/// An Exec line's arguments: quotes and backslashes resolved, field codes
/// (%u, %F...) dropped, as voicy opens no file or URL.
fn exec_argv(exec: &str) -> Vec<String> {
    let mut args = vec![];
    let mut arg: Option<String> = None;
    let mut chars = exec.chars();
    let mut quoted = false;
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                quoted = !quoted;
                arg.get_or_insert_default();
            }
            '\\' if quoted => arg.get_or_insert_default().extend(chars.next()),
            c if c.is_whitespace() && !quoted => args.extend(arg.take()),
            // "%%" is a "%"; anything else is a field code
            '%' if chars.next() == Some('%') => arg.get_or_insert_default().push('%'),
            '%' => {}
            c => arg.get_or_insert_default().push(c),
        }
    }
    args.extend(arg);
    args.retain(|a| !a.is_empty());
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exec_lines() {
        let cases: [(&str, &[&str]); 5] = [
            ("firefox %u", &["firefox"]),
            (
                "env A=b firefox --new-window %u",
                &["env", "A=b", "firefox", "--new-window"],
            ),
            (
                r#""/home/me/Apps/idea/bin/idea" %f"#,
                &["/home/me/Apps/idea/bin/idea"],
            ),
            (
                r#"app "a \"quoted\" arg" 100%%"#,
                &["app", r#"a "quoted" arg"#, "100%"],
            ),
            (
                "ghostty  --gtk-single-instance=true",
                &["ghostty", "--gtk-single-instance=true"],
            ),
        ];
        for (exec, argv) in cases {
            assert_eq!(exec_argv(exec), argv, "{exec}");
        }
    }

    #[test]
    fn desktop_entry_ignores_actions() {
        let entry = DesktopEntry::parse(
            "[Desktop Entry]\nName=Firefox\nExec=firefox %u\nStartupWMClass=firefox\n\n\
             [Desktop Action new-window]\nExec=firefox --new-window %u\n",
        );
        assert_eq!(entry.exec.as_deref(), Some("firefox %u"));
        assert_eq!(entry.wm_class.as_deref(), Some("firefox"));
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
        let js = script("voicy-x", r#"a"b"#, "github", ":1.42");
        assert!(js.contains(r#"w.desktopFileName === "a\"b""#));
        assert!(js.contains(r#"w.resourceClass === "github""#));
        assert!(js.contains(
            r#"callDBus(":1.42", "/org/voicy", "org.voicy.Launcher", "Launch", "a\"b")"#
        ));
    }
}
