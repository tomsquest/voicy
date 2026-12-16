//! The commands voicy answers to, and how it listens, from
//! ~/.config/voicy/config.toml.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;

use crate::sys;

/// Written on first run, and documents the format.
const DEFAULT: &str = include_str!("config.toml");

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default, rename = "prefix", deserialize_with = "no_prefix")]
    _prefix: (),
    pub min_confidence: f64,
    #[serde(default)]
    pub listen: Listen,
    #[serde(default)]
    pub notification: Notification,
    #[serde(default)]
    pub debug: Debug,
    #[serde(rename = "command")]
    pub commands: Vec<Command>,
}

/// How voicy hears a command: the delays it adds, and the speech it decodes.
/// In the file, each delay is a whole number of milliseconds, `<name>_ms`.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Listen {
    /// The `PulseAudio`/`PipeWire` source to listen on; `None` (empty) for the
    /// system's default.
    #[serde(deserialize_with = "name")]
    pub microphone: Option<String>,
    /// The microphone hands audio over in blocks this long.
    #[serde(rename = "buffer_ms", deserialize_with = "millis")]
    pub buffer: Duration,
    /// How many times louder the sound is made before it is decoded.
    pub gain: f32,
    /// Whether a command is obeyed while the user still speaks...
    pub while_speaking: bool,
    /// ...and the confidence that takes.
    pub while_speaking_confidence: f64,
    /// The silence after which a command heard for sure is obeyed.
    #[serde(rename = "early_silence_ms", deserialize_with = "millis")]
    pub early_silence: Duration,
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
            microphone: None,
            buffer: ms(16),
            gain: 2.0,
            while_speaking: true,
            while_speaking_confidence: 0.9,
            early_silence: ms(48),
            end_silence: ms(300),
            min_speech: ms(200),
            max_speech: ms(2000),
            min_gap: ms(500),
        }
    }
}

/// What voicy shows when it hears a command, or almost one.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Notification {
    pub enabled: bool,
    #[serde(rename = "type")]
    pub kind: NotificationKind,
    /// How long it stays; Plasma's OSD, 1.8 s at most.
    #[serde(rename = "duration_ms", deserialize_with = "millis")]
    pub duration: Duration,
}

impl Default for Notification {
    fn default() -> Self {
        Self {
            enabled: true,
            kind: NotificationKind::Kde,
            duration: Duration::from_secs(1),
        }
    }
}

/// Diagnostics, off by default.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Debug {
    /// Where each decoded segment is recorded; `None` (empty) for nowhere.
    #[serde(deserialize_with = "dir")]
    pub record_dir: Option<PathBuf>,
}

/// Older configs have a prefix, said before every name: says what replaces it.
fn no_prefix<'de, D: serde::Deserializer<'de>>(_: D) -> Result<(), D::Error> {
    Err(serde::de::Error::custom(
        "prefix no longer exists: remove it, and write each command's whole \
         phrases, e.g. say = [\"go claude\"]",
    ))
}

/// A directory, `~/` expanded; `None` when empty.
fn dir<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<PathBuf>, D::Error> {
    let Some(text) = name(deserializer)? else {
        return Ok(None);
    };
    let Some(rest) = text.strip_prefix("~/") else {
        return Ok(Some(PathBuf::from(text)));
    };
    let home = sys::home();
    if home.as_os_str().is_empty() {
        return Err(serde::de::Error::custom("~/: HOME isn't set"));
    }
    Ok(Some(home.join(rest)))
}

/// A name, trimmed; `None` when empty.
fn name<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    let text = String::deserialize(deserializer)?;
    let text = text.trim();
    Ok((!text.is_empty()).then(|| text.to_string()))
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

#[derive(Debug, Clone, Deserialize)]
#[serde(try_from = "RawCommand")]
pub struct Command {
    /// The phrases it answers to.
    pub say: Vec<String>,
    pub action: Action,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Switch {
        /// Desktop file id of the app.
        app: String,
        /// Window class, when neither the desktop id nor its `StartupWMClass` matches.
        class: Option<String>,
    },
    /// An http(s) URL, for the default browser.
    Open(String),
}

/// A `[[command]]` as written: [`Command`] checks it has one action.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawCommand {
    say: Vec<String>,
    switch: Option<String>,
    open: Option<String>,
    class: Option<String>,
}

impl TryFrom<RawCommand> for Command {
    type Error = String;

    fn try_from(raw: RawCommand) -> Result<Self, String> {
        let action = match (raw.switch, raw.open) {
            (Some(app), None) => Action::Switch {
                app,
                class: raw.class,
            },
            (None, Some(url)) => {
                if raw.class.is_some() {
                    return Err("class only goes with switch".into());
                }
                // xdg-open would open anything else too: a file, a command's scheme.
                if host(&url).is_none() {
                    return Err(format!("open: \"{url}\" isn't an http(s) URL"));
                }
                Action::Open(url)
            }
            (Some(_), Some(_)) => return Err("switch or open, not both".into()),
            (None, None) => return Err("no switch or open".into()),
        };
        Ok(Self {
            say: raw.say,
            action,
        })
    }
}

