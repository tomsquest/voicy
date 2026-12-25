//! KWin scripts can't run commands: when the app has no window, the script calls voicy
//! back over D-Bus, and voicy has Plasma launch it.

use std::process::Command;
use std::time::{Duration, Instant};

use crate::desktop::alerts::Alerts;
use crate::desktop::apps::{self, App};
use crate::desktop::kwin::Kwin;
use crate::sys::child;

const OBJECT: &str = "/com/tomsquest/voicy/launcher";
const INTERFACE: &str = "com.tomsquest.voicy.Launch";

const FRONT_TIMEOUT: Duration = Duration::from_secs(5);
const POLL_INTERVAL: Duration = Duration::from_millis(15);

pub struct Switcher {
    kwin: Kwin,
}

struct Launcher {
    alerts: Alerts,
}

#[zbus::interface(name = "com.tomsquest.voicy.Launch")]
impl Launcher {
    fn launch(&self, desktop_id: String) {
        let alerts = self.alerts.clone();
        // Away from the thread that reads the bus.
        std::thread::spawn(move || launch(&desktop_id, &alerts));
    }
}

impl Switcher {
    pub fn new(kwin: Kwin, alerts: Alerts) -> Result<Self, String> {
        kwin.serve(OBJECT, Launcher { alerts })?;
        Ok(Self { kwin })
    }

    pub fn switch(&self, desktop_id: &str) -> Result<(), String> {
        self.run(desktop_id, true)
    }

    pub fn raise(&self, desktop_id: &str) -> Result<(), String> {
        self.run(desktop_id, false)
    }

    fn run(&self, desktop_id: &str, switching: bool) -> Result<(), String> {
        let class = apps::window_class(desktop_id);
        let script = script(desktop_id, &class, self.kwin.me()?, switching);
        self.kwin.run(&script)
    }

    /// An error if none comes: keys would go to another app.
    pub fn wait_for_front(&self, desktop_id: &str) -> Result<(), String> {
        let class = apps::window_class(desktop_id);
        let asked = Instant::now();
        while !self.in_front(desktop_id, &class)? {
            if asked.elapsed() > FRONT_TIMEOUT {
                return Err(format!("not in front after {} s", FRONT_TIMEOUT.as_secs()));
            }
            std::thread::sleep(POLL_INTERVAL);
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

fn js(text: &str) -> String {
    serde_json::Value::from(text).to_string()
}

fn is_app(desktop_id: &str, wm_class: &str) -> String {
    format!(
        "(w.desktopFileName === {} || w.resourceClass === {})",
        js(desktop_id),
        js(wm_class)
    )
}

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

/// As Plasma's launcher does: in a systemd scope of its own, so that it outlives voicy.
fn launch(desktop_id: &str, alerts: &Alerts) {
    let what = format!("launch {desktop_id}");
    // kstart never exits when it finds no such app.
    let launched = if App::find(desktop_id).is_none() {
        Err(format!("no desktop file {desktop_id}.desktop"))
    } else {
        child::spawn_quiet(
            Command::new("kstart").args(["--application", desktop_id]),
            alerts.on_failure(what.clone()),
        )
    };
    if let Err(message) = launched {
        alerts.failed(&what, &message);
    }
}

#[cfg(test)]
mod tests {
    use std::future::poll_fn;
    use std::pin::Pin;

    use zbus::export::futures_core::Stream as _;

    use super::*;
    use crate::fixtures::PrivateBus;

    #[test]
    fn an_app_without_a_desktop_file_is_notified() {
        let bus = PrivateBus::start();
        let desktop = bus.connect(Some("org.freedesktop.Notifications"));
        let mut received = zbus::MessageStream::from(&desktop);
        let voicy = bus.connect(Some("com.example.voicy"));
        let kwin = Kwin::new(voicy.clone()).unwrap();
        let _switcher = Switcher::new(kwin, Alerts::new(voicy)).unwrap();
        zbus::block_on(desktop.call_method(
            Some("com.example.voicy"),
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
    fn script_quotes_what_it_is_given() {
        let js = script(r#"a"b"#, "github", ":1.42", true);
        assert!(js.contains(r#"w.desktopFileName === "a\"b""#));
        assert!(js.contains(r#"w.resourceClass === "github""#));
        assert!(js.contains(
            r#"callDBus(":1.42", "/com/tomsquest/voicy/launcher", "com.tomsquest.voicy.Launch", "Launch", "a\"b")"#
        ));
        assert!(js.contains("const switching = true;"));
        assert!(script("x", "x", ":1.42", false).contains("const switching = false;"));
    }
}
