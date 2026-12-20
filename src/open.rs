//! Open a URL in the default browser, and bring the browser to the front.

use std::process::Command;

use crate::config::{Action, Config};
use crate::notify::Alerts;
use crate::switch::{Switcher, desktop_entry};
use crate::sys;

pub struct Opener {
    /// The default browser's desktop id, e.g. "firefox".
    pub browser: Option<String>,
}

impl Opener {
    /// Finds the default browser, if a command opens a URL.
    pub fn new(config: &Config) -> Self {
        let opens = config.any_action(|action| matches!(action, Action::Open(_)));
        let browser = opens.then(default_browser).flatten();
        if opens && browser.is_none() {
            eprintln!("warning: no default browser (xdg-settings): a URL opens behind");
        }
        Self { browser }
    }

    /// Raises the browser's most recent window, then opens `url`: the browser
    /// opens it there, in front. A browser that isn't running starts in front.
    pub fn open(&self, url: &str, switcher: &Switcher, alerts: &Alerts) -> Result<(), String> {
        // Without an activation token, which voicy hasn't got, KWin won't let
        // the browser come forward by itself on Wayland.
        if let Some(browser) = &self.browser
            && let Err(message) = switcher.raise(browser)
        {
            eprintln!("raising {browser}: {message}");
        }
        // kde-open starts a browser in a systemd scope of its own, as kstart
        // does, so that it outlives voicy's service. xdg-open runs it as
        // voicy's child unless it knows the desktop is KDE.
        let failed = || alerts.on_failure(format!("open {url}"));
        sys::spawn_quiet(Command::new("kde-open").arg(url), failed())
            .or_else(|_| sys::spawn_quiet(Command::new("xdg-open").arg(url), failed()))
    }
}

/// The default browser's desktop file, from `xdg-settings`, else `xdg-mime`:
/// on Plasma, the first may answer with a command ("!firefox") or fail.
pub fn default_browser() -> Option<String> {
    [
        ["xdg-settings", "get", "default-web-browser"].as_slice(),
        &["xdg-mime", "query", "default", "x-scheme-handler/https"],
    ]
    .iter()
    .find_map(|command| {
        let output = Command::new(command[0]).args(&command[1..]).output().ok()?;
        let answer = String::from_utf8(output.stdout).ok()?;
        let id = answer.trim().strip_suffix(".desktop")?;
        (output.status.success() && !id.is_empty()).then(|| installed(id))
    })
}

/// The app behind a `userapp-Firefox-BU7HO3`, which the desktop makes for a
/// browser set as the default by hand: no window has that id, nor does its file
/// name their class.
fn installed(id: &str) -> String {
    id.strip_prefix("userapp-")
        .and_then(|rest| rest.rsplit_once('-'))
        .map(|(name, _)| name.to_lowercase())
        .filter(|app| desktop_entry(app).is_some())
        .unwrap_or_else(|| id.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unknown_app_keeps_its_id() {
        for id in ["firefox", "userapp-voicytestnosuchapp-BU7HO3", "userapp-x"] {
            assert_eq!(installed(id), id);
        }
    }
}
