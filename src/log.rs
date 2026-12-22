//! The log of what voicy hears: one line per speech, for the user to see why it
//! did something or not, and to diagnose commands missed or fired by mistake.
//!
//! What became of the speech comes first; then the command it said, if
//! any, and why, naming the setting. The measures, `name=value`, follow the
//! line's last ` | `: an action may have others.

use std::collections::BTreeMap;
use std::fmt::Display;
use std::os::unix::fs::MetadataExt as _;
use std::time::{Duration, Instant};

use crate::config::{self, Command, Config};
use crate::filter::Rejection;
use crate::segmenter::{FRAME, Segment};
use crate::voice::{self, Voice};
use crate::vosk::{Decision, OTHER_WORD};
use crate::{record, sys};

/// Prints a line. The journal has the time already.
pub fn say(line: &str) {
    if in_journal() {
        println!("{line}");
    } else {
        let now = record::local_time();
        println!("{}:{}:{}  {line}", &now[9..11], &now[11..13], &now[13..15]);
    }
}

/// Whether stdout is the journal. `JOURNAL_STREAM` alone doesn't tell: what the
/// desktop starts, terminals included, inherits it.
fn in_journal() -> bool {
    let stdout = std::fs::metadata("/proc/self/fd/1");
    let journal = std::env::var("JOURNAL_STREAM");
    stdout
        .ok()
        .zip(journal.ok())
        .is_some_and(|(stdout, journal)| journal == format!("{}:{}", stdout.dev(), stdout.ino()))
}

/// What happened, in a column of its own, then the rest.
fn labelled(label: &str, text: impl Display) -> String {
    format!("{label:<11} {text}")
}

/// What happened to a command.
pub fn about(label: &str, command: &Command, text: impl Display) -> String {
    labelled(label, format_args!("{}: {text}", command.first_phrase()))
}

/// What voicy did with what it heard.
#[derive(Clone, Copy)]
pub enum Outcome<'a> {
    Obeyed(&'a Command),
    /// Heard less surely than this confidence.
    Unsure(&'a Command, f64),
    /// In another voice than the user's.
    OtherVoice(&'a Command),
    /// A command, in a speech rejected.
    Dropped(&'a Command, Rejection),
    Rejected(Rejection),
    NoMatch,
}

impl<'a> Outcome<'a> {
    /// For the names of recordings.
    pub fn slug(self) -> &'static str {
        match self {
            Self::Obeyed(_) => "action",
            Self::Unsure(..) => "unsure",
            Self::OtherVoice(_) => "other-voice",
            Self::Dropped(..) => "dropped",
            Self::Rejected(_) | Self::NoMatch => "none",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Obeyed(_) => "ok",
            Self::Unsure(..) => "unsure",
            Self::OtherVoice(_) => "other voice",
            Self::Dropped(..) => "dropped",
            Self::Rejected(why) => why.label(),
            Self::NoMatch => "no match",
        }
    }

    fn command(self) -> Option<&'a Command> {
        match self {
            Self::Obeyed(command)
            | Self::Unsure(command, _)
            | Self::OtherVoice(command)
            | Self::Dropped(command, _) => Some(command),
            Self::Rejected(_) | Self::NoMatch => None,
        }
    }
}

/// All that a line says of a speech.
pub struct Line<'a> {
    pub outcome: Outcome<'a>,
    /// None when what it said doesn't matter.
    pub decision: Option<&'a Decision>,
    pub voice: Voice,
    pub segment: &'a Segment,
    /// What it took to obey.
    pub response: Option<&'a Steps>,
    /// Those just before.
    pub noises: Noises,
    /// The recording's name.
    pub saved: Option<String>,
}

