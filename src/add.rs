//! `voicy command add`: asks for a command, finds words the model knows for
//! what the user says, and writes it into the config.

use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use serde_json::json;

use crate::config::{self, Action, Command, CommandListen, CommandNotification, Config};
use crate::replay::{self, Mistakes, Recording};
use crate::segmenter::{FRAME_DURATION, Frame, Moment};
use crate::vosk::Model;
use crate::{Ears, Respond, audio, jsonc, segmenter, service, switch, sys};

/// How many times the user says the phrase.
const TAKES: usize = 3;
/// How long the user has to say it, each time.
const TAKE: Duration = Duration::from_secs(6);
/// How many spellings are tried on the recordings: each takes up to half a second.
const TRIED: usize = 12;
/// How many of them are shown.
const SHOWN: usize = 5;

/// Adds a command to the config, for `phrase` if given, else asked.
pub fn run(path: &Path, phrase: Option<&str>) -> Result<(), String> {
    let config = Config::load(path)?;
    let model = Model::load()?;
    let phrase = match phrase {
        Some(phrase) => checked(phrase, &config)?,
        None => until_right("What will you say? e.g. go firefox", |phrase| {
            checked(phrase, &config)
        })?,
    };
    let (action, text) = ask_action()?;

    let triggers = match Unknown::of(&phrase, |word| model.knows(word)) {
        None => vec![phrase.clone()],
        Some(unknown) => {
            println!(
                "\nThe model doesn't know \"{}\": say the phrase {TAKES} times, as you will say\n\
                 it, and voicy finds words it knows that sound like it.",
                unknown.words
            );
            if !sys::ask("Ready?", true)? {
                return Err("nothing added".into());
            }
            let takes = record(&config, &phrase)?;
            println!("Trying spellings...");
            let spellings = spellings(&unknown, &model, &config, &takes)?;
            choose(&spellings, |triggers| {
                mistakes(triggers, &model, &config, &takes)
            })?
        }
    };

    let entry = entry(&phrase, &triggers, &action, text.as_deref());
    println!("\n{entry}\n");
    if !sys::ask(&format!("Add it to {}?", path.display()), true)? {
        return Err("nothing added".into());
    }
    // Read only now: the user may have edited it meanwhile.
    let old = std::fs::read_to_string(path).map_err(sys::at(path))?;
    let new = added(&old, &entry).ok_or_else(|| {
        format!(
            "couldn't add to {}; put this in \"commands\":\n{entry}",
            path.display()
        )
    })?;
    sys::write(path, &new)?;
    service::reload()
}

/// The config with `entry` as its last command, if that makes a right one.
fn added(config: &str, entry: &str) -> Option<String> {
    let count = |text: &str| Config::parse(text).ok().map(|config| config.commands.len());
    let new = jsonc::push(config, "commands", entry)?;
    (count(&new)? == count(config)? + 1).then_some(new)
}

/// The phrase as Vosk writes it, unless a command has it.
fn checked(phrase: &str, config: &Config) -> Result<String, String> {
    let phrase = config::words(phrase);
    if phrase.is_empty() {
        return Err("no phrase".into());
    }
    if config.phrases().iter().any(|(other, _)| *other == phrase) {
        return Err(format!("a command already answers to \"{phrase}\""));
    }
    Ok(phrase)
}

/// Asks `question` until `read` takes the answer.
fn until_right<T>(
    question: &str,
    mut read: impl FnMut(&str) -> Result<T, String>,
) -> Result<T, String> {
    loop {
        let answer = sys::prompt(question)?.ok_or("nothing added")?;
        match read(&answer) {
            Ok(value) => return Ok(value),
            Err(message) => println!("  {message}"),
        }
    }
}

