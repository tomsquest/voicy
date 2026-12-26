use std::process::Command;

use crate::config::{Action, Config};
use crate::desktop::alerts::Alerts;
use crate::desktop::apps::App;
use crate::desktop::opener;
use crate::desktop::switcher::Switcher;
use crate::sys::warn;

pub struct Browser {
    pub id: Option<String>,
}

impl Browser {
    pub fn new(config: &Config) -> Self {
        let opens = config.any_action(|action| matches!(action, Action::Open(_)));
        let id = opens.then(default_id).flatten();
        if opens && id.is_none() {
            warn("no default browser (xdg-settings): a URL opens behind");
        }
        Self { id }
    }

    pub fn open(&self, url: &str, switcher: &Switcher, alerts: &Alerts) -> Result<(), String> {
        // Without an activation token, which voicy hasn't got, KWin won't let
        // the browser come forward by itself on Wayland.
        if let Some(browser) = &self.id
            && let Err(message) = switcher.raise(browser)
        {
            eprintln!("raising {browser}: {message}");
        }
        opener::open(url, &format!("open {url}"), alerts)
    }
}

/// On Plasma, `xdg-settings` may answer with a command ("!firefox"), or fail.
pub fn default_id() -> Option<String> {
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

/// The desktop makes a `userapp-Firefox-BU7HO3` for a browser set as the default by
/// hand: no window has that id, nor does its file name their class.
fn installed(id: &str) -> String {
    id.strip_prefix("userapp-")
        .and_then(|rest| rest.rsplit_once('-'))
        .map(|(name, _)| name.to_lowercase())
        .filter(|app| App::find(app).is_some())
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