/// The host of an http(s) URL, without its user: `github.com` for
/// `https://me@github.com/a`; None for another URL, or one with a space.
pub fn host(url: &str) -> Option<&str> {
    let rest = ["https://", "http://"].iter().find_map(|scheme| {
        let start = url.get(..scheme.len())?;
        start
            .eq_ignore_ascii_case(scheme)
            .then(|| &url[scheme.len()..])
    })?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let host = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    (!host.is_empty() && !url.contains(char::is_whitespace)).then_some(host)
}

impl Config {
    /// `$XDG_CONFIG_HOME/voicy/config.toml`, or `~/.config/voicy/config.toml`.
    pub fn default_path() -> PathBuf {
        sys::xdg_dir("XDG_CONFIG_HOME", ".config").join("voicy/config.toml")
    }

    /// Writes the default config at `path`, if there is none.
    pub fn create(path: &Path) -> Result<(), String> {
        if !path.exists() {
            sys::write(path, DEFAULT)?;
            eprintln!("wrote the default config to {}", path.display());
        }
        Ok(())
    }

    /// Reads the config, writing the default one first if there is none.
    pub fn load(path: &Path) -> Result<Self, String> {
        Self::create(path)?;
        let text = std::fs::read_to_string(path).map_err(sys::at(path))?;
        Self::parse(&text).map_err(sys::at(path))
    }

    fn parse(text: &str) -> Result<Self, String> {
        let config: Self = toml::from_str(text).map_err(|e| e.to_string())?;
        if config.commands.is_empty() {
            return Err("no [[command]]".into());
        }
        let listen = &config.listen;
        if !(1..=1000).contains(&listen.buffer.as_millis()) {
            return Err("listen.buffer_ms: from 1 to 1000".into());
        }
        if !(0.0..=1.0).contains(&listen.while_speaking_confidence) {
            return Err("listen.while_speaking_confidence: from 0 to 1".into());
        }
        if !(listen.gain > 0.0 && listen.gain.is_finite()) {
            return Err("listen.gain: more than 0".into());
        }
        if listen.early_silence.is_zero() {
            return Err("listen.early_silence_ms: more than 0".into());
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
        if let Some(dir) = &config.debug.record_dir
            && !dir.is_absolute()
        {
            // voicy runs as a service, from no directory of the user's.
            return Err("debug.record_dir: an absolute path, or one starting with ~/".into());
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
            if command.say.iter().all(|phrase| phrase.trim().is_empty()) {
                return Err(format!(
                    "the command to {} has nothing to say",
                    command.action
                ));
            }
        }
        Ok(config)
    }

    /// Every phrase voicy listens for, lower case, and the index of its command.
    pub fn phrases(&self) -> Vec<(String, usize)> {
        self.commands
            .iter()
            .enumerate()
            .flat_map(|(i, command)| {
                command
                    .say
                    .iter()
                    .map(|phrase| words(phrase))
                    .filter(|phrase| !phrase.is_empty())
                    .map(move |phrase| (phrase, i))
            })
            .collect()
    }
}

impl Command {
    /// How the command is shown in the log.
    pub fn first_phrase(&self) -> &str {
        self.say
            .iter()
            .map(|phrase| phrase.trim())
            .find(|phrase| !phrase.is_empty())
            .unwrap_or("?")
    }
}

/// For the log: `switch to firefox`, `open https://github.com`.
impl std::fmt::Display for Action {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Switch { app, .. } => write!(f, "switch to {app}"),
            Self::Open(url) => write!(f, "open {url}"),
        }
    }
}

