//! Nothing here acts, shows or writes anything: the microphone, `voicy replay` and the
//! tests all go through the same [`Ears`], and get the same [`Heard`].

mod background;
mod eager;
mod judge;
pub mod segments;

use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

use crate::config::Config;
use crate::sound::Frame;
use crate::sound::microphone::Source;
use crate::speech::{Decision, Model};
use crate::sys::time::{Steps, timed};
use crate::voice::{Obeyed, Voice, Voices};
use judge::Judge;
use segments::{Length, Moment, Segment, Segmenter};

/// A command is told by its index in the config.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Obeyed(usize),
    Unsure(usize),
    OtherVoice(usize),
    /// A command that starts a speech too long.
    Dropped(usize),
    TooLong,
    NoMatch,
}

pub struct Heard {
    pub outcome: Outcome,
    pub decision: Decision,
    pub voice: Voice,
    pub segment: Segment,
    pub steps: Steps,
    /// Since the last speech.
    pub noises: Noises,
}

impl Heard {
    pub fn obeyed(&self) -> Option<usize> {
        match self.outcome {
            Outcome::Obeyed(command) => Some(command),
            _ => None,
        }
    }

    pub fn is_conversation(&self) -> bool {
        matches!(self.outcome, Outcome::Dropped(_) | Outcome::TooLong)
    }
}

#[derive(Default, Clone, Copy)]
pub struct Noises {
    pub count: usize,
    pub longest: Duration,
}

impl Noises {
    pub fn add(&mut self, length: Duration) {
        self.count += 1;
        self.longest = self.longest.max(length);
    }
}

#[derive(Default)]
pub struct Stats {
    pub sounds: usize,
    pub noises: Noises,
    decodings: u32,
    pub steps: Steps,
}

impl Stats {
    pub fn per_decoding(&self) -> Duration {
        self.steps.took("decode") / self.decodings.max(1)
    }

    fn step<T>(&mut self, answer: &mut Steps, name: &'static str, step: impl FnOnce() -> T) -> T {
        let (result, took) = timed(step);
        answer.add(name, took);
        self.steps.sum(name, took);
        result
    }
}

pub struct Ears {
    segmenter: Segmenter,
    judge: Judge,
    /// Of the command obeyed in the current speech, whose rest is ignored.
    obeyed: Option<Range<usize>>,
    asked: Option<usize>,
    pending_question: Option<usize>,
    noises: Noises,
    stats: Stats,
}

impl Ears {
    pub fn new(model: &Arc<Model>, config: &Config) -> Result<(Self, Vec<String>), String> {
        let (judge, problems) = Judge::new(model, config)?;
        let ears = Self {
            segmenter: Segmenter::default(),
            judge,
            obeyed: None,
            asked: None,
            pending_question: None,
            noises: Noises::default(),
            stats: Stats::default(),
        };
        Ok((ears, problems))
    }

    pub fn phrases(&self) -> &[(String, usize)] {
        self.judge.phrases()
    }

    pub fn obey_only(&mut self, voices: Voices) {
        self.judge.obey_only(voices);
    }

    pub fn hear_through(&mut self, microphone: &Source) -> Obeyed {
        self.judge.hear_through(microphone)
    }

    /// Keeps how the last commands sounded.
    pub fn forget(&mut self) {
        self.segmenter = Segmenter::default();
        self.judge.forget();
        self.obeyed = None;
        self.asked = None;
        self.pending_question = None;
        self.noises = Noises::default();
    }

