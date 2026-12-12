//! The commands voicy answers to, from ~/.config/voicy/config.toml.

use std::path::{Path, PathBuf};

use serde::Deserialize;

/// Written on first run, and documents the format.
const DEFAULT: &str = include_str!("config.toml");

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub prefix: String,
    pub min_confidence: f64,
    #[serde(rename = "command")]
    pub commands: Vec<Command>,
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
        std::env::var_os("XDG_CONFIG_HOME")
            .map_or_else(
                || PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config"),
                PathBuf::from,
            )
            .join("voicy/config.toml")
    }

    /// Reads the config, writing the default one first if there is none.
    pub fn load(path: &Path) -> Result<Self, String> {
        let error = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
        if !path.exists() {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir).map_err(|e| error(&e))?;
            }
            std::fs::write(path, DEFAULT).map_err(|e| error(&e))?;
            eprintln!("wrote the default config to {}", path.display());
        }
        let text = std::fs::read_to_string(path).map_err(|e| error(&e))?;
        Self::parse(&text).map_err(|e| error(&e))
    }

    fn parse(text: &str) -> Result<Self, String> {
        let config: Self = toml::from_str(text).map_err(|e| e.to_string())?;
        if config.prefix.trim().is_empty() {
            return Err("prefix is empty".into());
        }
        if config.commands.is_empty() {
            return Err("no [[command]]".into());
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

    /// The command answering to `name`, said without the prefix.
    pub fn command_named(&self, name: &str) -> Option<&Command> {
        let name = words(name);
        self.commands
            .iter()
            .find(|command| command.say.iter().any(|said| words(said) == name))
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
            config.command_named("Code").unwrap().switch,
            "jetbrains-idea"
        );
        assert!(config.command_named("go code").is_none());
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
        ];
        for text in bad {
            assert!(Config::parse(&text).is_err(), "{text}");
        }
    }
}
