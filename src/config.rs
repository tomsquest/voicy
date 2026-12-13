//! The commands voicy answers to, and how it listens, from
//! ~/.config/voicy/config.toml.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;

use crate::sys;

/// Written on first run, and documents the format.
const DEFAULT: &str = include_str!("config.toml");

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub prefix: String,
    pub min_confidence: f64,
    #[serde(default)]
    pub listen: Listen,
    #[serde(default)]
    pub notification: Notification,
    #[serde(rename = "command")]
    pub commands: Vec<Command>,
}

/// How voicy hears a command: the delays it adds, and the speech it decodes.
/// In the file, each is a whole number of milliseconds, `<name>_ms`.
#[derive(Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Listen {
    /// The microphone hands audio over in blocks this long.
    #[serde(rename = "buffer_ms", deserialize_with = "millis")]
    pub buffer: Duration,
    /// The silence that ends a command.
    #[serde(rename = "end_silence_ms", deserialize_with = "millis")]
    pub end_silence: Duration,
    /// Only speech this long is decoded...
    #[serde(rename = "min_speech_ms", deserialize_with = "millis")]
    pub min_speech: Duration,
    #[serde(rename = "max_speech_ms", deserialize_with = "millis")]
    pub max_speech: Duration,
    /// ...after at least this much silence.
    #[serde(rename = "min_gap_ms", deserialize_with = "millis")]
    pub min_gap: Duration,
}

impl Default for Listen {
    fn default() -> Self {
        let ms = Duration::from_millis;
        Self {
            buffer: ms(16),
            end_silence: ms(300),
            min_speech: ms(200),
            max_speech: ms(2000),
            min_gap: ms(500),
        }
    }
}

/// What voicy shows when it hears a command, or almost one.
#[derive(Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Notification {
    pub enabled: bool,
    #[serde(rename = "type")]
    pub kind: NotificationKind,
    /// How long a freedesktop notification stays; Plasma's OSD stays 1.8 s.
    #[serde(rename = "duration_ms", deserialize_with = "millis")]
    pub duration: Duration,
}

impl Default for Notification {
    fn default() -> Self {
        Self {
            enabled: true,
            kind: NotificationKind::Kde,
            duration: Duration::from_millis(1000),
        }
    }
}

/// A whole number of milliseconds.
fn millis<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Duration, D::Error> {
    u64::deserialize(deserializer).map(Duration::from_millis)
}

#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum NotificationKind {
    /// Plasma's on-screen display, as for the volume.
    #[default]
    Kde,
    /// A desktop notification, in a corner.
    Freedesktop,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Command {
    /// The names it answers to, each said after the prefix.
    pub say: Vec<String>,
    /// Desktop file id of the app to switch to.
    pub switch: String,
    /// Window class, when neither the desktop id nor its `StartupWMClass` matches.
    pub class: Option<String>,
}

impl Config {
    /// `$XDG_CONFIG_HOME/voicy/config.toml`, or `~/.config/voicy/config.toml`.
    pub fn default_path() -> PathBuf {
        sys::xdg_dir("XDG_CONFIG_HOME", ".config").join("voicy/config.toml")
    }

    /// Reads the config, writing the default one first if there is none.
    pub fn load(path: &Path) -> Result<Self, String> {
        if !path.exists() {
            sys::write(path, DEFAULT)?;
            eprintln!("wrote the default config to {}", path.display());
        }
        let text = std::fs::read_to_string(path).map_err(sys::at(path))?;
        Self::parse(&text).map_err(sys::at(path))
    }

    fn parse(text: &str) -> Result<Self, String> {
        let config: Self = toml::from_str(text).map_err(|e| e.to_string())?;
        if config.prefix.trim().is_empty() {
            return Err("prefix is empty".into());
        }
        if config.commands.is_empty() {
            return Err("no [[command]]".into());
        }
        let listen = &config.listen;
        if !(1..=1000).contains(&listen.buffer.as_millis()) {
            return Err("listen.buffer_ms: from 1 to 1000".into());
        }
        if listen.end_silence.is_zero() {
            return Err("listen.end_silence_ms: more than 0".into());
        }
        if listen.min_speech > listen.max_speech {
            return Err("listen.min_speech_ms: at most max_speech_ms".into());
        }
        if config.notification.duration.is_zero() {
            // The desktop would keep it: 0 means "never expire".
            return Err("notification.duration_ms: more than 0".into());
        }
        if !(0.0..=1.0).contains(&config.min_confidence) {
            return Err("min_confidence: from 0 to 1".into());
        }
        let phrases = config.phrases();
        for (i, (phrase, _)) in phrases.iter().enumerate() {
            if phrases[..i].iter().any(|(other, _)| other == phrase) {
                return Err(format!("\"{phrase}\" is in two commands"));
            }
        }
        for command in &config.commands {
            if command.say.iter().all(|name| name.trim().is_empty()) {
                return Err(format!(
                    "the command for {} has nothing to say",
                    command.switch
                ));
            }
        }
        Ok(config)
    }

