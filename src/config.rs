//! The commands voicy answers to, and its few settings, from
//! ~/.config/voicy/config.jsonc.
//!
//! The doc comments of what the file holds are for the user: they go into its
//! JSON schema, which editors show.

use std::path::{Path, PathBuf};

use schemars::transform::{RecursiveTransform, Transform as _};
use schemars::{JsonSchema, Schema};
use serde::Deserialize;

use crate::keyboard::Chord;
use crate::sys;

/// Written on first run.
pub const DEFAULT: &str = include_str!("config.jsonc");

/// voicy's config: the commands it obeys, and a few settings.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Where the editor finds this schema. voicy writes it next to the config.
    #[serde(default, rename = "$schema")]
    _schema: Option<String>,
    /// Default: 0.6. Vosk's confidence in each word it heard, from 0 to 1. A
    /// command heard with a word below this is ignored, and the notification asks
    /// "Switch to ...?" instead. Higher: fewer commands by mistake, more commands
    /// missed. `voicy learn` suggests the best for your voice and microphone. A
    /// command may have its own.
    #[serde(default = "default_min_confidence", deserialize_with = "confidence")]
    #[schemars(range(min = 0, max = 1))]
    pub min_confidence: f64,
    /// Default: true. Whether voicy shows what it does on a command, e.g. "Switch
    /// to Firefox", or asks "Switch to Firefox?" when it heard it too unsure.
    /// Errors always show.
    #[serde(default = "yes")]
    pub notifications: bool,
    /// Where voicy records the audio of each segment it decodes, with about 1 s
    /// before and after it: one 16 kHz mono WAV each, named after the time and
    /// what voicy did, e.g. `20261213-163659.042_action_kit-firefox_0.98.wav`. To
    /// replay a command fired by mistake, and make it a test, see
    /// <https://github.com/tomsquest/voicy/blob/main/docs/debug.md>.
    ///
    /// WARNING: this records your speech, and keeps it until you delete it: the
    /// short utterances voicy decodes, or drops though they say a command, which
    /// include words of your conversations.
    ///
    /// Empty (default): off. Otherwise an absolute path, or one starting with ~/,
    /// e.g. "~/Dev/voicy/data/segments".
    #[serde(default, deserialize_with = "dir")]
    #[schemars(with = "String")]
    pub record_dir: Option<PathBuf>,
    /// The commands, as many as you like.
    #[schemars(length(min = 1))]
    pub commands: Vec<Command>,
}

fn default_min_confidence() -> f64 {
    0.6
}

fn yes() -> bool {
    true
}

/// A directory, `~/` expanded; `None` when empty.
fn dir<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<PathBuf>, D::Error> {
    let text = String::deserialize(deserializer)?;
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let dir = match text.strip_prefix("~/") {
        Some(rest) => sys::home().join(rest),
        None => PathBuf::from(text),
    };
    // voicy runs as a service, from no directory of the user's.
    if !dir.is_absolute() {
        return Err(serde::de::Error::custom(
            "record_dir: an absolute path, or one starting with ~/ (and HOME set)",
        ));
    }
    Ok(Some(dir))
}

/// Trimmed; `None` when blank.
fn text<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    let text = String::deserialize(deserializer)?;
    let text = text.trim();
    Ok((!text.is_empty()).then(|| text.into()))
}

fn confidence<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<f64, D::Error> {
    let confidence = f64::deserialize(deserializer)?;
    if !(0.0..=1.0).contains(&confidence) {
        return Err(serde::de::Error::custom("a confidence is from 0 to 1"));
    }
    Ok(confidence)
}

/// A command's own [`confidence`].
fn own_confidence<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<f64>, D::Error> {
    confidence(deserializer).map(Some)
}

