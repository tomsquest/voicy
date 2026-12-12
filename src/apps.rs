//! The apps voicy switches to. Hard-coded until there is a config file.

pub struct App {
    pub name: &'static str,
    /// How it is said after the prefix, in words the model knows (it lacks "copilot").
    pub spoken: &'static str,
    /// Desktop file id, without ".desktop": what KWin knows the app's windows by.
    pub desktop_id: &'static str,
}

pub const APPS: [App; 5] = [
    App {
        name: "Claude",
        spoken: "claude",
        desktop_id: "com.anthropic.Claude",
    },
    App {
        name: "Copilot",
        spoken: "copilote",
        desktop_id: "GitHub Copilot",
    },
    App {
        name: "Firefox",
        spoken: "firefox",
        desktop_id: "firefox",
    },
    App {
        name: "Terminal",
        spoken: "terminal",
        desktop_id: "com.mitchellh.ghostty",
    },
    App {
        name: "IntelliJ",
        spoken: "code",
        desktop_id: "jetbrains-idea",
    },
];
