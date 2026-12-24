//! What voicy hears, in the words of its log: one line per speech, for the user to see
//! why it did something or not, and to diagnose commands missed or fired by mistake;
//! and a summary per session.
//!
//! What became of the speech comes first; then the command it said, if any, and why,
//! naming the limit. The measures, `name=value`, follow the line's last ` | `: an
//! action may have others.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::time::{Duration, Instant};

use crate::config::{self, Config};
use crate::hearing::segments::{LONGEST_COMMAND, SHORTEST_COMMAND};
use crate::hearing::{Heard, Noises, Outcome, Stats};
use crate::log::{about, labelled};
use crate::sound::FRAME;
use crate::speech::{Decision, Doubt};
use crate::sys::{plural, usage};
use crate::voice::{self, Voice};

const TOO_LONG: &str = "too long";

/// The first word of a line, and what the summary counts.
fn label(outcome: Outcome) -> &'static str {
    match outcome {
        Outcome::Obeyed(_) => "ok",
        Outcome::Unsure(_) => "unsure",
        Outcome::OtherVoice(_) => "other voice",
        Outcome::Dropped(_) => "dropped",
        Outcome::TooLong => TOO_LONG,
        Outcome::NoMatch => "no match",
    }
}

/// The line of a speech, heard with `config`, and recorded in the file `saved`.
pub fn line(heard: &Heard, config: &Config, saved: Option<&str>) -> String {
    let command = match heard.outcome {
        Outcome::Obeyed(i) | Outcome::Unsure(i) | Outcome::OtherVoice(i) | Outcome::Dropped(i) => {
            Some(&config.commands[i])
        }
        Outcome::TooLong | Outcome::NoMatch => None,
    };
    let why = why(heard, config);
    let label = label(heard.outcome);
    let mut line = match command {
        Some(command) => about(label, command, why),
        None => labelled(label, why),
    };
    // Unless said already: it may be another of the command's phrases.
    let decision = &heard.decision;
    let said = match command {
        Some(command) => decision.heard == config::words(command.first_phrase()),
        None => heard.outcome == Outcome::NoMatch,
    };
    let nothing = heard.is_conversation() && decision.heard.is_empty();
    if !said && !nothing {
        line = line + "; " + &words_heard(decision);
    }
    line + " |" + &measures(heard, saved)
}

fn why(heard: &Heard, config: &Config) -> String {
    let over_the_limit = || format!("over {} ms", LONGEST_COMMAND.as_millis());
    match heard.outcome {
        Outcome::Obeyed(command) => config.commands[command].what_it_does(),
        Outcome::Unsure(_) if heard.decision.doubt == Doubt::Ambiguous => {
            "another command or word fits as well".into()
        }
        Outcome::Unsure(command) => {
            format!("under min_confidence ({})", config.min_confidence(command))
        }
        Outcome::OtherVoice(_) if heard.voice == Voice::Unknown => {
            "too little speech to tell whose voice".into()
        }
        Outcome::OtherVoice(_) => format!("too far from yours, under {}", voice::MIN_SIMILARITY),
        Outcome::Dropped(_) => format!("{TOO_LONG}, {}", over_the_limit()),
        Outcome::TooLong => over_the_limit(),
        Outcome::NoMatch => words_heard(&heard.decision),
    }
}

fn words_heard(decision: &Decision) -> String {
    let heard = &decision.heard;
    if heard.is_empty() {
        "heard nothing".into()
    } else if decision.command.is_some() {
        format!("heard \"{heard}\"")
    } else {
        format!("heard {heard}")
    }
}