/// The action, its key and value in the config, and the notification's text if the
/// default one would say little.
fn ask_action() -> Result<((&'static str, String), Option<String>), String> {
    println!(
        "\nWhat does it do?\n  1. switch to an app\n  2. open a web page\n  3. run a shell command\n  4. press keys"
    );
    let (key, question) = until_right("1 to 4", |answer| match answer {
        "1" => Ok(("switch", "Which app? Part of its name")),
        "2" => Ok(("open", "Which page? e.g. https://github.com")),
        "3" => Ok(("run", "Which command?")),
        "4" => Ok(("keys", "Which keys? e.g. ctrl+shift+e")),
        _ => Err("1, 2, 3 or 4".into()),
    })?;
    if key == "switch" {
        return Ok(((key, ask_app(question)?), None));
    }
    let action = until_right(question, |answer| {
        // The config's own checks.
        serde_json::from_value::<Action>(json!({ key: answer }))
            .map(|_| (key, answer.to_owned()))
            .map_err(|e| e.to_string())
    })?;
    if key == "open" {
        return Ok((action, None));
    }
    let text = sys::prompt("What to show when it's heard? e.g. Dictate (Enter: the action)")?;
    Ok((action, text.filter(|text| !text.is_empty())))
}

/// An app's desktop file id.
fn ask_app(question: &str) -> Result<String, String> {
    let apps = switch::apps();
    loop {
        let found = until_right(question, |part| {
            let part = part.to_lowercase();
            let found: Vec<_> = apps
                .iter()
                .filter(|(id, name)| {
                    !part.is_empty()
                        && (name.to_lowercase().contains(&part)
                            || id.to_lowercase().contains(&part))
                })
                .collect();
            match found.len() {
                0 => Err("no such app".into()),
                1..=15 => Ok(found),
                n => Err(format!("{n} apps: be more precise")),
            }
        })?;
        for (i, (id, name)) in found.iter().enumerate() {
            println!("  {}. {name} ({id})", i + 1);
        }
        let which = "Which one? (Enter: the first, 0: search again)";
        let chosen = until_right(which, |answer| match answer {
            "" => Ok(1),
            answer => answer
                .parse()
                .ok()
                .filter(|&n: &usize| n <= found.len())
                .ok_or_else(|| format!("0 to {}", found.len())),
        })?;
        if chosen > 0 {
            return Ok(found[chosen - 1].0.clone());
        }
    }
}

/// The part of a phrase the model doesn't know, from its first unknown word to
/// its last, and the known words around it.
#[derive(Debug, PartialEq)]
struct Unknown<'a> {
    before: Vec<&'a str>,
    words: String,
    after: Vec<&'a str>,
}

impl<'a> Unknown<'a> {
    /// None when the model knows the whole phrase.
    fn of(phrase: &'a str, known: impl Fn(&str) -> bool) -> Option<Self> {
        let words: Vec<&str> = phrase.split(' ').collect();
        let first = words.iter().position(|word| !known(word))?;
        let last = words.iter().rposition(|word| !known(word))?;
        Some(Self {
            before: words[..first].to_vec(),
            words: words[first..=last].join(" "),
            after: words[last + 1..].to_vec(),
        })
    }

    /// The phrase, its unknown part spelled as in `transcript`. The words around
    /// it are kept as typed: alone, "go" is often heard as "le" or "good".
    fn spelled(&self, transcript: &str) -> String {
        let heard: Vec<&str> = transcript.split(' ').collect();
        let (before, after) = (self.before.len(), self.after.len());
        let middle = if heard.len() > before + after {
            &heard[before..heard.len() - after]
        } else {
            &heard[..]
        };
        [&self.before[..], middle, &self.after[..]]
            .concat()
            .join(" ")
    }
}

/// A way to write the phrase, and how it did on the recordings.
struct Spelling {
    phrase: String,
    mistakes: Mistakes,
}

