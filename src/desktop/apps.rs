//! The apps installed, as their desktop files describe them.

use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::sys::files;

/// An app's desktop file, read.
pub struct App(String);

impl App {
    /// The app whose desktop file is `<id>.desktop`, the user's first.
    pub fn find(id: &str) -> Option<Self> {
        let path = application_dirs()
            .into_iter()
            .map(|dir| dir.join(format!("{id}.desktop")))
            .find(|path| path.is_file())?;
        std::fs::read_to_string(path).ok().map(Self)
    }

    pub fn name(&self) -> Option<&str> {
        self.key("Name")
    }

    pub fn icon(&self) -> Option<&str> {
        self.key("Icon")
    }

    fn in_menus(&self) -> bool {
        ["NoDisplay", "Hidden"]
            .iter()
            .all(|key| self.key(key) != Some("true"))
    }

    /// Of the main group: the others are about the app's actions.
    fn key(&self, key: &str) -> Option<&str> {
        let mut in_main_group = false;
        for line in self.0.lines().map(str::trim) {
            if line.starts_with('[') {
                in_main_group = line == "[Desktop Entry]";
            } else if in_main_group
                && let Some((name, value)) = line.split_once('=')
                && name.trim() == key
            {
                return Some(value.trim());
            }
        }
        None
    }
}

/// The class of the app's windows: its desktop file's, else its id.
pub fn window_class(id: &str) -> String {
    App::find(id)
        .and_then(|app| app.key("StartupWMClass").map(str::to_owned))
        .unwrap_or_else(|| id.into())
}

/// An app a menu shows.
#[derive(Debug, Clone, PartialEq)]
pub struct Listed {
    pub id: String,
    pub name: String,
}

/// The apps a menu shows, by name.
pub fn listed() -> Vec<Listed> {
    let mut apps = BTreeMap::new();
    for dir in application_dirs() {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let file = entry.file_name();
            let Some(id) = file.to_str().and_then(|file| file.strip_suffix(".desktop")) else {
                continue;
            };
            // The user's file hides the system's, even when it hides the app.
            apps.entry(id.to_owned())
                .or_insert_with(|| App(std::fs::read_to_string(entry.path()).unwrap_or_default()));
        }
    }
    let mut listed: Vec<Listed> = apps
        .into_iter()
        .filter(|(_, app)| app.in_menus())
        .filter_map(|(id, app)| {
            let name = app.name()?.to_owned();
            Some(Listed { id, name })
        })
        .collect();
    listed.sort_by_key(|app| app.name.to_lowercase());
    listed
}

/// The apps whose id or name holds `part`, case ignored.
pub fn matching<'a>(apps: &'a [Listed], part: &str) -> Vec<&'a Listed> {
    let part = part.to_lowercase();
    let holds = |text: &str| text.to_lowercase().contains(&part);
    apps.iter()
        .filter(|app| !part.is_empty() && (holds(&app.name) || holds(&app.id)))
        .collect()
}

/// In the XDG data dirs, the user's first.
fn application_dirs() -> Vec<PathBuf> {
    let system = std::env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|dirs| !dirs.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    std::iter::once(files::xdg_dir("XDG_DATA_HOME", ".local/share"))
        .chain(system.split(':').map(PathBuf::from))
        .map(|dir| dir.join("applications"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_read_from_the_main_group() {
        let class = |text: &str| App(text.into()).key("StartupWMClass").map(str::to_owned);
        let desktop = "[Desktop Entry]\nName=Firefox\nExec=firefox %u\nStartupWMClass=firefox\n\n\
                       [Desktop Action new-window]\nStartupWMClass=other\n";
        assert_eq!(class(desktop).as_deref(), Some("firefox"));
        assert_eq!(class("[Desktop Action a]\nStartupWMClass=other\n"), None);
        assert_eq!(class("[Desktop Entry]\nName=App\n"), None);
        assert_eq!(App(desktop.into()).name(), Some("Firefox"));
    }

    #[test]
    fn a_hidden_app_is_in_no_menu() {
        assert!(App("[Desktop Entry]\nName=App\n".into()).in_menus());
        assert!(!App("[Desktop Entry]\nNoDisplay=true\n".into()).in_menus());
    }
}