/// What you say, and what voicy then does.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Command {
    /// The phrases it answers to, whole: "kit claude", "kit wikipedia". You choose
    /// the words, but a phrase you also say in conversation fires there too:
    /// "kit claude" is safer than "claude". Words of the French model's vocabulary
    /// only: voicy warns, when it starts listening, about a phrase it can't
    /// hear. Spell a word the model doesn't know with words that sound like it:
    /// "kit", for KITT. A phrase in two commands is an error.
    #[schemars(length(min = 1))]
    pub trigger: Vec<String>,
    /// What it does, in order. Each action waits for the one before: a switch
    /// or an open, for the app to be in front, 5 s at most; a run, for its command to end.
    /// When one fails, the rest is dropped.
    #[schemars(with = "Vec<RawAction>", length(min = 1))]
    pub actions: Vec<Action>,
    /// In place of the general one, for this command only: higher for a command
    /// that does harm by mistake, e.g. 0.95.
    #[serde(default, deserialize_with = "own_confidence")]
    #[schemars(with = "f64", range(min = 0, max = 1))]
    pub min_confidence: Option<f64>,
    /// What voicy shows on this command, e.g. "Second tab". Default: what its first
    /// action does, e.g. "Switch to Firefox".
    #[serde(default, deserialize_with = "text")]
    #[schemars(with = "String")]
    pub notification_text: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "RawAction")]
pub enum Action {
    /// An app, by its desktop file id.
    Switch(String),
    /// An http(s) URL, for the default browser.
    Open(String),
    /// A shell command.
    Run(String),
    Keys(Chord),
}

/// One thing to do: one of switch, open, run and keys.
#[derive(Default, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
#[schemars(rename = "Action", extend("oneOf" = [
    {"required": ["switch"]},
    {"required": ["open"]},
    {"required": ["run"]},
    {"required": ["keys"]},
]))]
struct RawAction {
    /// Switches to an app, by its desktop file id: the name of its .desktop file
    /// without ".desktop" (in the applications folder of the XDG data dirs:
    /// ~/.local/share/applications, /usr/share/applications, Flatpak's...).
    /// voicy raises the app's most recent window; when the app is already in
    /// front, the next of its windows; with no window, it launches the app. If it
    /// launches an app already open, the app's windows have another class: set it
    /// as `StartupWMClass` in a copy of the .desktop file, in
    /// ~/.local/share/applications.
    #[schemars(with = "String")]
    switch: Option<String>,
    /// Opens a web page, by its URL, http:// or https:// only. voicy brings the
    /// default browser to the front, and has it open the page. The next action
    /// waits for the browser to be in front, not for the page: put a
    /// `{"run": "sleep 0.5"}` between them.
    #[schemars(with = "String")]
    open: Option<String>,
    /// Runs a shell command (sh), e.g. "murmure --transcription". What it
    /// prints as errors goes to voicy's log; if it exits with an error, a
    /// notification says so. The next action waits for it to end: to start an
    /// app that stays open, end it with &.
    #[schemars(with = "String")]
    run: Option<String>,
    /// Presses keys, in the window in front: "enter", "alt+f4",
    /// "ctrl+shift+e". The modifiers are ctrl, shift, alt, altgr and super. Keys
    /// are named after the US layout: on another, "a" is the key at that place.
    #[schemars(with = "String")]
    keys: Option<String>,
}

impl TryFrom<RawAction> for Action {
    type Error = String;

