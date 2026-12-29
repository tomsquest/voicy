use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use serde_json::json;

use super::replay::{self, Mistakes, Recording};
use super::{service, terminal};
use crate::config::{self, Action, Command, Config};
use crate::daemon::instance::Instance;
use crate::desktop::apps;
use crate::hearing::segments::{Length, Moment, Segmenter};
use crate::hearing::{Ears, SURE_AT_ONCE};
use crate::sound::microphone::Microphone;
use crate::sound::{FRAME_DURATION, Frame};
use crate::speech::{Model, Recognizer};

const TAKES: usize = 3;
const TAKE_TIMEOUT: Duration = Duration::from_secs(6);

pub fn run(path: &Path, phrase: Option<&str>) -> Result<(), String> {
    let config = Config::load(path)?;
    let model = Model::load(config.language)?;
    let phrase = match phrase {
        Some(phrase) => checked(phrase, &config)?,
        None => until_right("What will you say? e.g. kit firefox", |phrase| {
            checked(phrase, &config)
        })?,
    };
    let action = ask_action()?;

    println!("\nSay it {TAKES} times, as you will say it, for voicy to check that it hears it.");
    if !terminal::ask("Ready?", true)? {
        return Err("nothing added".into());
    }
    let takes = record(&phrase)?;
    let letters = spelling(phrase.clone(), &model, &config, &takes)?;
    let spellings = if letters.is_sure() {
        vec![letters]
    } else {
        spellings(letters, &model, &config, &takes)?
    };
    let triggers = if spellings[0].phrase == phrase && spellings[0].mistakes.total() == 0 {
        println!(
            "\nvoicy hears it as you wrote it: {TAKES}/{TAKES}, confidence {:.2}.",
            spellings[0].confidence
        );
        vec![phrase.clone()]
    } else {
        choose(&phrase, &spellings, |triggers| {
            Ok(tried(triggers, &model, &config, &takes)?.0)
        })?
    };

    let entry = entry(&phrase, &triggers, &action);
    println!("\n{entry}\n");
    if !terminal::ask(&format!("Add it to {}?", path.display()), true)? {
        return Err("nothing added".into());
    }
    config::add_command(path, &entry)?;
    service::reload()
}

fn checked(phrase: &str, config: &Config) -> Result<String, String> {
    let phrase = config::words(phrase);
    if phrase.is_empty() {
        return Err("no phrase".into());
    }
    if config.phrases().iter().any(|(other, _)| *other == phrase) {
        return Err(format!(
            "a command already answers to \"{phrase}\": to have voicy learn it again, first \
             remove it with `voicy config edit`"
        ));
    }
    Ok(phrase)
}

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
        serde_json::from_value::<Action>(json!({ key: answer }))
            .map(|_| (key, answer.to_owned()))
            .map_err(|e| e.to_string())
    })
}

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

/// The first of several words is a prefix: spelled with the others, nothing would tell it
/// from them. Unless it can't be read.
fn around_new_words(phrase: &str, config: &Config, unread: &[&str]) -> (String, String) {
    let phrases = config.phrases();
    let heard: Vec<&str> = (phrases.iter())
        .flat_map(|(phrase, _)| phrase.split(' '))
        .collect();
    let words: Vec<&str> = phrase.split(' ').collect();
    let is_new = |i: &usize| !heard.contains(&words[*i]) || unread.contains(&words[*i]);
    let has_prefix = words.len() > 1 && !unread.contains(&words[0]);
    let name = usize::from(has_prefix)..words.len();
    let spelled = match (name.clone().find(is_new), name.clone().rfind(is_new)) {
        (Some(first), Some(last)) => first..last + 1,
        _ if is_new(&0) => 0..1,
        _ => name,
    };
    (
        words[..spelled.start].join(" "),
        words[spelled.end..].join(" "),
    )
}

struct Spelling {
    phrase: String,
    mistakes: Mistakes,
    /// Of the take it hears the worst, among those it hears.
    confidence: f64,
}

impl Spelling {
    /// Sounds may be a little surer, but "kit /klɔd/" is so close to "kit code" that it
    /// makes voicy miss it, where "kit claude" doesn't.
    fn is_sure(&self) -> bool {
        self.mistakes.total() == 0 && self.confidence >= SURE_AT_ONCE
    }
}

