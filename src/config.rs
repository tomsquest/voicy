//! The commands voicy answers to, and how it listens, from
//! ~/.config/voicy/config.jsonc.
//!
//! The doc comments of what the file holds are for the user: they go into its
//! JSON schema, which editors show.

use std::path::{Path, PathBuf};
use std::time::Duration;

use schemars::transform::{RecursiveTransform, Transform as _};
use schemars::{JsonSchema, Schema};
use serde::Deserialize;

use crate::keyboard::Chord;
use crate::sys;

/// Written on first run.
pub const DEFAULT: &str = include_str!("config.jsonc");

/// voicy's config: how it listens, and the commands it obeys.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Where the editor finds this schema. voicy writes it next to the config.
    #[serde(default, rename = "$schema")]
    _schema: Option<String>,
    /// Vosk's confidence in each word it heard, from 0 to 1. A command heard
    /// with a word below this is ignored, and the notification asks "Switch to
    /// ...?" instead. Higher: fewer commands by mistake, more commands missed.
    /// A command may have its own.
    #[serde(deserialize_with = "confidence")]
    #[schemars(range(min = 0, max = 1))]
    pub min_confidence: f64,
    #[serde(default)]
    pub listen: Listen,
    #[serde(default)]
    pub notification: Notification,
    #[serde(default)]
    pub debug: Debug,
    /// The commands, as many as you like.
    #[schemars(length(min = 1))]
    pub commands: Vec<Command>,
}

/// How voicy hears a command: what it waits for, and which speech it decodes.
/// All durations are in milliseconds.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Listen {
    /// The microphone voicy listens on. Empty (default): the one chosen for
    /// voicy in the desktop's sound settings, else the system's default. While
    /// voicy listens, it shows there among the apps that record, as "voicy".
    /// `PipeWire` (`WirePlumber`) remembers the choice on each machine, so
    /// that several can share this file.
    ///
    /// Or a `PipeWire` source name, which wins over the sound
    /// settings: list them with `pactl list short sources`. voicy waits 10 s
    /// for a name it can't find, then stops, and notifies the list: Resume,
    /// in the tray, tries again. If that microphone goes away while voicy
    /// listens, `PipeWire` moves voicy to the default one.
    ///
    /// Either way, keep voicy off a Bluetooth headset's microphone: while an app
    /// uses it, the headset leaves its high quality profile (A2DP) for the phone
    /// one (HFP), and music sounds like a phone call.
    #[serde(deserialize_with = "name")]
    #[schemars(with = "String")]
    pub microphone: Option<String>,
    /// Default: 16. The microphone hands its audio over in blocks this long: a
    /// block is only heard once it is whole. Smaller reacts sooner, and wakes
    /// voicy more often: 16 ms costs about 1% of one core more than 128 ms.
    #[serde(rename = "buffer_ms", deserialize_with = "millis")]
    #[schemars(with = "u64", range(min = 1, max = 1000))]
    pub buffer: Duration,
    /// Default: 2. voicy makes the sound this many times louder before decoding
    /// it: said softly, a command is heard with more confidence. Too much finds
    /// commands in conversations, and distorts a loud voice. 1 changes nothing.
    #[schemars(extend("exclusiveMinimum" = 0))]
    pub gain: f32,
    /// Default: true. voicy obeys only your voice, once `voicy learn` has learnt
    /// it; until then, any voice. false: any voice, and what it learnt is kept.
    pub only_my_voice: bool,
    /// Default: true. voicy decodes while you speak. With true, it obeys as soon
    /// as it hears the same command twice, 32 ms apart, often before you finish
    /// its last word. The fastest, for a few percent more of one core while you
    /// speak. A phrase that starts like something longer you say may fire too
    /// soon. false: voicy waits for `early_silence_ms`. A command may have its
    /// own.
    pub while_speaking: bool,
    /// Default: 0.9. The confidence that takes, from 0 to 1, when it is more
    /// than `min_confidence`: half a word is easier to mistake than a whole one.
    #[serde(deserialize_with = "confidence")]
    #[schemars(range(min = 0, max = 1))]
    pub while_speaking_confidence: f64,
    /// Default: 48. The short silence after a command not obeyed yet. Once it
    /// lasts this long, if voicy heard exactly one command, with at least
    /// `min_confidence`, it obeys. If not, it goes on listening: a pause in a
    /// command ("kit ... claude") costs nothing. A command whose words start
    /// another one's ("code", with "code review") waits for `end_silence_ms`.
    /// Shorter reacts sooner, in steps of 16 ms. As long as `end_silence_ms`, and
    /// with `while_speaking` false, voicy waits for the end of what you say.
    #[serde(rename = "early_silence_ms", deserialize_with = "some_time")]
    #[schemars(with = "u64", range(min = 1))]
    pub early_silence: Duration,
    /// Default: 300. The silence that ends what you say: voicy then decides with
    /// all of it, if it hasn't obeyed yet. Shorter may cut a command in two when
    /// you pause in it; then neither half is a command.
    #[serde(rename = "end_silence_ms", deserialize_with = "some_time")]
    #[schemars(with = "u64", range(min = 1))]
    pub end_silence: Duration,
    /// Default: 200. Shorter speech is a noise (a click, a cough): it isn't
    /// decoded. At most `max_speech_ms`.
    #[serde(rename = "min_speech_ms", deserialize_with = "millis")]
    #[schemars(with = "u64")]
    pub min_speech: Duration,
    /// Default: 2000. Longer speech is conversation: it isn't decoded. A command
    /// said at its start is obeyed all the same, before voicy knows how long it
    /// lasts.
    #[serde(rename = "max_speech_ms", deserialize_with = "millis")]
    #[schemars(with = "u64")]
    pub max_speech: Duration,
    /// Default: 500. Speech is only decoded after at least this much silence:
    /// commands aren't said in the middle of a sentence. A noise shorter than
    /// `min_speech_ms` doesn't break it. Right after a command, another may
    /// follow sooner: once `end_silence_ms` has passed.
    #[serde(rename = "min_gap_ms", deserialize_with = "millis")]
    #[schemars(with = "u64")]
    pub min_gap: Duration,
}