    pub fn hear(&mut self, frame: &Frame) -> Option<Heard> {
        self.judge.hear_background(frame);
        let stats = &mut self.stats;
        let (moment, segment) = (stats.steps).time_more("detect", || self.segmenter.push(frame))?;
        let ended = moment == Moment::End;
        let mut unsure = None;
        let mut heard = match segment.length() {
            _ if self.obeyed.is_some() => None,
            Length::Command if moment == Moment::LongPause => {
                unsure = self.judge.question(segment, stats);
                None
            }
            Length::Command => self.judge.answer(moment, segment, stats),
            _ if !ended => None,
            Length::Noise => {
                self.noises.add(segment.speech);
                stats.noises.add(segment.speech);
                None
            }
            Length::Conversation => Some(self.judge.answer_conversation(segment, stats)),
        };
        if let Some(heard) = &mut heard {
            heard.noises = std::mem::take(&mut self.noises);
            match heard.outcome {
                Outcome::Obeyed(_) => self.obeyed = Some(heard.decision.said.clone()),
                Outcome::Unsure(command) if heard.segment.opens_with(&heard.decision.said) => {
                    unsure = Some(command);
                }
                _ => {}
            }
        }
        if let Some(command) = unsure
            && self.asked.replace(command) != unsure
        {
            self.pending_question = unsure;
        }
        if ended {
            stats.sounds += 1;
            self.asked = None;
            let said = self.obeyed.take().unwrap_or_default();
            (stats.steps).time_more("adapt", || self.judge.end(said));
        }
        heard
    }

    /// The command may still be obeyed, later in the same speech.
    pub fn take_question(&mut self) -> Option<usize> {
        self.pending_question.take()
    }

    pub fn noises_left(&mut self) -> Option<Noises> {
        let noises = std::mem::take(&mut self.noises);
        (noises.count > 0).then_some(noises)
    }

    pub fn stats(&self) -> &Stats {
        &self.stats
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{recording, recordings_config};
    use crate::sound::FRAME;
    use segments::speeches;

    fn ears(config: &Config) -> Ears {
        Ears::new(&Model::load().unwrap(), config).unwrap().0
    }

    fn hear_all<'f>(ears: &mut Ears, frames: impl IntoIterator<Item = &'f Frame>) -> Vec<Heard> {
        frames
            .into_iter()
            .filter_map(|frame| ears.hear(frame))
            .collect()
    }

