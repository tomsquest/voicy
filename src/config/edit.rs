//! Changes the user's config, their comments and layout kept.

use std::path::Path;

use crate::config::{Config, jsonc};
use crate::sys::files;

/// Sets the general `min_confidence` of the config at `path`.
pub fn set_min_confidence(path: &Path, min_confidence: f64) -> Result<(), String> {
    let value = format!("{min_confidence:?}");
    change(path, |text| {
        let new = jsonc::set(text, "min_confidence", &value).ok_or_else(|| {
            format!(
                "couldn't change {}; put this in it: \"min_confidence\": {value},",
                path.display()
            )
        })?;
        Config::parse(&new).map(|_| new)
    })
}

/// Adds `command`, written as the config does, after the others of the config at
/// `path`.
pub fn add_command(path: &Path, command: &str) -> Result<(), String> {
    change(path, |text| {
        with_command(text, command).ok_or_else(|| {
            format!(
                "couldn't add to {}; put this in \"commands\":\n{command}",
                path.display()
            )
        })
    })
}

/// The file is only read now: the user may have edited it meanwhile.
fn change(path: &Path, changed: impl FnOnce(&str) -> Result<String, String>) -> Result<(), String> {
    let text = files::read(path)?;
    files::write(path, &changed(&text)?)
}

/// `config` with one more command, if that makes a right one.
fn with_command(config: &str, command: &str) -> Option<String> {
    let count = |text: &str| Config::parse(text).ok().map(|config| config.commands.len());
    let new = jsonc::push(config, "commands", command)?;
    (count(&new)? == count(config)? + 1).then_some(new)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::DEFAULT;
    use crate::fixtures::TempDir;

    fn command(phrase: &str) -> String {
        format!(r#"{{ "trigger": ["{phrase}"], "actions": [{{ "keys": "enter" }}] }}"#)
    }

    #[test]
    fn a_command_is_added_to_a_config_that_stays_right() {
        assert!(with_command(DEFAULT, &command("go dictée")).is_some());
        let there = Config::parse(DEFAULT).unwrap().commands[0]
            .first_phrase()
            .to_owned();
        assert_eq!(
            with_command(DEFAULT, &command(&there)),
            None,
            "already there"
        );
        assert_eq!(with_command(DEFAULT, "{ nonsense"), None);
    }

    #[test]
    fn the_file_keeps_its_comments_and_only_takes_what_is_right() {
        let dir = TempDir::new();
        let file = dir.join("config.jsonc");
        let read = || std::fs::read_to_string(&file).unwrap();
        std::fs::write(&file, DEFAULT).unwrap();
        set_min_confidence(&file, 0.7).unwrap();
        let config = Config::parse(&read()).unwrap();
        assert!((config.min_confidence - 0.7).abs() < 1e-9);
        let comments = |text: &str| text.matches("//").count();
        assert_eq!(comments(&read()), comments(DEFAULT));

        std::fs::write(&file, "nonsense").unwrap();
        assert!(set_min_confidence(&file, 0.7).is_err());
        assert!(add_command(&file, &command("go dictée")).is_err());
        assert_eq!(read(), "nonsense");
    }
}