/// Ways to write the phrase in known words, the one voicy hears best first.
fn spellings(
    unknown: &Unknown<'_>,
    model: &Rc<Model>,
    config: &Config,
    takes: &[Vec<i16>],
) -> Result<Vec<Spelling>, String> {
    let mut transcripts = vec![];
    for take in takes {
        transcripts.push(model.transcripts(take, config.listen.gain)?);
    }
    let existing = config.phrases();
    let candidates = candidates(unknown, &transcripts)
        .into_iter()
        .filter(|phrase| existing.iter().all(|(other, _)| other != phrase))
        .take(TRIED);
    let mut spellings = vec![];
    for phrase in candidates {
        let mistakes = mistakes(std::slice::from_ref(&phrase), model, config, takes)?;
        spellings.push(Spelling { phrase, mistakes });
    }
    // Stable: the likeliest first between equals.
    spellings.sort_by_key(|spelling| spelling.mistakes.total());
    Ok(spellings)
}

/// What voicy would get wrong in `takes`, with a command of these `triggers`.
fn mistakes(
    triggers: &[String],
    model: &Rc<Model>,
    config: &Config,
    takes: &[Vec<i16>],
) -> Result<Mistakes, String> {
    let mut config = config.clone();
    let command = config.commands.len();
    // The actions don't matter: none is done.
    config.commands.push(Command {
        trigger: triggers.to_vec(),
        actions: vec![Action::Wait(Duration::ZERO)],
        min_confidence: None,
        listen: CommandListen::default(),
        notification: CommandNotification::default(),
    });
    let recordings: Vec<Recording> = takes
        .iter()
        .map(|take| Recording::said(&triggers[0], command, take))
        .collect();
    let (ears, _) = Ears::with_model(model, Respond::nothing(&config))?;
    Ok(replay::replay(ears, &recordings, |_, _, _| ()))
}

/// The spellings in `transcripts`, one list for each take: first those heard
/// in the most takes, and the likeliest in each.
fn candidates(unknown: &Unknown<'_>, transcripts: &[Vec<String>]) -> Vec<String> {
    let mut scores = HashMap::<String, f64>::new();
    for take in transcripts {
        let mut seen = vec![];
        for transcript in take {
            let phrase = unknown.spelled(transcript);
            if !seen.contains(&phrase) {
                seen.push(phrase);
            }
        }
        for (rank, phrase) in (1_u32..).zip(seen) {
            *scores.entry(phrase).or_default() += 1.0 / f64::from(rank);
        }
    }
    let mut candidates: Vec<_> = scores.into_iter().collect();
    candidates.sort_by(|(a, x), (b, y)| y.total_cmp(x).then_with(|| a.cmp(b)));
    candidates.into_iter().map(|(phrase, _)| phrase).collect()
}

/// Asks which of the spellings to keep. `together` tries several at once: alike,
/// they share Vosk's confidence, and may do worse than one.
fn choose(
    spellings: &[Spelling],
    together: impl Fn(&[String]) -> Result<Mistakes, String>,
) -> Result<Vec<String>, String> {
    let good: Vec<&Spelling> = spellings
        .iter()
        .filter(|spelling| heard(spelling.mistakes) > 0)
        .take(SHOWN)
        .collect();
    if good.is_empty() {
        return Err("no spelling was heard: try another phrase, in French words".into());
    }
    println!("\nvoicy would have heard:");
    for (i, spelling) in good.iter().enumerate() {
        let others = spelling.mistakes.wrong + spelling.mistakes.false_alarms;
        let others = if others > 0 {
            format!(", and another command {others} times")
        } else {
            String::new()
        };
        println!(
            "  {}. {}  {}/{TAKES}{others}",
            i + 1,
            spelling.phrase,
            heard(spelling.mistakes)
        );
    }
    until_right("Which ones? e.g. 1 2 (Enter: the first)", |answer| {
        chosen(answer, &good, &together)
    })
}

fn heard(mistakes: Mistakes) -> usize {
    TAKES - mistakes.missed - mistakes.wrong
}