fn spelling(
    phrase: String,
    model: &Arc<Model>,
    config: &Config,
    takes: &[Vec<i16>],
) -> Result<Spelling, String> {
    let (mistakes, confidence) = if model.unread(&phrase)?.is_empty() {
        tried(std::slice::from_ref(&phrase), model, config, takes)?
    } else {
        let missed = takes.len();
        (
            Mistakes {
                missed,
                ..Mistakes::default()
            },
            0.0,
        )
    };
    Ok(Spelling {
        phrase,
        mistakes,
        confidence,
    })
}

fn spellings(
    letters: Spelling,
    model: &Arc<Model>,
    config: &Config,
    takes: &[Vec<i16>],
) -> Result<Vec<Spelling>, String> {
    let unread = model.unread(&letters.phrase)?;
    let (before, after) = around_new_words(&letters.phrase, config, &unread);
    let (mut recognizer, _) = Recognizer::new(model, &[])?;
    let mut spellings = vec![letters];
    for sounds in recognizer.spelled((&before, &after), takes)? {
        let phrase = format!("{before} {sounds} {after}").trim().to_owned();
        if spellings.iter().all(|spelling| spelling.phrase != phrase) {
            spellings.push(spelling(phrase, model, config, takes)?);
        }
    }
    // Stable: between equals, the phrase as the user wrote it stays first.
    spellings.sort_by(|a, b| {
        (a.mistakes.total().cmp(&b.mistakes.total())).then(b.confidence.total_cmp(&a.confidence))
    });
    Ok(spellings)
}

fn tried(
    triggers: &[String],
    model: &Arc<Model>,
    config: &Config,
    takes: &[Vec<i16>],
) -> Result<(Mistakes, f64), String> {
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
    let mut confidence = 1.0_f64;
    let mistakes = replay::replay(ears, &recordings, |_, _, heard, _| {
        (heard.iter())
            .filter(|heard| heard.obeyed() == Some(command))
            .filter_map(|heard| heard.decision.confidence)
            .for_each(|sure| confidence = confidence.min(sure));
    });
    Ok((mistakes, confidence))
}

fn choose(
    phrase: &str,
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
            "  {}. {}  {}/{TAKES}, confidence {:.2}{others}",
            i + 1,
            spelling.phrase,
            heard(spelling.mistakes),
            spelling.confidence
        );
    }
    let (default, triggers) = by_default(phrase, &good, &together);
    let question = format!("Which ones? e.g. 1 2 (Enter: {default})");
    until_right(&question, |answer| match answer {
        "" => Ok(triggers.clone()),
        answer => chosen(answer, &good, &together),
    })
}

/// The surest, with the letters: on its own, "kit /klɔd/" obeys "kit close" where "kit
/// claude" doesn't.
fn by_default(
    phrase: &str,
    good: &[&Spelling],
    together: &impl Fn(&[String]) -> Result<Mistakes, String>,
) -> (String, Vec<String>) {
    (good.iter())
        .position(|spelling| spelling.phrase == phrase)
        .filter(|&letters| letters > 0)
        .map(|letters| format!("1 {}", letters + 1))
        .and_then(|both| {
            let triggers = chosen(&both, good, together).ok()?;
            Some((both, triggers))
        })
        .unwrap_or_else(|| ("1".into(), vec![good[0].phrase.clone()]))
}

fn heard(mistakes: Mistakes) -> usize {
    TAKES - mistakes.missed - mistakes.wrong
}