    fn try_from(raw: RawAction) -> Result<Self, String> {
        let mut actions = [
            raw.switch.map(|app| Ok(Self::Switch(app))),
            raw.open.map(|url| {
                // xdg-open would open anything else too: a file, a command's scheme.
                match host(&url) {
                    Some(_) => Ok(Self::Open(url)),
                    None => Err(format!("open: \"{url}\" isn't an http(s) URL")),
                }
            }),
            raw.run.map(|command| match command.trim() {
                "" => Err("run: no command".into()),
                _ => Ok(Self::Run(command)),
            }),
            raw.keys.map(|keys| {
                keys.parse()
                    .map(Self::Keys)
                    .map_err(|e| format!("keys: {e}"))
            }),
        ]
        .into_iter()
        .flatten();
        match (actions.next(), actions.next()) {
            (Some(action), None) => action,
            (None, _) => Err("no switch, open, run or keys".into()),
            _ => Err("an action does one thing: write several, {...}, {...}".into()),
        }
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
    /// `$XDG_CONFIG_HOME/voicy/config.jsonc`, or `~/.config/voicy/config.jsonc`.
    pub fn default_path() -> PathBuf {
        sys::xdg_dir("XDG_CONFIG_HOME", ".config").join("voicy/config.jsonc")
    }

    /// Writes the default config at `path`, if there is none, and the schema
    /// next to it, which a new voicy may change.
    pub fn create(path: &Path) -> Result<(), String> {
        if !path.exists() {
            sys::write(path, DEFAULT)?;
            eprintln!("wrote the default config to {}", path.display());
        }
        let schema = path.with_file_name("schema.json");
        let text = schema_text();
        if std::fs::read_to_string(&schema).is_ok_and(|old| old == text) {
            return Ok(());
        }
        // Only the editor needs it.
        if let Err(message) = sys::write(&schema, &text) {
            eprintln!("warning: the config's schema: {message}");
        }
        Ok(())
    }

    /// The commands, one per line: their phrases, then what they do.
    pub fn list(&self) -> String {
        let rows: Vec<(String, String)> = self
            .commands
            .iter()
            .map(|command| (command.trigger.join(" | "), command.what_it_does()))
            .collect();
        let width = rows
            .iter()
            .map(|(phrases, _)| phrases.chars().count())
            .max();
        let width = width.unwrap_or(0);
        rows.iter().fold(String::new(), |list, (phrases, does)| {
            list + &format!("{phrases:width$}  {does}\n")
        })
    }

    /// Reads the config, writing the default one first if there is none.
    pub fn load(path: &Path) -> Result<Self, String> {
        Self::create(path)?;
        Self::read(path)
    }

    pub fn read(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(sys::at(path))?;
        Self::parse(&text).map_err(sys::at(path))
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        let config: Self = json5::from_str(text).map_err(|e| e.to_string())?;
        if config.commands.is_empty() {
            return Err("commands: none".into());
        }
        let phrases = config.phrases();
        for (i, (phrase, _)) in phrases.iter().enumerate() {
            if phrases[..i].iter().any(|(other, _)| other == phrase) {
                return Err(format!("\"{phrase}\" is in two commands"));
            }
        }
        for command in &config.commands {
            if command
                .trigger
                .iter()
                .all(|phrase| phrase.trim().is_empty())
            {
                return Err(format!(
                    "the command to {} has no trigger",
                    command.what_it_does()
                ));
            }
            if command.actions.is_empty() {
                return Err(format!("\"{}\": no actions", command.first_phrase()));
            }
        }
        Ok(config)
    }

    /// The confidence command `i` takes.
    pub fn min_confidence(&self, i: usize) -> f64 {
        self.commands[i]
            .min_confidence
            .unwrap_or(self.min_confidence)
    }

    /// Whether a command has such an action.
    pub fn any_action(&self, wanted: impl Fn(&Action) -> bool) -> bool {
        self.commands
            .iter()
            .flat_map(|command| &command.actions)
            .any(wanted)
    }

    /// Every phrase voicy listens for, lower case, and the index of its command.
    pub fn phrases(&self) -> Vec<(String, usize)> {
        self.commands
            .iter()
            .enumerate()
            .flat_map(|(i, command)| {
                command
                    .trigger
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
        self.trigger
            .iter()
            .map(|phrase| phrase.trim())
            .find(|phrase| !phrase.is_empty())
            .unwrap_or("?")
    }

    /// For the log: `switch to firefox, press enter`.
    pub fn what_it_does(&self) -> String {
        let actions: Vec<String> = self.actions.iter().map(ToString::to_string).collect();
        actions.join(", ")
    }
}

/// The config's JSON schema: its options, described, for editors.
fn schema_text() -> String {
    let mut schema = schemars::schema_for!(Config);
    // Rust's, not the file's: a null. The descriptions say them.
    RecursiveTransform(|schema: &mut Schema| {
        schema.remove("default");
    })
    .transform(&mut schema);
    format!("{:#}\n", schema.as_value())
}

/// For the log: `switch to firefox`, `open https://github.com`.
impl std::fmt::Display for Action {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Switch(app) => write!(f, "switch to {app}"),
            Self::Open(url) => write!(f, "open {url}"),
            Self::Run(command) => write!(f, "run {command}"),
            Self::Keys(chord) => write!(f, "press {chord}"),
        }
    }
}

impl Action {
    /// For the log's timings.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Switch(_) => "switch",
            Self::Open(_) => "open",
            Self::Run(_) => "run",
            Self::Keys(_) => "keys",
        }
    }
}