impl Default for Listen {
    fn default() -> Self {
        let ms = Duration::from_millis;
        Self {
            microphone: None,
            buffer: ms(16),
            gain: 2.0,
            only_my_voice: true,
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

/// What voicy shows on a command: the action, e.g. "Switch to Firefox", or a
/// question when it heard the command too unsure (`min_confidence`): "Switch to
/// Claude?". Anything else it hears shows nothing. A command may have its own.
///
/// Errors (an action that fails, voicy that stops listening) always show, as
/// desktop notifications, whatever the settings here.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Notification {
    /// Default: true.
    pub enabled: bool,
    /// Default: "kde". Where it shows.
    #[serde(rename = "type")]
    pub kind: NotificationKind,
    /// Default: 1000. How long it stays, in milliseconds. Over 1800 changes
    /// nothing for "kde".
    #[serde(rename = "duration_ms", deserialize_with = "some_time")]
    #[schemars(with = "u64", range(min = 1))]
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
#[derive(Debug, Clone, Default, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Debug {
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
    /// Empty: off. Otherwise an absolute path, or one starting with ~/, e.g.
    /// "~/Dev/voicy/data/segments".
    #[serde(deserialize_with = "dir")]
    #[schemars(with = "String")]
    pub record_dir: Option<PathBuf>,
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

/// [`millis`], not 0.
fn some_time<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Duration, D::Error> {
    let time = millis(deserializer)?;
    if time.is_zero() {
        return Err(serde::de::Error::custom("must be more than 0"));
    }
    Ok(time)
}

fn confidence<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<f64, D::Error> {
    let confidence = f64::deserialize(deserializer)?;
    if !(0.0..=1.0).contains(&confidence) {
        return Err(serde::de::Error::custom("a confidence is from 0 to 1"));
    }
    Ok(confidence)
}

/// A command's own [`some_time`].
fn own_time<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Duration>, D::Error> {
    some_time(deserializer).map(Some)
}

/// A command's own [`confidence`].
fn own_confidence<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<f64>, D::Error> {
    confidence(deserializer).map(Some)
}

#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq, Hash, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum NotificationKind {
    /// Plasma's on-screen display, the one for the volume, in the middle of the
    /// screen you are on. Plasma keeps it 1.8 s at most; voicy closes it sooner,
    /// after `duration_ms`. A volume change just after a command shows in the
    /// same display, and may be closed early too.
    #[default]
    Kde,
    /// A desktop notification, in a corner, as any app sends (works with any
    /// desktop). voicy closes it after `duration_ms`, and it stays out of the
    /// notification history.
    Freedesktop,
}

/// What you say, and what voicy then does. `min_confidence`, `listen` and
/// `notification` replace the general settings, for this command only.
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
    /// Higher than the general one for a command that does harm by mistake.
    #[serde(default, deserialize_with = "own_confidence")]
    #[schemars(with = "f64", range(min = 0, max = 1))]
    pub min_confidence: Option<f64>,
    #[serde(default)]
    pub listen: CommandListen,
    #[serde(default)]
    pub notification: CommandNotification,
}

/// How voicy hears this command.
#[derive(Debug, Clone, Default, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct CommandListen {
    /// Whether voicy obeys this command before you finish its last word. false:
    /// it waits for a short silence.
    #[schemars(with = "bool")]
    pub while_speaking: Option<bool>,
}