/// Whether `text` is `start`, or goes on with another word.
pub fn starts_with_words(text: &str, start: &str) -> bool {
    text.strip_prefix(start)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(' '))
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
        let phrases = config.phrases();
        assert!(phrases.contains(&("go code".into(), 4)));
        assert!(phrases.contains(&("go intel li j".into(), 4)));
        assert_eq!(
            config.commands[4].action,
            Action::Switch {
                app: "jetbrains-idea".into(),
                class: None
            }
        );
        assert!(phrases.contains(&("go g tchat".into(), 6)));
        assert!(phrases.contains(&("go g chatte".into(), 6)));
        assert!(phrases.contains(&("go github".into(), 5)));
        assert!(phrases.contains(&("ouvre github".into(), 5)));
        assert_eq!(
            config.commands[5].action,
            Action::Open("https://github.com".into())
        );
        assert_eq!(config.listen.end_silence, Duration::from_millis(300));
        assert_eq!(config.listen.microphone, None);
        assert!(config.notification.enabled);
        assert_eq!(config.debug.record_dir, None);
    }

    #[test]
    fn the_record_dir_expands_home() {
        let dir = |line: &str| {
            Config::parse(&format!(
                "min_confidence = 0.5\n[debug]\n{line}\n\
                 [[command]]\nsay = [\"a\"]\nswitch = \"a\"\n"
            ))
            .map(|config| config.debug.record_dir)
        };
        assert_eq!(dir("record_dir = \"\""), Ok(None));
        assert_eq!(dir("record_dir = \"/tmp/a\""), Ok(Some("/tmp/a".into())));
        assert_eq!(
            dir("record_dir = \"~/data/segments\""),
            Ok(Some(sys::home().join("data/segments")))
        );
    }

    #[test]
    fn settings_are_optional() {
        let config = Config::parse(
            "min_confidence = 0.5\n\
             [listen]\nend_silence_ms = 250\nmicrophone = \" alsa_input.pci \"\n\
             [notification]\ntype = \"freedesktop\"\n\
             [[command]]\nsay = [\"a\"]\nswitch = \"a\"\n",
        )
        .unwrap();
        assert_eq!(config.listen.end_silence, Duration::from_millis(250));
        assert_eq!(config.listen.buffer, Duration::from_millis(16));
        assert_eq!(config.listen.microphone.as_deref(), Some("alsa_input.pci"));
        assert_eq!(config.notification.kind, NotificationKind::Freedesktop);
        assert_eq!(config.notification.duration, Duration::from_secs(1));
    }

    #[test]
    fn phrases_are_lower_case_with_single_spaces() {
        let config = Config::parse(
            "min_confidence = 0.5\n\
             [[command]]\nsay = [\" \", \"Go  Visual Code \"]\nswitch = \"code\"\nclass = \"Code\"\n",
        )
        .unwrap();
        assert_eq!(config.phrases(), [("go visual code".to_string(), 0)]);
        assert_eq!(config.commands[0].first_phrase(), "Go  Visual Code");
        assert_eq!(
            config.commands[0].action,
            Action::Switch {
                app: "code".into(),
                class: Some("Code".into())
            }
        );
    }

    fn command(lines: &str) -> Result<Config, String> {
        Config::parse(&format!(
            "min_confidence = 0.6\n[[command]]\nsay = [\"a\"]\n{lines}"
        ))
    }

    #[test]
    fn a_prefix_is_refused_with_what_to_do() {
        let message = Config::parse(
            "prefix = \"go\"\nmin_confidence = 0.6\n\
             [[command]]\nsay = [\"a\"]\nswitch = \"a\"\n",
        )
        .unwrap_err();
        assert!(message.contains("line 1"), "{message}");
        assert!(message.contains("whole phrases"), "{message}");
    }

    #[test]
    fn a_command_opens_a_url() {
        let config = command("open = \"https://github.com\"\n").unwrap();
        let action = &config.commands[0].action;
        assert_eq!(action, &Action::Open("https://github.com".into()));
        assert_eq!(action.to_string(), "open https://github.com");
        assert!(command("open = \"http://localhost:8080/a?b#c\"\n").is_ok());
        assert!(command("open = \"HTTPS://GitHub.com\"\n").is_ok());
    }

    #[test]
    fn a_command_does_one_thing() {
        for (lines, error) in [
            ("", "no switch or open"),
            (
                "switch = \"firefox\"\nopen = \"https://github.com\"\n",
                "switch or open, not both",
            ),
            (
                "open = \"https://github.com\"\nclass = \"x\"\n",
                "class only goes with switch",
            ),
            ("open = \"file:///etc/passwd\"\n", "isn't an http(s) URL"),
            ("open = \"github.com\"\n", "isn't an http(s) URL"),
            ("open = \"https://\"\n", "isn't an http(s) URL"),
            ("open = \"https://a b\"\n", "isn't an http(s) URL"),
        ] {
            let message = command(lines).unwrap_err();
            assert!(message.contains(error), "{lines}: {message}");
            // On the command's line, as TOML's own errors.
            assert!(message.contains("line 2"), "{lines}: {message}");
        }
    }

    #[test]
    fn bad_configs_are_refused() {
        let command = "[[command]]\nsay = [\"a\"]\nswitch = \"a\"\n";
        let bad = [
            "min_confidence = 0.6\n".to_string(),
            format!("min_confidence = 0.6\n{command}{command}"),
            format!("min_confidence = 0.6\ntypo = 1\n{command}"),
            command.to_string(),
            format!("min_confidence = 0.6\n[listen]\nbuffer_ms = 0\n{command}"),
            format!("min_confidence = 0.6\n[listen]\ngain = 0\n{command}"),
            format!("min_confidence = 1.5\n{command}"),
            format!(
                "min_confidence = 0.6\n[listen]\nmin_speech_ms = 900\nmax_speech_ms = 800\n{command}"
            ),
            format!("min_confidence = 0.6\n[notification]\nduration_ms = 0\n{command}"),
            format!("min_confidence = 0.6\n[notification]\ntype = \"x\"\n{command}"),
            format!("min_confidence = 0.6\n[debug]\nrecord_dir = \"x\"\n{command}"),
        ];
        for text in bad {
            assert!(Config::parse(&text).is_err(), "{text}");
        }
    }
}