/// The spellings whose numbers are in `answer`.
fn chosen(
    answer: &str,
    good: &[&Spelling],
    together: &impl Fn(&[String]) -> Result<Mistakes, String>,
) -> Result<Vec<String>, String> {
    let numbers = if answer.is_empty() { "1" } else { answer };
    let mut chosen = vec![];
    let mut best = usize::MAX;
    for number in numbers.split([' ', ',']).filter(|n| !n.is_empty()) {
        let spelling = number
            .parse::<usize>()
            .ok()
            .and_then(|n| good.get(n.checked_sub(1)?))
            .ok_or_else(|| format!("1 to {}", good.len()))?;
        best = best.min(spelling.mistakes.total());
        if !chosen.contains(&spelling.phrase) {
            chosen.push(spelling.phrase.clone());
        }
    }
    if chosen.is_empty() {
        return Err(format!("1 to {}", good.len()));
    }
    if chosen.len() > 1 {
        let mistakes = together(&chosen)?;
        if mistakes.total() > best {
            let heard = heard(mistakes);
            return Err(format!(
                "together, they do worse ({heard}/{TAKES}): keep fewer"
            ));
        }
    }
    Ok(chosen)
}

/// Records the user saying `phrase`, [`TAKES`] times. voicy's service is stopped
/// meanwhile: it would obey what it hears.
fn record(config: &Config, phrase: &str) -> Result<Vec<Vec<i16>>, String> {
    let paused = service::suspend()?;
    // Dropped before the service starts again, which needs it.
    let _bus = switch::session_bus()?;
    let audio::Microphone {
        stream: _stream,
        name,
        mut frames,
        ..
    } = audio::microphone(
        config.listen.microphone.as_deref(),
        || paused.interrupted(),
        config.listen.buffer,
    )?;
    println!("Listening on {name}.");
    let takes = (1..=TAKES)
        .map(|n| {
            println!("  {n}/{TAKES}: say \"{phrase}\"");
            if let Some(samples) = take(&mut frames, config)? {
                return Ok(samples);
            }
            println!("    nothing heard: once more");
            take(&mut frames, config)?
                .ok_or_else(|| "nothing heard: is it the right microphone?".into())
        })
        .collect();
    if paused.interrupted() {
        return Err("interrupted: nothing added".into());
    }
    takes
}

/// The next speech as long as a command; None if none starts in time.
fn take(
    frames: &mut impl Iterator<Item = Result<Frame, String>>,
    config: &Config,
) -> Result<Option<Vec<i16>>, String> {
    let mut detector = earshot::Detector::default();
    let mut segmenter = segmenter(&config.listen);
    let (mut listened, mut speaking) = (Duration::ZERO, false);
    while speaking || listened < TAKE {
        let frame = frames.next().ok_or("the microphone stopped")??;
        listened += FRAME_DURATION;
        let speech_prob = detector.predict(&frame[..]).as_f32();
        let heard = segmenter.push(&frame, speech_prob);
        speaking = matches!(heard, Some((moment, _)) if moment != Moment::End);
        let Some((Moment::End, segment)) = heard else {
            continue;
        };
        if segment.speech > config.listen.max_speech {
            println!("    too long: once more");
            listened = Duration::ZERO;
        } else if segment.speech >= config.listen.min_speech {
            return Ok(Some(segment.samples.clone()));
        }
    }
    Ok(None)
}