/// What voicy shows on this command.
#[derive(Debug, Clone, Default, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct CommandNotification {
    #[schemars(with = "bool")]
    pub enabled: Option<bool>,
    /// Default: what the first action does, e.g. "Switch to Firefox".
    #[schemars(with = "String")]
    pub text: Option<String>,
    #[serde(rename = "type")]
    #[schemars(with = "NotificationKind")]
    pub kind: Option<NotificationKind>,
    /// How long it stays, in milliseconds.
    #[serde(rename = "duration_ms", deserialize_with = "own_time")]
    #[schemars(with = "u64", range(min = 1))]
    pub duration: Option<Duration>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "RawAction")]
pub enum Action {
    Switch {
        /// Desktop file id of the app.
        app: String,
        /// Window class, when neither the desktop id nor its `StartupWMClass` matches.
        class: Option<String>,
    },
    /// An http(s) URL, for the default browser.
    Open(String),
    /// A shell command.
    Run(String),
    Keys(Chord),
    Wait(Duration),
}

/// One thing to do: one of switch, open, run, keys and `wait_ms`.
#[derive(Default, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
#[schemars(rename = "Action", extend("oneOf" = [
    {"required": ["switch"]},
    {"required": ["open"]},
    {"required": ["run"]},
    {"required": ["keys"]},
    {"required": ["wait_ms"]},
]))]
struct RawAction {
    /// Switches to an app, by its desktop file id: the name of its .desktop file
    /// without ".desktop" (in the applications folder of the XDG data dirs:
    /// ~/.local/share/applications, /usr/share/applications, Flatpak's...).
    /// voicy raises the app's most recent window; when the app is already in
    /// front, the next of its windows; with no window, it launches the app.
    #[schemars(with = "String")]
    switch: Option<String>,
    /// With switch only: the app's window class, when it is neither the desktop
    /// id nor the desktop file's `StartupWMClass`, so that voicy finds its
    /// windows.
    #[schemars(with = "String")]
    class: Option<String>,
    /// Opens a web page, by its URL, http:// or https:// only. voicy brings the
    /// default browser to the front, and has it open the page. The next action
    /// waits for the browser to be in front, not for the page: put a `wait_ms`
    /// between them.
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
    /// Waits, in milliseconds, before the next action.
    #[schemars(with = "u64")]
    wait_ms: Option<u64>,
}

impl TryFrom<RawAction> for Action {
    type Error = String;