    fn outcomes<'f>(ears: &mut Ears, frames: impl IntoIterator<Item = &'f Frame>) -> Vec<Outcome> {
        let heard = hear_all(ears, frames);
        heard.iter().map(|heard| heard.outcome).collect()
    }

    fn command(config: &Config, phrase: &str) -> usize {
        let phrases = config.phrases();
        phrases.iter().find(|(other, _)| other == phrase).unwrap().1
    }

    fn add_longer_command(config: &mut Config) {
        let mut longer = config.commands[0].clone();
        longer.trigger = vec!["go terminal claude".into()];
        config.commands.push(longer);
    }

    fn loud(frame: &Frame) -> bool {
        frame.iter().any(|&s| s.abs() > 1000)
    }

    fn from_speech(recording: &[Frame]) -> &[Frame] {
        &recording[recording.iter().position(loud).unwrap() - 4..]
    }

    /// No speech can follow it more closely, and be another.
    fn until_its_end(recording: &[Frame]) -> &[Frame] {
        let mut segmenter = Segmenter::default();
        let ended = |frame| matches!(segmenter.push(frame), Some((Moment::End, _)));
        &recording[..=recording.iter().position(ended).unwrap()]
    }

    #[test]
    fn recordings_ask_for_the_right_commands() {
        let config = recordings_config();
        let mut ears = ears(&config);
        for phrase in ["go code", "go claude", "go firefox", "go terminal"] {
            let heard = outcomes(&mut ears, &recording(&phrase.replace(' ', "-")));
            assert_eq!(
                heard,
                [Outcome::Obeyed(command(&config, phrase))],
                "{phrase}"
            );
        }
        // Talk, and a word heard as "j": no whole phrase, no action.
        for name in ["quoi", "zizi"] {
            let heard = outcomes(&mut ears, &recording(name));
            assert_eq!(heard, [Outcome::NoMatch], "{name}");
        }
    }

    /// Any speech tunes a recognizer, unless told not to: to a voice on the radio,
    /// say, and it then misses the user's commands.
    #[test]
    fn only_commands_tune_it_to_the_voice_that_says_them() {
        let config = recordings_config();
        let confidence_after = |names: &[&str]| {
            let mut ears = ears(&config);
            for name in names {
                hear_all(&mut ears, &recording(name));
            }
            let heard = hear_all(&mut ears, &recording("go-terminal"));
            heard[0].decision.confidence.unwrap()
        };
        let same = |a: f64, b: f64| (a - b).abs() < 0.001;
        let first = confidence_after(&[]);
        assert!(same(confidence_after(&["quoi", "zizi", "quoi"]), first));
        assert!(!same(confidence_after(&["go-claude", "go-code"]), first));
    }

    /// Speech right after a command makes one segment, too long for a command:
    /// it is obeyed before that, and only once.
    #[test]
    fn a_command_is_obeyed_before_the_speech_that_follows_it() {
        let config = recordings_config();
        let mut ears = ears(&config);
        let (first, speech) = (recording("go-terminal"), recording("go-firefox"));
        let mut frames = first.iter();
        let heard = frames.find_map(|frame| ears.hear(frame)).unwrap();
        assert_eq!(heard.obeyed(), Some(command(&config, "go terminal")));
        assert!(frames.len() > 0, "before the end");
        let start = speech.iter().position(loud).unwrap();
        assert_eq!(outcomes(&mut ears, &speech[start..]), []);
        assert_eq!(ears.stats().sounds, 1);
    }

    #[test]
    fn a_command_may_follow_another_closely() {
        let mut config = recordings_config();
        for at_the_end in [false, true] {
            if at_the_end {
                // It may be the start of another: obeyed once its segment ends.
                add_longer_command(&mut config);
            }
            let (first, second) = (recording("go-terminal"), recording("go-claude"));
            let frames = until_its_end(&first).iter().chain(from_speech(&second));
            let expected = ["go terminal", "go claude"]
                .map(|phrase| Outcome::Obeyed(command(&config, phrase)));
            assert_eq!(outcomes(&mut ears(&config), frames), expected);
        }
    }

    #[test]
    fn a_command_may_follow_talk_closely() {
        let config = recordings_config();
        let (talk, said) = (recording("quoi"), recording("go-claude"));
        let frames = until_its_end(&talk).iter().chain(from_speech(&said));
        let claude = Outcome::Obeyed(command(&config, "go claude"));
        assert_eq!(
            outcomes(&mut ears(&config), frames),
            [Outcome::NoMatch, claude]
        );
    }

    #[test]
    fn a_command_that_starts_a_speech_too_long_is_dropped() {
        let mut config = recordings_config();
        config.min_confidence = 2.0;
        let (talk, said) = (recording("quoi"), recording("go-claude"));
        let loud_part = |recording: &[Frame]| {
            let end = recording.iter().rposition(loud).unwrap();
            from_speech(&recording[..=end]).to_vec()
        };
        let mut long = loud_part(&said);
        for _ in 0..8 {
            long.extend(loud_part(&talk));
        }
        long.extend(vec![[0; FRAME]; 40]);
        let close = [until_its_end(&talk), &long].concat();
        let voices = Voices::of(&[speeches(&recording("go-code")).concat()]);
        for voices in [Voices::default(), voices] {
            let mut ears = ears(&config);
            ears.obey_only(voices);
            let claude = Outcome::Dropped(command(&config, "go claude"));
            for (frames, expected) in [
                (&long, &[claude][..]),
                (&close, &[Outcome::NoMatch, claude]),
            ] {
                assert_eq!(outcomes(&mut ears, frames), expected);
                ears.forget();
            }
        }
    }

    /// Each command asked about, and whether that was at the end.
    fn questions(ears: &mut Ears, recording: &[Frame]) -> Vec<(usize, bool)> {
        (recording.iter())
            .filter_map(|frame| {
                let answered = ears.hear(frame).is_some();
                Some((ears.take_question()?, answered))
            })
            .collect()
    }

    #[test]
    fn an_unsure_command_is_asked_about_once_before_the_end() {
        let mut config = recordings_config();
        let (claude, said) = (command(&config, "go claude"), recording("go-claude"));
        assert_eq!(questions(&mut ears(&config), &said), [], "sure");
        // Never sure enough to obey.
        config.min_confidence = 2.0;
        let mut ears = ears(&config);
        for _ in 0..2 {
            assert_eq!(questions(&mut ears, &said), [(claude, false)]);
        }
        assert_eq!(questions(&mut ears, &recording("quoi")), [], "no command");
    }

    #[test]
    fn what_may_start_a_longer_command_is_asked_about_at_the_end() {
        let mut config = recordings_config();
        config.min_confidence = 2.0;
        add_longer_command(&mut config);
        let terminal = command(&config, "go terminal");
        assert_eq!(
            questions(&mut ears(&config), &recording("go-terminal")),
            [(terminal, true)]
        );
    }

    #[test]
    fn an_unsure_command_in_a_sentence_is_not_asked_about() {
        let mut config = recordings_config();
        config.min_confidence = 2.0;
        let (word, command_said) = (recording("quoi"), recording("go-claude"));
        let word: Vec<Frame> = word.into_iter().filter(loud).collect();
        let sentence = |words| [word.repeat(words), from_speech(&command_said).to_vec()].concat();
        let claude = command(&config, "go claude");
        for (words, asked) in [(0, true), (2, false)] {
            let said = sentence(words);
            assert_eq!(
                outcomes(&mut ears(&config), &said),
                [Outcome::Unsure(claude)]
            );
            assert_eq!(!questions(&mut ears(&config), &said).is_empty(), asked);
        }
    }

    /// A fourth higher, and faster.
    fn by_another(speech: &[i16]) -> Vec<i16> {
        (speech.chunks(4))
            .flat_map(|four| four.iter().copied().take(3))
            .collect()
    }

    #[test]
    fn only_the_voice_learnt_is_obeyed() {
        let config = recordings_config();
        let terminal = command(&config, "go terminal");
        let speeches = ["go-code", "go-firefox"].map(|name| speeches(&recording(name)).concat());
        let others = speeches.each_ref().map(|speech| by_another(speech));
        for (speeches, outcome) in [
            (&speeches, Outcome::Obeyed(terminal)),
            (&others, Outcome::OtherVoice(terminal)),
        ] {
            let mut ears = ears(&config);
            ears.obey_only(Voices::of(speeches));
            assert_eq!(outcomes(&mut ears, &recording("go-terminal")), [outcome]);
        }
    }

    #[test]
    fn only_the_voice_learnt_is_asked_before_the_end() {
        let mut config = recordings_config();
        config.min_confidence = 2.0;
        let terminal = command(&config, "go terminal");
        let speech = speeches(&recording("go-code")).concat();
        for (learnt, at_the_end) in [(by_another(&speech), true), (speech, false)] {
            let mut ears = ears(&config);
            ears.obey_only(Voices::of(&[learnt]));
            assert_eq!(
                questions(&mut ears, &recording("go-terminal")),
                [(terminal, at_the_end)]
            );
        }
    }

    #[test]
    fn a_command_too_short_is_a_noise_left() {
        let config = recordings_config();
        let mut ears = ears(&config);
        let command = recording("go-claude");
        let start = &from_speech(&command)[..7];
        assert_eq!(
            outcomes(&mut ears, start.iter().chain(&vec![[0; FRAME]; 40])),
            []
        );
        assert_eq!(ears.noises_left().unwrap().count, 1);
        assert!(ears.noises_left().is_none());
        assert_eq!(ears.stats().noises.count, 1, "of the whole session");
    }
}
