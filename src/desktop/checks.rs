//! What `voicy doctor` says of the desktop: all that this module runs, opens or asks
//! is checked here.

use std::collections::BTreeSet;
use std::path::Path;

use zbus::Connection;

use crate::config::{Action, Config};
use crate::desktop::apps::{self, App, Listed};
use crate::desktop::bus::{NOTIFICATIONS, PLASMA, is_there};
use crate::desktop::kwin::Kwin;
use crate::desktop::{browser, keyboard, notifier, opener};
use crate::sys::check::{Finding, missing, ok, on_path, problem, warning};
use crate::sys::plural;

/// Whether voicy can work in this session.
pub fn session(bus: &Connection) -> Vec<Finding> {
    let kwin = if is_there(bus, "org.kde.KWin") {
        match Kwin::new(bus.clone()).and_then(|kwin| kwin.ask("true")) {
            Ok(_) => ok("KWin runs voicy's scripts"),
            Err(message) => problem(message, "switching apps needs KWin's scripts"),
        }
    } else {
        problem(
            "KWin isn't on D-Bus",
            "voicy needs KDE Plasma 6, to switch apps",
        )
    };
    let tray = if is_there(bus, "org.kde.StatusNotifierWatcher") {
        ok("system tray")
    } else {
        warning(
            "no system tray: no icon to pause voicy, or to open its config",
            "add the System Tray widget to a Plasma panel",
        )
    };
    vec![kwin, tray]
}

/// Errors are desktop notifications; what a command does too, but on Plasma, which
/// has a display for it.
pub fn notifications(config: &Config, bus: &Connection) -> Vec<Finding> {
    let plasma = (config.notifications && notifier::on_plasma(bus))
        .then_some((PLASMA, "Plasma's on-screen display"));
    let errors = (NOTIFICATIONS, "desktop notifications");
    (plasma.into_iter().chain([errors]))
        .map(|(service, name)| {
            if is_there(bus, service) {
                ok(format!("notifications: {name}"))
            } else {
                warning(
                    format!("notifications: {service} isn't on D-Bus"),
                    format!("{name} won't show: start the desktop's notification service"),
                )
            }
        })
        .collect()
}

/// What the config's actions need: apps, tools, a browser, a keyboard.
pub fn actions(config: &Config) -> Vec<Finding> {
    let mut found = vec![];
    if config.any_action(|action| matches!(action, Action::Switch(_))) {
        found.extend(apps(config));
        found.extend(missing(&[(
            "kstart",
            "switch launches apps with it: install kde-cli-tools",
        )]));
    }
    if config.any_action(|action| matches!(action, Action::Open(_))) {
        if !opener::TOOLS.into_iter().any(on_path) {
            found.push(problem(
                format!("open: neither {} is installed", opener::TOOLS.join(" nor ")),
                "install kde-cli-tools",
            ));
        }
        found.push(match browser::default_id() {
            Some(browser) => ok(format!("open: default browser {browser}")),
            None => warning(
                "open: no default browser",
                "a URL opens behind the window in front: set one in System Settings, \
                 Default Applications",
            ),
        });
    }
    if config.any_action(|action| matches!(action, Action::Run(_))) {
        found.extend(missing(&[(
            "systemd-run",
            "run starts commands with it: voicy needs systemd",
        )]));
    }
    if config.any_action(|action| matches!(action, Action::Keys(_))) {
        found.push(match keyboard::open() {
            Ok(_) => ok("keys: /dev/uinput"),
            Err(e) => problem(format!("keys: /dev/uinput: {e}"), uinput_fix()),
        });
    }
    found
}

/// Each app a command switches to has a desktop file, for voicy to launch it.
fn apps(config: &Config) -> Vec<Finding> {
    let wanted: BTreeSet<&str> = config
        .commands
        .iter()
        .flat_map(|command| &command.actions)
        .filter_map(|action| match action {
            Action::Switch(app) => Some(app.as_str()),
            _ => None,
        })
        .collect();
    let all = wanted.len();
    let mut installed = None;
    let mut found: Vec<Finding> = (wanted.into_iter())
        .filter(|app| App::find(app).is_none())
        .map(|app| {
            let near = near(app, installed.get_or_insert_with(apps::listed));
            let fix = if near.is_empty() {
                "voicy command add lists the apps installed".to_owned()
            } else {
                format!("is it one of: {}?", near.join(", "))
            };
            problem(format!("switch: no app {app} ({app}.desktop)"), fix)
        })
        .collect();
    let there = all - found.len();
    if there > 0 {
        found.push(ok(format!("switch: {}, installed", plural(there, "app"))));
    }
    found
}

/// The ids of the apps whose id or name holds the last part of `app`'s id:
/// "org.mozilla.firefox" for "firefox".
fn near<'a>(app: &str, installed: &'a [Listed]) -> Vec<&'a str> {
    let part = app.rsplit('.').next().unwrap_or(app);
    apps::matching(installed, part)
        .into_iter()
        .map(|app| app.id.as_str())
        .take(5)
        .collect()
}

/// The package's rule, for who installed the binary.
fn uinput_fix() -> String {
    let rule = include_str!("../../packaging/60-voicy-uinput.rules")
        .lines()
        .find(|line| !line.starts_with('#'))
        .unwrap_or_default();
    let write = if Path::new("/usr/lib/udev/rules.d/60-voicy-uinput.rules").exists() {
        String::new()
    } else {
        format!("echo '{rule}' | sudo tee /etc/udev/rules.d/60-voicy-uinput.rules\n")
    };
    format!(
        "{write}\
         sudo udevadm control --reload-rules\n\
         sudo udevadm trigger --property-match=DEVNAME=/dev/uinput\n\
         then restart voicy: voicy restart"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn near_apps_share_the_end_of_the_id() {
        let installed = [
            ("org.mozilla.firefox", "Firefox"),
            ("org.kde.konsole", "Konsole"),
        ]
        .map(|(id, name)| Listed {
            id: id.into(),
            name: name.into(),
        });
        assert_eq!(near("firefox", &installed), ["org.mozilla.firefox"]);
        assert_eq!(near("com.example.Konsole", &installed), ["org.kde.konsole"]);
        assert_eq!(near("gimp", &installed), [] as [&str; 0]);
    }
}
