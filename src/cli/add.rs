//! `voicy command add`: asks for a command, finds how its new words sound when
//! the user says them, and writes it into the config.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use serde_json::json;

use super::replay::{self, Mistakes, Recording};
use super::{service, terminal};
use crate::config::{self, Action, Command, Config};
use crate::daemon::instance::Instance;
use crate::desktop::apps;
use crate::hearing::Ears;
use crate::hearing::segments::{Length, Moment, Segmenter};
use crate::sound::microphone::Microphone;
use crate::sound::{FRAME_DURATION, Frame};
use crate::speech::{Model, Recognizer};

/// How many times the user says the phrase.
const TAKES: usize = 3;
/// How long the user has to say it, each time.
const TAKE: Duration = Duration::from_secs(6);

/// Adds a command to the config, for `phrase` if given, else asked.
pub fn run(path: &Path, phrase: Option<&str>) -> Result<(), String> {
    let config = Config::load(path)?;
    let model = Model::load()?;
    let phrase = match phrase {
        Some(phrase) => checked(phrase, &config)?,
        None => until_right("What will you say? e.g. kit firefox", |phrase| {
            checked(phrase, &config)
        })?,
    };
    let action = ask_action()?;

    let guessed = model.guessed(&phrase)?;
    let triggers = match New::of(&phrase, |word| guessed.iter().any(|new| new == word)) {
        None => vec![phrase.clone()],
        Some(new) => {
            println!(
                "\n\"{}\" is new to voicy: say the phrase {TAKES} times, as you will say it, and\n\
                 voicy finds how it sounds.",
                new.words
            );
            if !terminal::ask("Ready?", true)? {
                return Err("nothing added".into());
            }
            let takes = record(&phrase)?;
            let spellings = spellings(&new, &model, &config, &takes)?;
            choose(&spellings, |triggers| {
                mistakes(triggers, &model, &config, &takes)
            })?
        }
    };

    let entry = entry(&phrase, &triggers, &action);
    println!("\n{entry}\n");
    if !terminal::ask(&format!("Add it to {}?", path.display()), true)? {
        return Err("nothing added".into());
    }
    config::add_command(path, &entry)?;
    service::reload()
}

/// The phrase as the config's are compared, unless a command has it.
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
        let answer = terminal::prompt(question)?.ok_or("nothing added")?;
        match read(&answer) {
            Ok(value) => return Ok(value),
            Err(message) => println!("  {message}"),
        }
    }
}

/// The action, its key and value in the config.
fn ask_action() -> Result<(&'static str, String), String> {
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
        return Ok((key, ask_app(question)?));
    }
    until_right(question, |answer| {
        // The config's own checks.
        serde_json::from_value::<Action>(json!({ key: answer }))
            .map(|_| (key, answer.to_owned()))
            .map_err(|e| e.to_string())
    })
}

/// An app's desktop file id.
fn ask_app(question: &str) -> Result<String, String> {
    let apps = apps::listed();
    loop {
        let found = until_right(question, |part| {
            let found = apps::matching(&apps, part);
            match found.len() {
                0 => Err("no such app".into()),
                1..=15 => Ok(found),
                n => Err(format!("{n} apps: be more precise")),
            }
        })?;
        for (i, app) in found.iter().enumerate() {
            println!("  {}. {} ({})", i + 1, app.name, app.id);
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
            return Ok(found[chosen - 1].id.clone());
        }
    }
}

/// The part of a phrase voicy can only guess the sound of, from its first new
/// word to its last, and the words around it.
#[derive(Debug, PartialEq)]
struct New<'a> {
    phrase: &'a str,
    before: String,
    words: &'a str,
    after: String,
}

impl<'a> New<'a> {
    /// None when no word is new.
    fn of(phrase: &'a str, new: impl Fn(&str) -> bool) -> Option<Self> {
        let words: Vec<&str> = phrase.split(' ').collect();
        let first = words.iter().position(|word| new(word))?;
        let last = words.iter().rposition(|word| new(word))?;
        let (before, after) = (words[..first].join(" "), words[last + 1..].join(" "));
        Some(Self {
            phrase,
            words: phrase[before.len()..phrase.len() - after.len()].trim(),
            before,
            after,
        })
    }
}

/// A way to write the phrase, and how it did on the recordings.
struct Spelling {
    phrase: String,
    mistakes: Mistakes,
}

/// Ways to write the phrase, the one voicy hears best first: as the user did, or
/// as it sounds in each take.
fn spellings(
    new: &New<'_>,
    model: &Arc<Model>,
    config: &Config,
    takes: &[Vec<i16>],
) -> Result<Vec<Spelling>, String> {
    let (mut recognizer, _) = Recognizer::new(model, &config.phrases())?;
    let mut phrases = vec![new.phrase.to_owned()];
    for sounds in recognizer.spelled((&new.before, &new.after), takes)? {
        let phrase = format!("{} {sounds} {}", new.before, new.after);
        let phrase = phrase.trim().to_owned();
        if !phrases.contains(&phrase) {
            phrases.push(phrase);
        }
    }
    let mut spellings = vec![];
    for phrase in phrases {
        let mistakes = mistakes(std::slice::from_ref(&phrase), model, config, takes)?;
        spellings.push(Spelling { phrase, mistakes });
    }
    // Stable: as the user wrote it first, between equals.
    spellings.sort_by_key(|spelling| spelling.mistakes.total());
    Ok(spellings)
}