/// The command, as the config writes it. A comment keeps the phrase as the user
/// knows it, when it is spelled otherwise.
fn entry(
    phrase: &str,
    triggers: &[String],
    (key, value): &(&str, String),
    text: Option<&str>,
) -> String {
    let mut lines = vec![];
    if triggers.iter().all(|trigger| trigger != phrase) {
        lines.push(format!("// \"{phrase}\", in words the model knows."));
    }
    let triggers: Vec<String> = triggers.iter().map(|t| json!(t).to_string()).collect();
    lines.push(format!("\"trigger\": [{}],", triggers.join(", ")));
    if let Some(text) = text {
        lines.push(format!(
            "\"notification\": {{ \"text\": {} }},",
            json!(text)
        ));
    }
    lines.push(format!("\"actions\": [{{ \"{key}\": {} }}]", json!(value)));
    format!("    {{\n      {}\n    }}", lines.join("\n      "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unknown(phrase: &str) -> Option<Unknown<'_>> {
        Unknown::of(phrase, |word| !["dictate", "intellij"].contains(&word))
    }

    #[test]
    fn only_the_unknown_words_are_spelled_otherwise() {
        assert_eq!(unknown("go firefox"), None);
        let go = unknown("go dictate").unwrap();
        assert_eq!(go.words, "dictate");
        assert_eq!(go.spelled("good dic tète"), "go dic tète");
        assert_eq!(go.spelled("dictée"), "go dictée", "\"go\" wasn't heard");
        let now = unknown("go dictate now").unwrap();
        assert_eq!(now.spelled("le dic tète nos"), "go dic tète now");
    }

    #[test]
    fn the_spellings_heard_most_often_come_first() {
        let go = unknown("go dictate").unwrap();
        let takes = [
            vec!["le dicte".into(), "good dictée".into()],
            vec!["go dictée".into(), "le dictée".into()],
        ];
        assert_eq!(candidates(&go, &takes), ["go dictée", "go dicte"]);
    }

    #[test]
    fn the_entry_is_a_command() {
        let action = ("run", "echo \"a\"".to_owned());
        let text = entry(
            "go dictate",
            &["go dictée".into()],
            &action,
            Some("Dictate"),
        );
        assert!(text.contains("// \"go dictate\""), "{text}");
        let command: Command = json5::from_str(&text).unwrap();
        assert_eq!(command.trigger, ["go dictée"]);
        assert_eq!(command.actions, [Action::Run("echo \"a\"".into())]);
        assert_eq!(command.notification.text.as_deref(), Some("Dictate"));
        let text = entry("go dictée", &["go dictée".into()], &action, None);
        assert!(!text.contains("//"), "{text}");
    }

    #[test]
    fn spellings_are_chosen_by_number() {
        let spelling = |phrase: &str, missed| Spelling {
            phrase: phrase.into(),
            mistakes: Mistakes {
                missed,
                ..Mistakes::default()
            },
        };
        let spellings = [spelling("go dicte", 0), spelling("go dictée", 1)];
        let good: Vec<&Spelling> = spellings.iter().collect();
        let chosen = |answer, missed| chosen(answer, &good, &|_| Ok(spelling("", missed).mistakes));
        assert_eq!(chosen("", 0).unwrap(), ["go dicte"]);
        assert_eq!(chosen("2", 3).unwrap(), ["go dictée"]);
        assert_eq!(chosen("1, 2", 0).unwrap(), ["go dicte", "go dictée"]);
        assert!(chosen("1 2", 1).is_err(), "worse together");
        for wrong in [",", "0", "3", "x"] {
            assert!(chosen(wrong, 0).is_err(), "{wrong}");
        }
    }

    #[test]
    fn the_config_stays_right() {
        let config = include_str!("config.jsonc");
        let action = ("keys", "enter".to_owned());
        let entry = |phrase: &str| entry(phrase, &[phrase.into()], &action, None);
        assert!(added(config, &entry("go dictée")).is_some());
        assert_eq!(added(config, &entry("go claude")), None, "already there");
    }

    /// Needs libvosk and the French model, as the tests of the whole pipeline.
    #[test]
    fn a_spelling_is_found_for_a_recorded_phrase() {
        let mut config = Config::parse(include_str!("config.jsonc")).unwrap();
        config
            .commands
            .retain(|command| command.first_phrase() != "go terminal");
        let dir = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/recordings/go-terminal.wav"
        );
        let take = replay::frames(Path::new(dir)).unwrap().concat();
        // As if the model didn't know "terminal".
        let unknown = Unknown::of("go terminal", |word| word != "terminal").unwrap();
        let model = Model::load().unwrap();
        let best = spellings(&unknown, &model, &config, &[take]).unwrap();
        assert_eq!(best[0].phrase, "go terminal");
        assert_eq!(best[0].mistakes, Mistakes::default());
    }
}