    fn try_from(raw: RawAction) -> Result<Self, String> {
        if raw.class.is_some() && raw.switch.is_none() {
            return Err("class only goes with switch".into());
        }
        let class = raw.class;
        let mut actions = [
            raw.switch.map(|app| Ok(Self::Switch { app, class })),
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
            raw.wait_ms
                .map(|ms| Ok(Self::Wait(Duration::from_millis(ms)))),
        ]
        .into_iter()
        .flatten();
        match (actions.next(), actions.next()) {
            (Some(action), None) => action,
            (None, _) => Err("no switch, open, run, keys or wait_ms".into()),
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
            let old = path.with_extension("toml");
            if old.exists() {
                eprintln!(
                    "warning: {} is no longer read: copy your commands from it",
                    old.display()
                );
            }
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
        let listen = &config.listen;
        if !(1..=1000).contains(&listen.buffer.as_millis()) {
            return Err("listen.buffer_ms: from 1 to 1000".into());
        }
        if !(listen.gain > 0.0 && listen.gain.is_finite()) {
            return Err("listen.gain: more than 0".into());
        }
        if listen.min_speech > listen.max_speech {
            return Err("listen.min_speech_ms: at most max_speech_ms".into());
        }
        if let Some(dir) = &config.debug.record_dir
            && !dir.is_absolute()
        {
            // voicy runs as a service, from no directory of the user's.
            return Err("debug.record_dir: an absolute path, or one starting with ~/".into());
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

    /// Whether command `i` is obeyed before its last word is over.
    pub fn while_speaking(&self, i: usize) -> bool {
        self.commands[i]
            .listen
            .while_speaking
            .unwrap_or(self.listen.while_speaking)
    }

    /// Whether a command has such an action.
    pub fn any_action(&self, wanted: impl Fn(&Action) -> bool) -> bool {
        self.commands
            .iter()
            .flat_map(|command| &command.actions)
            .any(wanted)
    }

    /// Whether any command is obeyed before its last word is over.
    pub fn any_while_speaking(&self) -> bool {
        (0..self.commands.len()).any(|i| self.while_speaking(i))
    }

    /// The notification of `command`, but for its text.
    pub fn notification(&self, command: &Command) -> Notification {
        let (general, own) = (&self.notification, &command.notification);
        Notification {
            enabled: own.enabled.unwrap_or(general.enabled),
            kind: own.kind.unwrap_or(general.kind),
            duration: own.duration.unwrap_or(general.duration),
        }
    }

    /// Whether a command shows notifications of this kind.
    pub fn shows(&self, kind: NotificationKind) -> bool {
        self.commands.iter().any(|command| {
            let how = self.notification(command);
            how.enabled && how.kind == kind
        })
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
    // Rust's, not the file's: a Duration, a null. The descriptions say them.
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
            Self::Switch { app, .. } => write!(f, "switch to {app}"),
            Self::Open(url) => write!(f, "open {url}"),
            Self::Run(command) => write!(f, "run {command}"),
            Self::Keys(chord) => write!(f, "press {chord}"),
            Self::Wait(time) => write!(f, "wait {} ms", time.as_millis()),
        }
    }
}

impl Action {
    /// For the log's timings.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Switch { .. } => "switch",
            Self::Open(_) => "open",
            Self::Run(_) => "run",
            Self::Keys(_) => "keys",
            Self::Wait(_) => "wait",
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
        Config::parse(&format!(
            "{{\"min_confidence\": 0.6, {settings} \"commands\": [{COMMAND}]}}"
        ))
    }

    /// A config with one command, "a", with these fields.
    fn command(fields: &str) -> Result<Config, String> {
        Config::parse(&format!(
            "{{\"min_confidence\": 0.6, \"commands\": [\n{{\"trigger\": [\"a\"], {fields}}}]}}"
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
            [Action::Switch {
                app: "systemsettings".into(),
                class: None
            }]
        );
        assert_eq!(
            actions("kit wikipedia"),
            [Action::Open("https://en.wikipedia.org".into())]
        );
        assert_eq!(config.listen.microphone, None);
        assert_eq!(config.debug.record_dir, None);
    }

    /// The default config shows every general setting, with its default.
    #[test]
    fn the_default_config_holds_the_defaults() {
        let config = Config::parse(DEFAULT).unwrap();
        let debug = |value: &dyn std::fmt::Debug| format!("{value:?}");
        assert_eq!(debug(&config.listen), debug(&Listen::default()));
        assert_eq!(debug(&config.notification), debug(&Notification::default()));

        let schema: serde_json::Value = serde_json::from_str(&schema_text()).unwrap();
        for group in ["Listen", "Notification", "Debug"] {
            for option in schema["$defs"][group]["properties"]
                .as_object()
                .unwrap()
                .keys()
            {
                assert!(DEFAULT.contains(&format!("\"{option}\":")), "{option}");
            }
        }
    }

    #[test]
    fn the_schema_describes_every_option() {
        let schema: serde_json::Value = serde_json::from_str(&schema_text()).unwrap();
        let groups = schema["$defs"].as_object().unwrap();
        assert!(groups.contains_key("Listen"), "{groups:?}");
        let action = &schema["$defs"]["Action"];
        for option in ["switch", "class", "open", "run", "keys", "wait_ms"] {
            let description = &action["properties"][option]["description"];
            assert!(description.is_string(), "{option}: {action:#}");
        }
        assert_eq!(action["oneOf"].as_array().unwrap().len(), 5);
        assert!(!schema_text().contains("\"default\":"));
    }

    #[test]
    fn the_record_dir_expands_home() {
        let dir = |dir: &str| {
            settings(&format!("\"debug\": {{\"record_dir\": \"{dir}\"}},"))
                .map(|config| config.debug.record_dir)
        };
        assert_eq!(dir(""), Ok(None));
        assert_eq!(dir("/tmp/a"), Ok(Some("/tmp/a".into())));
        assert_eq!(
            dir("~/data/segments"),
            Ok(Some(sys::home().join("data/segments")))
        );
    }

    #[test]
    fn settings_are_optional() {
        let config = settings(
            r#""listen": {"end_silence_ms": 250, "microphone": " alsa_input.pci "},
               "notification": {"type": "freedesktop"},"#,
        )
        .unwrap();
        assert_eq!(config.listen.end_silence, Duration::from_millis(250));
        assert_eq!(config.listen.buffer, Duration::from_millis(16));
        assert_eq!(config.listen.microphone.as_deref(), Some("alsa_input.pci"));
        assert_eq!(config.notification.kind, NotificationKind::Freedesktop);
        assert_eq!(config.notification.duration, Duration::from_secs(1));
    }

    #[test]
    fn a_command_has_its_own_settings_or_the_general_ones() {
        let config = Config::parse(
            r#"{
                "min_confidence": 0.6,
                "notification": {"duration_ms": 700},
                "commands": [
                    {"trigger": ["a"], "actions": [{"keys": "enter"}]},
                    {
                        "trigger": ["b"],
                        "min_confidence": 0.95,
                        "listen": {"while_speaking": false},
                        "notification": {"enabled": false, "type": "freedesktop", "duration_ms": 2000},
                        "actions": [{"keys": "enter"}],
                    },
                ],
            }"#,
        )
        .unwrap();
        let confidences = [0, 1].map(|i| config.min_confidence(i));
        assert!(confidences[0] < 0.61 && confidences[1] > 0.94);
        assert_eq!([0, 1].map(|i| config.while_speaking(i)), [true, false]);
        assert!(config.any_while_speaking());
        let [general, own] = [0, 1].map(|i| config.notification(&config.commands[i]));
        assert!(general.enabled && !own.enabled);
        assert_eq!(general.kind, NotificationKind::Kde);
        assert_eq!(own.kind, NotificationKind::Freedesktop);
        assert_eq!(general.duration, Duration::from_millis(700));
        assert_eq!(own.duration, Duration::from_secs(2));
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
                {"switch": "code", "class": "Code"},
                {"run": "murmure --transcription"},
                {"wait_ms": 500},
                {"keys": "Ctrl+Enter"}
            ]"#,
        )
        .unwrap();
        assert_eq!(
            config.commands[0].actions[0],
            Action::Switch {
                app: "code".into(),
                class: Some("Code".into())
            }
        );
        assert_eq!(
            config.commands[0].what_it_does(),
            "switch to code, run murmure --transcription, wait 500 ms, press ctrl+enter"
        );
    }

    #[test]
    fn lists_the_commands_in_columns() {
        let config = Config::parse(
            r#"{"min_confidence": 0.8, "commands": [
                {"trigger": ["à", "go b"], "actions": [{"open": "https://a.b"}]},
                {"trigger": ["go"], "actions": [{"keys": "enter"}, {"wait_ms": 5}]}
            ]}"#,
        )
        .unwrap();
        assert_eq!(
            config.list(),
            "à | go b  open https://a.b\ngo        press enter, wait 5 ms\n"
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
            ("{}", "no switch, open, run, keys or wait_ms"),
            (r#"{"switch": "a", "run": "b"}"#, "one thing"),
            (
                r#"{"run": "b", "class": "x"}"#,
                "class only goes with switch",
            ),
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
            "\"listen\": {\"buffer_ms\": 0},",
            "\"listen\": {\"gain\": 0},",
            "\"listen\": {\"min_speech_ms\": 900, \"max_speech_ms\": 800},",
            "\"notification\": {\"duration_ms\": 0},",
            "\"notification\": {\"type\": \"x\"},",
            "\"debug\": {\"record_dir\": \"x\"},",
        ] {
            assert!(settings(bad).is_err(), "{bad}");
        }
        let act = "\"actions\": [{\"keys\": \"a\"}]";
        assert!(command(act).is_ok());
        for bad in [
            "\"actions\": []",
            &format!("{act}, \"min_confidence\": 1.5"),
            &format!("{act}, \"notification\": {{\"duration_ms\": 0}}"),
            &format!("{act}, \"listen\": {{\"gain\": 3}}"),
        ] {
            assert!(command(bad).is_err(), "{bad}");
        }
        for bad in [
            "{\"min_confidence\": 0.6, \"commands\": []}".to_string(),
            format!("{{\"commands\": [{COMMAND}]}}"),
            format!("{{\"min_confidence\": 1.5, \"commands\": [{COMMAND}]}}"),
            format!("{{\"min_confidence\": 0.6, \"commands\": [{COMMAND}, {COMMAND}]}}"),
        ] {
            assert!(Config::parse(&bad).is_err(), "{bad}");
        }
    }
}