/// Whether `text` is `start`, or goes on with another word.
pub fn starts_with_words(text: &str, start: &str) -> bool {
    text.strip_prefix(start)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(' '))
}

/// Lower case, single spaces: how Vosk writes what it heard.
pub fn words(text: &str) -> String {
    text.split_whitespace()
        .map(str::to_lowercase)
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    const COMMAND: &str = r#"{"trigger": ["a"], "actions": [{"switch": "a"}]}"#;

    /// A config with these settings, and one command.
    fn settings(settings: &str) -> Result<Config, String> {
        Config::parse(&format!("{{{settings} \"commands\": [{COMMAND}]}}"))
    }

    /// A config with one command, "a", with these fields.
    fn command(fields: &str) -> Result<Config, String> {
        Config::parse(&format!(
            "{{\"commands\": [\n{{\"trigger\": [\"a\"], {fields}}}]}}"
        ))
    }

    fn action(action: &str) -> Result<Action, String> {
        command(&format!("\"actions\": [{action}]")).map(|mut c| c.commands[0].actions.remove(0))
    }

    #[test]
    fn the_default_config_parses() {
        let config = Config::parse(DEFAULT).unwrap();
        let actions = |said: &str| {
            let (_, i) = config
                .phrases()
                .into_iter()
                .find(|(p, _)| p == said)
                .unwrap();
            config.commands[i].actions.clone()
        };
        assert_eq!(
            actions("kit settings"),
            [Action::Switch("systemsettings".into())]
        );
        assert_eq!(
            actions("kit wikipedia"),
            [Action::Open("https://en.wikipedia.org".into())]
        );
    }

    /// The default config shows every setting, with its default.
    #[test]
    fn the_default_config_holds_the_defaults() {
        let shown = Config::parse(DEFAULT).unwrap();
        let defaults = settings("").unwrap();
        assert!((shown.min_confidence - defaults.min_confidence).abs() < f64::EPSILON);
        assert_eq!(shown.notifications, defaults.notifications);
        assert_eq!(shown.record_dir, defaults.record_dir);

        let schema: serde_json::Value = serde_json::from_str(&schema_text()).unwrap();
        for option in schema["properties"].as_object().unwrap().keys() {
            assert!(DEFAULT.contains(&format!("\"{option}\":")), "{option}");
        }
    }

    #[test]
    fn the_schema_describes_every_option() {
        let schema: serde_json::Value = serde_json::from_str(&schema_text()).unwrap();
        let action = &schema["$defs"]["Action"];
        for group in [&schema, &schema["$defs"]["Command"], action] {
            for (option, about) in group["properties"].as_object().unwrap() {
                assert!(about["description"].is_string(), "{option}: {about:#}");
            }
        }
        assert_eq!(action["oneOf"].as_array().unwrap().len(), 4);
        assert!(!schema_text().contains("\"default\":"));
    }

    #[test]
    fn the_record_dir_expands_home() {
        let dir = |dir: &str| {
            settings(&format!("\"record_dir\": \"{dir}\",")).map(|config| config.record_dir)
        };
        assert_eq!(dir(""), Ok(None));
        assert_eq!(dir("/tmp/a"), Ok(Some("/tmp/a".into())));
        assert_eq!(
            dir("~/data/segments"),
            Ok(Some(sys::home().join("data/segments")))
        );
    }

    #[test]
    fn a_command_has_its_own_confidence_or_the_general_one() {
        let config = Config::parse(
            r#"{"commands": [
                {"trigger": ["a"], "actions": [{"keys": "enter"}]},
                {"trigger": ["b"], "min_confidence": 0.95, "actions": [{"keys": "enter"}]},
            ]}"#,
        )
        .unwrap();
        let confidences = [0, 1].map(|i| config.min_confidence(i));
        assert!(confidences[0] < 0.61 && confidences[1] > 0.94);
    }

    #[test]
    fn a_blank_notification_text_is_none() {
        let text = |text: &str| {
            let actions = r#""actions": [{"keys": "enter"}]"#;
            let config = command(&format!("{actions}, \"notification_text\": \"{text}\""));
            config.unwrap().commands.remove(0).notification_text
        };
        assert_eq!(text(" Second tab "), Some("Second tab".into()));
        assert_eq!(text(" "), None);
    }

    #[test]
    fn phrases_are_lower_case_with_single_spaces() {
        let config = Config::parse(
            r#"{"min_confidence": 0.5, "commands": [
                {"trigger": [" ", "Go  Visual Code "], "actions": [{"switch": "code"}]}
            ]}"#,
        )
        .unwrap();
        assert_eq!(config.phrases(), [("go visual code".to_string(), 0)]);
        assert_eq!(config.commands[0].first_phrase(), "Go  Visual Code");
    }

    #[test]
    fn a_command_does_its_actions_in_order() {
        let config = command(
            r#""actions": [
                {"switch": "code"},
                {"run": "murmure --transcription"},
                {"keys": "Ctrl+Enter"}
            ]"#,
        )
        .unwrap();
        assert_eq!(config.commands[0].actions[0], Action::Switch("code".into()));
        assert_eq!(
            config.commands[0].what_it_does(),
            "switch to code, run murmure --transcription, press ctrl+enter"
        );
    }

    #[test]
    fn lists_the_commands_in_columns() {
        let config = Config::parse(
            r#"{"min_confidence": 0.8, "commands": [
                {"trigger": ["à", "go b"], "actions": [{"open": "https://a.b"}]},
                {"trigger": ["go"], "actions": [{"keys": "enter"}, {"run": "a"}]}
            ]}"#,
        )
        .unwrap();
        assert_eq!(
            config.list(),
            "à | go b  open https://a.b\ngo        press enter, run a\n"
        );
    }

    #[test]
    fn a_web_page_is_http() {
        for url in [
            "https://github.com",
            "http://localhost:8080/a?b#c",
            "HTTPS://GitHub.com",
        ] {
            let open = action(&format!("{{\"open\": \"{url}\"}}"));
            assert_eq!(open, Ok(Action::Open(url.into())));
        }
        for url in [
            "file:///etc/passwd",
            "github.com",
            "https://",
            "https://a b",
        ] {
            let message = action(&format!("{{\"open\": \"{url}\"}}")).unwrap_err();
            assert!(message.contains("isn't an http(s) URL"), "{message}");
        }
    }

    #[test]
    fn an_action_does_one_thing() {
        for (text, error) in [
            ("{}", "no switch, open, run or keys"),
            (r#"{"switch": "a", "run": "b"}"#, "one thing"),
            (r#"{"run": " "}"#, "no command"),
            (r#"{"keys": "ctrl+nope"}"#, "nope"),
            (r#"{"press": "a"}"#, "press"),
        ] {
            let message = action(text).unwrap_err();
            assert!(message.contains(error), "{text}: {message}");
            assert!(message.contains("line 2"), "{text}: {message}");
        }
    }

    #[test]
    fn bad_configs_are_refused() {
        for bad in [
            "\"typo\": 1,",
            "\"min_confidence\": 1.5,",
            "\"notifications\": \"kde\",",
            "\"record_dir\": \"x\",",
        ] {
            assert!(settings(bad).is_err(), "{bad}");
        }
        let act = "\"actions\": [{\"keys\": \"a\"}]";
        assert!(command(act).is_ok());
        for bad in [
            "\"actions\": []",
            &format!("{act}, \"min_confidence\": 1.5"),
        ] {
            assert!(command(bad).is_err(), "{bad}");
        }
        for bad in [
            "{\"commands\": []}".to_string(),
            format!("{{\"commands\": [{COMMAND}, {COMMAND}]}}"),
        ] {
            assert!(Config::parse(&bad).is_err(), "{bad}");
        }
    }
}