impl Display for Line<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let words = self.decision.map(words_heard);
        let why = match self.outcome {
            Outcome::Obeyed(command) => command.what_it_does(),
            Outcome::Unsure(_, min) => format!("under min_confidence ({min})"),
            Outcome::OtherVoice(_) if self.voice == Voice::Unknown => {
                "too little speech to tell whose voice".into()
            }
            Outcome::OtherVoice(_) => {
                format!("too far from yours, under {}", voice::MIN_SIMILARITY)
            }
            Outcome::Dropped(_, why) => format!("{}, {why}", why.label()),
            Outcome::Rejected(why) => why.to_string(),
            Outcome::NoMatch => words.clone().unwrap_or_default(),
        };
        let label = self.outcome.label();
        let command = self.outcome.command();
        f.write_str(&match command {
            Some(command) => about(label, command, why),
            None => labelled(label, why),
        })?;
        // Unless said already: it may be another of the command's phrases.
        let said = matches!(self.outcome, Outcome::NoMatch)
            || command
                .zip(self.decision)
                .is_some_and(|(c, d)| d.heard == config::words(c.first_phrase()));
        if let Some(words) = words.filter(|_| !said) {
            write!(f, "; {words}")?;
        }
        write!(f, " |")?;
        if let Some(confidence) = self.decision.and_then(|d| d.confidence) {
            write!(f, " confidence={:.2}", rounded_down(confidence))?;
        }
        match self.voice {
            Voice::Unchecked => {}
            Voice::Unknown => write!(f, " voice=unknown")?,
            Voice::Near(similarity) => write!(f, " voice={:.2}", rounded_down(similarity.into()))?,
        }
        write!(
            f,
            " speech={}ms level={:.0}dB",
            self.segment.speech.as_millis(),
            loudness(&self.segment.samples)
        )?;
        if let Some(steps) = self.response {
            write!(f, " {}", steps.measures("response"))?;
        }
        if self.noises.count > 0 {
            write!(f, " {}", self.noises.measures())?;
        }
        if let Some(name) = &self.saved {
            write!(f, " saved={name}")?;
        }
        Ok(())
    }
}

/// To 2 decimals: one just under a threshold must not show as reaching it.
fn rounded_down(measure: f64) -> f64 {
    // Not by floor alone: 0.57 * 100 is a bit less than 57.
    let nearest = (measure * 100.0).round() / 100.0;
    if nearest > measure {
        nearest - 0.01
    } else {
        nearest
    }
}

fn words_heard(decision: &Decision) -> String {
    let heard = &decision.heard;
    if heard.is_empty() {
        "heard nothing".into()
    } else if decision.any_word() {
        format!("heard \"{}\"", heard.replace(OTHER_WORD, "..."))
    } else {
        "heard other words".into()
    }
}

/// The loudest frame's, before the gain, in dB: 0 is the loudest a microphone
/// gives. Tells speech near the microphone from speech far away.
fn loudness(samples: &[i16]) -> f64 {
    #[expect(clippy::cast_precision_loss, reason = "256 is exact in f64")]
    const LENGTH: f64 = FRAME as f64;
    let power = |frame: &[i16; FRAME]| {
        let sum: f64 = frame.iter().map(|&x| f64::from(x).powi(2)).sum();
        sum / LENGTH
    };
    let loudest = samples.as_chunks().0.iter().map(power).fold(1.0, f64::max);
    10.0 * (loudest / f64::from(i16::MAX).powi(2)).log10()
}

/// Speeches too short to be any: most of what the microphone hears. Counted,
/// rather than logged one by one.
#[derive(Default, Clone, Copy)]
pub struct Noises {
    count: usize,
    longest: Duration,
}

impl Noises {
    pub fn add(&mut self, length: Duration) {
        self.count += 1;
        self.longest = self.longest.max(length);
    }

    fn measures(&self) -> String {
        let longest = self.longest.as_millis();
        format!("noises={} longest_noise={longest}ms", self.count)
    }
}

impl Display for Noises {
    /// `3 noises, 130 ms at most`
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let count = sys::plural(self.count, "noise");
        write!(f, "{count}, {} ms at most", self.longest.as_millis())
    }
}

/// The line of noises with no speech after them, if there are any.
pub fn only_noises(noises: Noises, listen: &config::Listen) -> Option<String> {
    let text = format!(
        "under min_speech_ms ({}) | {}",
        listen.min_speech.as_millis(),
        noises.measures()
    );
    (noises.count > 0).then(|| labelled(Rejection::Short.label(), text))
}

/// What a session heard.
#[derive(Default)]
pub struct Tally {
    outcomes: BTreeMap<&'static str, u32>,
    pub noises: Noises,
}

impl Tally {
    pub fn add(&mut self, outcome: Outcome<'_>) {
        *self.outcomes.entry(outcome.label()).or_default() += 1;
    }
}