/// What voicy would get wrong in `takes`, with a command of these `triggers`.
fn mistakes(
    triggers: &[String],
    model: &Arc<Model>,
    config: &Config,
    takes: &[Vec<i16>],
) -> Result<Mistakes, String> {
    let mut config = config.clone();
    let command = config.commands.len();
    // The actions don't matter: none is done.
    config.commands.push(Command {
        trigger: triggers.to_vec(),
        min_confidence: None,
        ..config.commands[0].clone()
    });
    let recordings: Vec<Recording> = takes
        .iter()
        .map(|take| Recording::said(&triggers[0], command, take))
        .collect();
    let (ears, _) = Ears::new(model, &config)?;
    Ok(replay::replay(ears, &recordings, |_, _, _, _| ()))
}

/// Asks which of the spellings to keep. `together` tries several at once.
fn choose(
    spellings: &[Spelling],
    together: impl Fn(&[String]) -> Result<Mistakes, String>,
) -> Result<Vec<String>, String> {
    let good: Vec<&Spelling> = spellings
        .iter()
        .filter(|spelling| heard(spelling.mistakes) > 0)
        .collect();
    if good.is_empty() {
        return Err(
            "voicy didn't hear it well enough: try another phrase, or a quieter place".into(),
        );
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
fn record(phrase: &str) -> Result<Vec<Vec<i16>>, String> {
    let paused = service::suspend()?;
    // Dropped before the service starts again, which needs it.
    let _instance = Instance::claim()?;
    let mut microphone = Microphone::open(|| paused.interrupted())?;
    println!("Listening on {}.", microphone.description());
    let takes = (1..=TAKES)
        .map(|n| {
            println!("  {n}/{TAKES}: say \"{phrase}\"");
            if let Some(samples) = take(&mut microphone)? {
                return Ok(samples);
            }
            println!("    nothing heard: once more");
            take(&mut microphone)?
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
) -> Result<Option<Vec<i16>>, String> {
    let mut segmenter = Segmenter::default();
    let (mut listened, mut speaking) = (Duration::ZERO, false);
    while speaking || listened < TAKE {
        let frame = frames.next().ok_or("the microphone stopped")??;
        listened += FRAME_DURATION;
        let heard = segmenter.push(&frame);
        speaking = matches!(heard, Some((moment, _)) if moment != Moment::End);
        let Some((Moment::End, segment)) = heard else {
            continue;
        };
        match segment.length() {
            Length::Conversation => {
                println!("    too long: once more");
                listened = Duration::ZERO;
            }
            Length::Noise => {}
            Length::Command => return Ok(Some(segment.samples.clone())),
        }
    }
    Ok(None)
}

/// The command, as the config writes it. A comment keeps the phrase as the user
/// knows it, when it is spelled otherwise.
fn entry(phrase: &str, triggers: &[String], (key, value): &(&str, String)) -> String {
    let mut lines = vec![];
    if triggers.iter().all(|trigger| trigger != phrase) {
        lines.push(format!("// \"{phrase}\", as it sounds."));
    }
    let triggers: Vec<String> = triggers.iter().map(|t| json!(t).to_string()).collect();
    lines.push(format!("\"trigger\": [{}],", triggers.join(", ")));
    lines.push(format!("\"actions\": [{{ \"{key}\": {} }}]", json!(value)));
    format!("    {{\n      {}\n    }}", lines.join("\n      "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{recording, recordings_config};

    #[test]
    fn only_the_new_words_are_spelled_as_they_sound() {
        let new = |phrase| New::of(phrase, |word| ["dictate", "gloubi"].contains(&word));
        assert_eq!(new("go firefox"), None);
        let parts = |phrase| new(phrase).map(|new| (new.before, new.words, new.after));
        assert_eq!(
            parts("go dictate"),
            Some(("go".into(), "dictate", String::new()))
        );
        assert_eq!(
            parts("dictate now"),
            Some((String::new(), "dictate", "now".into()))
        );
        assert_eq!(
            parts("go gloubi à dictate now"),
            Some(("go".into(), "gloubi à dictate", "now".into()))
        );
    }

    #[test]
    fn the_entry_is_a_command() {
        let action = ("run", "echo \"a\"".to_owned());
        let text = entry("go dictate", &["go /diktejt/".into()], &action);
        assert!(text.contains("// \"go dictate\""), "{text}");
        let command: Command = json5::from_str(&text).unwrap();
        assert_eq!(command.trigger, ["go /diktejt/"]);
        assert_eq!(command.actions, [Action::Run("echo \"a\"".into())]);
        let text = entry("go dictée", &["go dictée".into()], &action);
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

    /// Needs the French model, as the tests of the whole pipeline.
    #[test]
    fn a_new_word_is_spelled_as_it_sounds() {
        let mut config = recordings_config();
        config
            .commands
            .retain(|command| command.first_phrase() != "go terminal");
        let frames = recording("go-terminal");
        let take = take(&mut frames.into_iter().map(Ok)).unwrap().unwrap();
        let new = New::of("go terminal", |word| word == "terminal").unwrap();
        let model = Model::load().unwrap();
        let spellings = spellings(&new, &model, &config, &[take]).unwrap();
        assert_eq!(spellings[0].phrase, "go terminal");
        assert!(
            spellings[1].phrase.starts_with("go /"),
            "{}",
            spellings[1].phrase
        );
        for spelling in &spellings {
            assert_eq!(
                spelling.mistakes,
                Mistakes::default(),
                "{}",
                spelling.phrase
            );
        }
    }
}