    /// Every phrase voicy listens for, lower case, and the index of its command.
    pub fn phrases(&self) -> Vec<(String, usize)> {
        let prefix = &words(&self.prefix);
        self.commands
            .iter()
            .enumerate()
            .flat_map(|(i, command)| {
                command
                    .say
                    .iter()
                    .filter(|name| !name.trim().is_empty())
                    .map(move |name| (format!("{prefix} {}", words(name)), i))
            })
            .collect()
    }

    /// The command answering to `name`, said without the prefix, and its index.
    pub fn command_named(&self, name: &str) -> Option<(usize, &Command)> {
        let name = words(name);
        self.commands
            .iter()
            .enumerate()
            .find(|(_, command)| command.say.iter().any(|said| words(said) == name))
    }

    /// Whether `heard` starts with the prefix: a command was asked for.
    pub fn has_prefix(&self, heard: &str) -> bool {
        let (heard, prefix) = (words(heard), words(&self.prefix));
        heard
            .strip_prefix(&prefix)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(' '))
    }
}

impl Command {
    /// How the command is shown: its first name.
    pub fn name(&self) -> &str {
        self.say.first().map_or("?", String::as_str)
    }
}

/// Lower case, single spaces: how Vosk writes what it heard.
fn words(text: &str) -> String {
    text.split_whitespace()
        .map(str::to_lowercase)
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_config_parses() {
        let config = Config::parse(DEFAULT).unwrap();
        assert_eq!(config.prefix, "go");
        let phrases = config.phrases();
        assert!(phrases.contains(&("go code".into(), 4)));
        assert!(phrases.contains(&("go intel li j".into(), 4)));
        assert_eq!(
            config.command_named("Code").unwrap().1.switch,
            "jetbrains-idea"
        );
        assert!(config.command_named("go code").is_none());
        assert_eq!(config.command_named("claude").unwrap().0, 0);
        assert!(config.has_prefix("go [unk]") && config.has_prefix("Go"));
        assert!(!config.has_prefix("gone") && !config.has_prefix(""));
        assert_eq!(config.listen.end_silence, Duration::from_millis(300));
        assert!(config.notification.enabled);
    }

    #[test]
    fn settings_are_optional() {
        let config = Config::parse(
            "prefix = \"go\"\nmin_confidence = 0.5\n\
             [listen]\nend_silence_ms = 250\n\
             [notification]\ntype = \"freedesktop\"\n\
             [[command]]\nsay = [\"a\"]\nswitch = \"a\"\n",
        )
        .unwrap();
        assert_eq!(config.listen.end_silence, Duration::from_millis(250));
        assert_eq!(config.listen.buffer, Duration::from_millis(16));
        assert_eq!(config.notification.kind, NotificationKind::Freedesktop);
        assert_eq!(config.notification.duration, Duration::from_secs(1));
    }

    #[test]
    fn phrases_are_lower_case_with_single_spaces() {
        let config = Config::parse(
            "prefix = \"Go \"\nmin_confidence = 0.5\n\
             [[command]]\nsay = [\"Visual  Code\", \" \"]\nswitch = \"code\"\nclass = \"Code\"\n",
        )
        .unwrap();
        assert_eq!(config.phrases(), [("go visual code".to_string(), 0)]);
        assert_eq!(config.commands[0].class.as_deref(), Some("Code"));
    }

    #[test]
    fn bad_configs_are_refused() {
        let command = "[[command]]\nsay = [\"a\"]\nswitch = \"a\"\n";
        let bad = [
            format!("prefix = \"\"\nmin_confidence = 0.6\n{command}"),
            "prefix = \"go\"\nmin_confidence = 0.6\n".to_string(),
            format!("prefix = \"go\"\nmin_confidence = 0.6\n{command}{command}"),
            format!("prefix = \"go\"\nmin_confidence = 0.6\ntypo = 1\n{command}"),
            format!("prefix = \"go\"\n{command}"),
            format!("prefix = \"go\"\nmin_confidence = 0.6\n[listen]\nbuffer_ms = 0\n{command}"),
            format!("prefix = \"go\"\nmin_confidence = 1.5\n{command}"),
            format!(
                "prefix = \"go\"\nmin_confidence = 0.6\n[listen]\nmin_speech_ms = 900\nmax_speech_ms = 800\n{command}"
            ),
            format!(
                "prefix = \"go\"\nmin_confidence = 0.6\n[notification]\nduration_ms = 0\n{command}"
            ),
            format!(
                "prefix = \"go\"\nmin_confidence = 0.6\n[notification]\ntype = \"x\"\n{command}"
            ),
        ];
        for text in bad {
            assert!(Config::parse(&text).is_err(), "{text}");
        }
    }
}