impl Display for Tally {
    /// `2 ok, 14 no match, 3 too long, 5 noises, 130 ms at most`
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut counts: Vec<String> = (self.outcomes.iter())
            .map(|(label, count)| format!("{count} {label}"))
            .collect();
        if self.noises.count > 0 {
            counts.push(self.noises.to_string());
        }
        f.write_str(&counts.join(", "))
    }
}

/// What steps took: a response's, or a session's.
#[derive(Default)]
pub struct Steps(Vec<(&'static str, Duration)>);

impl Steps {
    pub fn add(&mut self, name: &'static str, took: Duration) {
        self.0.push((name, took));
    }

    /// Runs `step`, and adds what it took.
    pub fn time<T>(&mut self, name: &'static str, step: impl FnOnce() -> T) -> T {
        let (result, took) = timed(step);
        self.add(name, took);
        result
    }

    /// Adds to what `name` already took.
    pub fn sum(&mut self, name: &'static str, took: Duration) {
        match self.0.iter_mut().find(|(other, _)| *other == name) {
            Some((_, total)) => *total += took,
            None => self.add(name, took),
        }
    }

    pub fn took(&self, name: &str) -> Duration {
        (self.0.iter())
            .filter(|(other, _)| *other == name)
            .map(|&(_, took)| took)
            .sum()
    }

    /// `response=106ms silence=48ms decode=58ms`, `total` being the name of the
    /// first, without the steps that took no time.
    pub fn measures(&self, total: &str) -> String {
        let ms = |d: Duration| format!("{:.0}", d.as_secs_f64() * 1000.0);
        let sum = self.0.iter().map(|&(_, took)| took).sum();
        let steps = (self.0.iter())
            .map(|&(name, took)| (name, ms(took)))
            .filter(|(_, took)| took != "0");
        std::iter::once((total, ms(sum)))
            .chain(steps)
            .map(|(name, took)| format!("{name}={took}ms"))
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// What `step` gives, and what it took.
pub fn timed<T>(step: impl FnOnce() -> T) -> (T, Duration) {
    let started = Instant::now();
    let result = step();
    (result, started.elapsed())
}

/// The settings that decide what is obeyed.
pub fn settings(config: &Config) -> String {
    let listen = &config.listen;
    let while_speaking = if config.any_while_speaking() {
        listen.while_speaking_confidence.to_string()
    } else {
        "off".into()
    };
    format!(
        "min_confidence={} gain={} while_speaking_confidence={while_speaking} early_silence_ms={} \
         end_silence_ms={} min_speech_ms={} max_speech_ms={} min_gap_ms={}",
        config.min_confidence,
        listen.gain,
        listen.early_silence.as_millis(),
        listen.end_silence.as_millis(),
        listen.min_speech.as_millis(),
        listen.max_speech.as_millis(),
        listen.min_gap.as_millis()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    /// A line on 500 ms of the loudest speech.
    fn line(
        outcome: Outcome<'_>,
        heard: Option<(&str, Option<f64>)>,
        voice: Voice,
        response: Option<&Steps>,
        noises: Noises,
    ) -> String {
        let decision = heard.map(|(heard, confidence)| Decision {
            heard: heard.into(),
            confidence,
            ..Decision::default()
        });
        let segment = Segment {
            samples: vec![i16::MAX; FRAME],
            speech: MS * 500,
            gap_before: None,
        };
        Line {
            outcome,
            decision: decision.as_ref(),
            voice,
            segment: &segment,
            response,
            noises,
            saved: Some("a.wav".into()),
        }
        .to_string()
    }

    #[test]
    fn a_line_says_what_happened_and_why() {
        let mut config = crate::replay::recordings_config();
        let command = &mut config.commands[0];
        command.trigger = vec!["go chat".into(), "go tchat".into()];
        let command = &*command;
        let close = Rejection::Close {
            gap: 420 * MS,
            min: 500 * MS,
        };
        let long = Rejection::Long { max: 2000 * MS };
        let sure = Some(("go chat", Some(0.95)));
        for (outcome, heard, voice, expected) in [
            (
                Outcome::NoMatch,
                Some(("", None)),
                Voice::Unchecked,
                "no match    heard nothing |",
            ),
            (
                Outcome::NoMatch,
                Some(("[unk] [unk]", Some(0.8))),
                Voice::Unchecked,
                "no match    heard other words | confidence=0.80",
            ),
            (
                Outcome::NoMatch,
                Some(("go [unk]", Some(0.8))),
                Voice::Unchecked,
                "no match    heard \"go ...\" | confidence=0.80",
            ),
            (
                Outcome::Unsure(command, 0.96),
                sure,
                Voice::Unchecked,
                "unsure      go chat: under min_confidence (0.96) | confidence=0.95",
            ),
            (
                Outcome::Unsure(command, 0.96),
                Some(("go tchat", Some(0.95))),
                Voice::Unchecked,
                "unsure      go chat: under min_confidence (0.96); heard \"go tchat\" | \
                 confidence=0.95",
            ),
            (
                Outcome::OtherVoice(command),
                sure,
                Voice::Near(0.25),
                "other voice go chat: too far from yours, under 0.3 | confidence=0.95 voice=0.25",
            ),
            (
                Outcome::OtherVoice(command),
                Some(("go chat", Some(0.9599))),
                Voice::Unknown,
                "other voice go chat: too little speech to tell whose voice | \
                 confidence=0.95 voice=unknown",
            ),
            (
                Outcome::Dropped(command, close),
                sure,
                Voice::Unknown,
                "dropped     go chat: too close, 420 ms after other speech, under \
                 min_gap_ms (500) | confidence=0.95 voice=unknown",
            ),
            (
                Outcome::Rejected(long),
                None,
                Voice::Unchecked,
                "too long    over max_speech_ms (2000) |",
            ),
        ] {
            assert_eq!(
                line(outcome, heard, voice, None, Noises::default()),
                format!("{expected} speech=500ms level=0dB saved=a.wav")
            );
        }
    }

    #[test]
    fn a_line_tells_the_response_and_the_noises_before() {
        let config = crate::replay::recordings_config();
        let mut steps = Steps::default();
        steps.add("decode", 52 * MS);
        steps.add("notify", Duration::ZERO);
        let mut noises = Noises::default();
        for ms in [30, 130, 20] {
            noises.add(ms * MS);
        }
        let outcome = Outcome::Obeyed(&config.commands[0]);
        let line = line(outcome, None, Voice::Unchecked, Some(&steps), noises);
        assert!(line.starts_with("ok          go "), "{line}");
        assert!(
            line.ends_with(
                " | speech=500ms level=0dB response=52ms decode=52ms \
                 noises=3 longest_noise=130ms saved=a.wav"
            ),
            "{line}"
        );
    }

    #[test]
    fn a_measure_under_a_threshold_shows_as_such() {
        for (measure, shown) in [
            (0.597, "0.59"),
            (0.57, "0.57"),
            (1.0, "1.00"),
            (-0.1, "-0.10"),
        ] {
            assert_eq!(format!("{:.2}", rounded_down(measure)), shown);
        }
        let least = voice::MIN_SIMILARITY;
        for (voice, shown) in [(least, "0.30"), (least.next_down(), "0.29")] {
            assert_eq!(format!("{:.2}", rounded_down(voice.into())), shown);
        }
    }

    #[test]
    fn a_tally_counts_what_was_heard() {
        let mut tally = Tally::default();
        assert_eq!(tally.to_string(), "");
        tally.add(Outcome::NoMatch);
        tally.add(Outcome::NoMatch);
        assert_eq!(tally.to_string(), "2 no match");
        tally.noises.add(30 * MS);
        assert_eq!(tally.to_string(), "2 no match, 1 noise, 30 ms at most");
    }

    #[test]
    fn loudness_is_the_loudest_frames() {
        let quiet = [i16::MAX / 10; FRAME];
        let samples = [[0; FRAME], quiet, [0; FRAME]].concat();
        assert!((loudness(&samples) + 20.0).abs() < 0.1);
        assert!(loudness(&[]) < -90.0);
    }

    #[test]
    fn steps_add_up() {
        let mut steps = Steps::default();
        steps.add("silence", 400 * MS);
        steps.add("decode", 54 * MS);
        assert_eq!(
            steps.measures("response"),
            "response=454ms silence=400ms decode=54ms"
        );
        assert_eq!(Steps::default().measures("took"), "took=0ms");
    }
}