/// Each one after a space.
fn measures(heard: &Heard, saved: Option<&str>) -> String {
    let mut text = String::new();
    let mut add = |measure: std::fmt::Arguments| {
        let _ = write!(text, " {measure}");
    };
    if let Some(confidence) = heard.decision.confidence {
        add(format_args!("confidence={:.2}", rounded_down(confidence)));
    }
    match heard.voice {
        Voice::Unchecked => {}
        Voice::Unknown => add(format_args!("voice=unknown")),
        Voice::Near(similarity) => {
            add(format_args!("voice={:.2}", rounded_down(similarity.into())));
        }
    }
    let speech = heard.segment.speech.as_millis();
    add(format_args!("speech={speech}ms"));
    add(format_args!(
        "level={:.0}dB",
        loudness(&heard.segment.samples)
    ));
    if heard.obeyed().is_some() {
        add(format_args!("{}", heard.steps.measures("response")));
    }
    if heard.noises.count > 0 {
        add(format_args!("{}", noise_measures(heard.noises)));
    }
    if let Some(name) = saved {
        add(format_args!("saved={name}"));
    }
    text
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

/// The loudest frame's, in dB, before it is made louder: 0 is the loudest a
/// microphone gives. Tells speech near the microphone from speech far away.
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

/// The line of noises that no speech followed.
pub fn noises(noises: Noises) -> String {
    let under = SHORTEST_COMMAND.as_millis();
    labelled(
        "too short",
        format_args!("under {under} ms | {}", noise_measures(noises)),
    )
}

fn noise_measures(noises: Noises) -> String {
    let longest = noises.longest.as_millis();
    format!("noises={} longest_noise={longest}ms", noises.count)
}

/// A session, summed up once it ends.
pub struct Summary {
    since: Instant,
    /// CPU time used before it.
    cpu: Duration,
    outcomes: BTreeMap<&'static str, u32>,
}

impl Summary {
    /// The session starts now.
    pub fn start() -> Self {
        Self {
            since: Instant::now(),
            cpu: usage::cpu_time(),
            outcomes: BTreeMap::new(),
        }
    }

    pub fn add(&mut self, outcome: Outcome) {
        *self.outcomes.entry(label(outcome)).or_default() += 1;
    }

    /// What the session heard until now, and what that took.
    pub fn text(&self, stats: &Stats) -> String {
        let wall = self.since.elapsed().as_secs_f32();
        let cpu = usage::cpu_time().saturating_sub(self.cpu).as_secs_f32();
        // CPU time counts in 10 ms ticks: no share of a session too short.
        let share = if wall >= 1.0 {
            format!(" ({:.1}% of one core)", 100.0 * cpu / wall)
        } else {
            String::new()
        };
        format!(
            "heard {} in {wall:.0} s ({})\n\
             used {cpu:.1} s of CPU{share}, {} ms per decoding, {} MB of RAM at most | {}",
            plural(stats.sounds, "sound"),
            self.counts(stats.noises),
            stats.per_decoding().as_millis(),
            usage::peak_memory_kb() / 1024,
            stats.steps.measures("steps")
        )
    }

    /// `2 ok, 14 no match, 3 too long, 5 noises, 130 ms at most`
    fn counts(&self, noises: Noises) -> String {
        let mut counts: Vec<String> = (self.outcomes.iter())
            .map(|(label, count)| format!("{count} {label}"))
            .collect();
        if noises.count > 0 {
            let longest = noises.longest.as_millis();
            counts.push(plural(noises.count, "noise"));
            counts.push(format!("{longest} ms at most"));
        }
        counts.join(", ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::recordings_config;
    use crate::hearing::segments::Segment;
    use crate::sys::time::Steps;

    const MS: Duration = Duration::from_millis(1);

    /// 500 ms of the loudest speech.
    fn heard(outcome: Outcome, (words, confidence): (&str, Option<f64>), voice: Voice) -> Heard {
        Heard {
            outcome,
            decision: Decision {
                command: confidence.map(|_| 0),
                heard: words.into(),
                confidence,
                ..Decision::default()
            },
            voice,
            segment: Segment {
                samples: vec![i16::MAX; FRAME],
                preroll: 0,
                speech: MS * 500,
            },
            steps: Steps::default(),
            noises: Noises::default(),
        }
    }

    #[test]
    fn a_line_says_what_happened_and_why() {
        let mut config = recordings_config();
        config.min_confidence = 0.96;
        config.commands[0].trigger = vec!["go chat".into(), "go tchat".into()];
        let sure = ("go chat", Some(0.95));
        for (outcome, words, voice, expected) in [
            (
                Outcome::NoMatch,
                ("", None),
                Voice::Unchecked,
                "no match    heard nothing |",
            ),
            (
                Outcome::NoMatch,
                ("/i kɔ̃t/", None),
                Voice::Unchecked,
                "no match    heard /i kɔ̃t/ |",
            ),
            (
                Outcome::Unsure(0),
                sure,
                Voice::Unchecked,
                "unsure      go chat: under min_confidence (0.96) | confidence=0.95",
            ),
            (
                Outcome::Unsure(0),
                ("go tchat", Some(0.95)),
                Voice::Unchecked,
                "unsure      go chat: under min_confidence (0.96); heard \"go tchat\" | \
                 confidence=0.95",
            ),
            (
                Outcome::OtherVoice(0),
                sure,
                Voice::Near(0.25),
                "other voice go chat: too far from yours, under 0.43 | confidence=0.95 voice=0.25",
            ),
            (
                Outcome::OtherVoice(0),
                ("go chat", Some(0.9599)),
                Voice::Unknown,
                "other voice go chat: too little speech to tell whose voice | \
                 confidence=0.95 voice=unknown",
            ),
            (
                Outcome::Dropped(0),
                sure,
                Voice::Unknown,
                "dropped     go chat: too long, over 3008 ms | confidence=0.95 voice=unknown",
            ),
            (
                Outcome::Dropped(0),
                ("", None),
                Voice::Unknown,
                "dropped     go chat: too long, over 3008 ms | voice=unknown",
            ),
            (
                Outcome::TooLong,
                ("", None),
                Voice::Unchecked,
                "too long    over 3008 ms |",
            ),
            (
                Outcome::TooLong,
                ("/i kɔ̃t/", None),
                Voice::Unchecked,
                "too long    over 3008 ms; heard /i kɔ̃t/ |",
            ),
        ] {
            assert_eq!(
                line(&heard(outcome, words, voice), &config, Some("a.wav")),
                format!("{expected} speech=500ms level=0dB saved=a.wav")
            );
        }
        let mut ambiguous = heard(Outcome::Unsure(0), sure, Voice::Unchecked);
        ambiguous.decision.doubt = Doubt::Ambiguous;
        let line = line(&ambiguous, &config, None);
        let expected = "unsure      go chat: another command or word fits as well | ";
        assert!(line.starts_with(expected), "{line}");
    }

    #[test]
    fn a_line_tells_the_response_and_the_noises_before() {
        let config = recordings_config();
        let phrase = config.commands[0].first_phrase();
        let mut heard = heard(Outcome::Obeyed(0), (phrase, Some(0.9)), Voice::Unchecked);
        heard.steps.add("decode", 52 * MS);
        heard.steps.add("notify", Duration::ZERO);
        for ms in [30, 130, 20] {
            heard.noises.add(ms * MS);
        }
        let line = line(&heard, &config, None);
        assert!(line.starts_with("ok          go "), "{line}");
        assert!(
            line.ends_with(
                " | confidence=0.90 speech=500ms level=0dB response=52ms decode=52ms \
                 noises=3 longest_noise=130ms"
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
        for (voice, shown) in [(least, "0.43"), (least.next_down(), "0.42")] {
            assert_eq!(format!("{:.2}", rounded_down(voice.into())), shown);
        }
    }

    #[test]
    fn a_summary_counts_what_was_heard() {
        let mut summary = Summary::start();
        let mut noises = Noises::default();
        assert_eq!(summary.counts(noises), "");
        summary.add(Outcome::NoMatch);
        summary.add(Outcome::NoMatch);
        assert_eq!(summary.counts(noises), "2 no match");
        noises.add(30 * MS);
        assert_eq!(summary.counts(noises), "2 no match, 1 noise, 30 ms at most");
    }

    #[test]
    fn loudness_is_the_loudest_frames() {
        let quiet = [i16::MAX / 10; FRAME];
        let samples = [[0; FRAME], quiet, [0; FRAME]].concat();
        assert!((loudness(&samples) + 20.0).abs() < 0.1);
        assert!(loudness(&[]) < -90.0);
    }
}