fn chosen(
    answer: &str,
    good: &[&Spelling],
    together: &impl Fn(&[String]) -> Result<Mistakes, String>,
) -> Result<Vec<String>, String> {
    let mut chosen = vec![];
    let mut best = usize::MAX;
    for number in answer.split([' ', ',']).filter(|n| !n.is_empty()) {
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

/// Stops voicy's service meanwhile: it would obey what it hears.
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

fn take(
    frames: &mut impl Iterator<Item = Result<Frame, String>>,
) -> Result<Option<Vec<i16>>, String> {
    let mut segmenter = Segmenter::default();
    let (mut listened, mut speaking) = (Duration::ZERO, false);
    while speaking || listened < TAKE_TIMEOUT {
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
    use crate::fixtures::{self, recording, recordings_config};

    fn missed(missed: usize) -> Mistakes {
        Mistakes {
            missed,
            ..Mistakes::default()
        }
    }

    fn spelling(phrase: &str, misses: usize, confidence: f64) -> Spelling {
        Spelling {
            phrase: phrase.into(),
            mistakes: missed(misses),
            confidence,
        }
    }

    #[test]
    fn only_the_words_no_command_has_are_spelled() {
        let mut config = recordings_config();
        config.commands.truncate(1);
        config.commands[0].trigger = vec!["go claude".into(), "go claude privé".into()];
        let around = |phrase| around_new_words(phrase, &config, &["voicy"]);
        let words = |before: &str, after: &str| (before.into(), after.into());
        assert_eq!(around("go github"), words("go", ""));
        assert_eq!(around("go github privé"), words("go", "privé"));
        assert_eq!(around("go gloubi privé dictate"), words("go", ""));
        assert_eq!(around("kit github"), words("kit", ""), "a new prefix");
        assert_eq!(around("dictate privé"), words("", "privé"));
        assert_eq!(around("go privé"), words("go", ""), "no new word");
        assert_eq!(around("github"), words("", ""));
        assert_eq!(around("voicy github"), words("", ""), "an unread prefix");
        assert_eq!(around("voicy claude"), words("", "claude"));
    }

    #[test]
    fn an_unknown_prefix_is_learnt_too() {
        let mut config = recordings_config();
        config.language = config::Language::English;
        config.commands.truncate(1);
        config.commands[0].trigger = vec!["voicy firefoxx".into()];
        let model = Model::load(config.language).unwrap();
        let takes = ["american", "english", "scottish"]
            .map(|accent| fixtures::samples(&format!("english/please-call-stella_{accent}")));
        for phrase in ["voicy stellaa", "voicy stella", "please call stellaa"] {
            let letters = super::spelling(phrase.into(), &model, &config, &takes).unwrap();
            assert_eq!(heard(letters.mistakes), 0);
            let spellings = spellings(letters, &model, &config, &takes).unwrap();
            let best = &spellings[0];
            assert_eq!(heard(best.mistakes), TAKES, "{}", best.phrase);
        }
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
        let spellings = [spelling("go dicte", 0, 1.0), spelling("go dictée", 1, 1.0)];
        let good: Vec<&Spelling> = spellings.iter().collect();
        let chosen = |answer, misses| chosen(answer, &good, &|_| Ok(missed(misses)));
        assert_eq!(chosen("1", 0).unwrap(), ["go dicte"]);
        assert_eq!(chosen("2", 3).unwrap(), ["go dictée"]);
        assert_eq!(chosen("1, 2", 0).unwrap(), ["go dicte", "go dictée"]);
        assert!(chosen("1 2", 1).is_err(), "worse together");
        for wrong in [",", "0", "3", "x"] {
            assert!(chosen(wrong, 0).is_err(), "{wrong}");
        }
    }

    #[test]
    fn letters_are_sure_when_every_take_would_be_obeyed_at_once() {
        assert!(spelling("kit claude", 0, 0.9).is_sure());
        assert!(!spelling("kit claude", 0, 0.8).is_sure());
        assert!(!spelling("kit claude", 1, 0.96).is_sure());
    }

    #[test]
    fn the_surest_is_enough_with_the_letters() {
        let default = |phrases: &[&str], misses| {
            let spellings: Vec<Spelling> = (phrases.iter())
                .map(|phrase| spelling(phrase, 0, 1.0))
                .collect();
            let good: Vec<&Spelling> = spellings.iter().collect();
            by_default("go dev", &good, &|_| Ok(missed(misses)))
        };
        let (sounds, letters) = ("go /dɛv/", "go dev");
        let alone = |phrase: &str| ("1".into(), vec![phrase.into()]);
        let surest_first = [sounds, "go /dɛn/", letters];
        assert_eq!(
            default(&surest_first, 0),
            ("1 3".into(), vec![sounds.into(), letters.into()])
        );
        assert_eq!(default(&surest_first, 1), alone(sounds), "worse together");
        assert_eq!(default(&surest_first[..2], 0), alone(sounds), "not heard");
        assert_eq!(default(&[letters, sounds], 0), alone(letters));
    }

    #[test]
    fn a_new_word_is_spelled_as_it_sounds() {
        let mut config = recordings_config();
        config
            .commands
            .retain(|command| command.first_phrase() != "go terminal");
        let frames = recording("go-terminal");
        let take = take(&mut frames.into_iter().map(Ok)).unwrap().unwrap();
        let model = Model::load(config.language).unwrap();
        let takes = [take];
        let letters = super::spelling("go terminal".into(), &model, &config, &takes).unwrap();
        let spellings = spellings(letters, &model, &config, &takes).unwrap();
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
        assert!(spellings.is_sorted_by(|a, b| a.confidence >= b.confidence));
    }
}
