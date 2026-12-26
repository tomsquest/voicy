use std::cell::OnceCell;
use std::ops::Range;
use std::sync::Arc;

use super::background::Background;
use super::eager::{self, Eager};
use super::segments::{Moment, Segment};
use super::{Heard, Noises, Outcome, Stats};
use crate::config::Config;
use crate::sound::Frame;
use crate::sound::microphone::Source;
use crate::speech::{Decision, Doubt, Model, Recognizer};
use crate::sys::time::Steps;
use crate::voice::{Obeyed, Voice, Voices};

pub struct Judge {
    recognizer: Recognizer,
    voices: Voices,
    limits: Limits,
    background: Background,
    eager: Eager,
}

impl Judge {
    pub fn new(model: &Arc<Model>, config: &Config) -> Result<(Self, Vec<String>), String> {
        let (recognizer, problems) = Recognizer::new(model, &config.phrases())?;
        let commands = 0..config.commands.len();
        let judge = Self {
            recognizer,
            voices: Voices::default(),
            limits: Limits(commands.map(|i| config.min_confidence(i)).collect()),
            background: Background::default(),
            eager: Eager::default(),
        };
        Ok((judge, problems))
    }

    pub fn phrases(&self) -> &[(String, usize)] {
        self.recognizer.phrases()
    }

    pub fn obey_only(&mut self, voices: Voices) {
        self.voices = voices;
    }

    pub fn hear_through(&mut self, microphone: &Source) -> Obeyed {
        self.recognizer.forget_voice();
        self.background = Background::default();
        self.voices.hear_through(microphone)
    }

    pub fn forget(&mut self) {
        self.end(0..0);
        self.background = Background::default();
    }

    pub fn hear_background(&mut self, frame: &Frame) {
        self.background.hear(frame);
    }

    pub fn answer(
        &mut self,
        moment: Moment,
        segment: &Segment,
        stats: &mut Stats,
    ) -> Option<Heard> {
        (stats.steps).time_more("follow", || self.recognizer.follow(&segment.samples));
        let look = match moment {
            Moment::Speech => self.eager.is_due(segment.speech) && self.recognizer.near_end(),
            Moment::Quiet | Moment::LongPause => false,
            Moment::Pause | Moment::End => true,
        };
        if !look {
            return None;
        }
        let ended = moment == Moment::End;
        // While the user speaks, there is no time to hear it twice.
        let background = (moment != Moment::Speech).then_some(&self.background);
        let speech = Speech::new(&segment.samples, segment.spoken(), background);
        let mut steps = Steps::default();
        steps.add("silence", moment.silence());

        let spoken = ended.then_some(&speech.spoken);
        let decision = stats.step(&mut steps, "decode", || {
            decide(&mut self.recognizer, &self.limits, &speech, spoken)
        });
        stats.decodings += 1;
        let enough = self.limits.enough(&decision, moment);
        let answers = match moment {
            Moment::Pause => enough,
            Moment::End => true,
            _ => {
                let found = decision.command.filter(|_| enough);
                self.eager.confirms(segment.speech, found)
            }
        };
        if !answers {
            return None;
        }

        let sure = self.limits.enough(&decision, Moment::End);
        let voice = if sure {
            let whose = || self.voices.whose(speech.parts(&decision.said));
            stats.step(&mut steps, "voiceprint", whose)
        } else {
            Voice::Unchecked
        };
        if !ended && !voice.obeyed() {
            // Not yet: the more speech, the surer whose voice it is.
            return None;
        }
        let outcome = match decision.command {
            None => Outcome::NoMatch,
            Some(command) if !sure => Outcome::Unsure(command),
            Some(command) if !voice.obeyed() => Outcome::OtherVoice(command),
            Some(command) => Outcome::Obeyed(command),
        };
        Some(Heard {
            outcome,
            decision,
            voice,
            segment: segment.clone(),
            steps,
            noises: Noises::default(),
        })
    }

    pub fn question(&mut self, segment: &Segment, stats: &mut Stats) -> Option<usize> {
        let speech = Speech::new(&segment.samples, segment.spoken(), Some(&self.background));
        let decision = (stats.steps).time_more("decode", || {
            decide(&mut self.recognizer, &self.limits, &speech, None)
        });
        stats.decodings += 1;
        let ask = segment.opens_with(&decision.said)
            && decision.doubt != Doubt::PhraseUnfinished
            && !self.limits.enough(&decision, Moment::End);
        let command = decision.command.filter(|_| ask)?;
        let whose = || self.voices.whose(speech.parts(&decision.said));
        let voice = stats.steps.time_more("voiceprint", whose);
        voice.obeyed().then_some(command)
    }

    /// Its start may be a command, missed.
    pub fn answer_conversation(&mut self, segment: &Segment, stats: &mut Stats) -> Heard {
        let speech = Speech::new(segment.start(), segment.spoken(), None);
        let decide = || self.recognizer.decide(speech.samples);
        let decision = stats.steps.time_more("decode", decide);
        stats.decodings += 1;
        let (outcome, voice) = match decision.starts_with {
            None => (Outcome::TooLong, Voice::Unchecked),
            Some(command) => {
                let whose = || self.voices.whose(speech.parts(&decision.said));
                let voice = stats.steps.time_more("voiceprint", whose);
                (Outcome::Dropped(command), voice)
            }
        };
        Heard {
            outcome,
            decision,
            voice,
            segment: segment.clone(),
            steps: Steps::default(),
            noises: Noises::default(),
        }
    }

    pub fn end(&mut self, said: Range<usize>) {
        self.recognizer.end(said);
        self.eager = Eager::default();
    }
}

fn decide(
    recognizer: &mut Recognizer,
    limits: &Limits,
    speech: &Speech,
    spoken: Option<&Range<usize>>,
) -> Decision {
    let decision = recognizer.decide(speech.samples);
    recognizer.surer(
        decision,
        || speech.cleaned(),
        spoken,
        |decision| limits.enough(decision, Moment::End),
    )
}

struct Limits(Vec<f64>);

impl Limits {
    /// The sooner, the surer it must be: the user may go on.
    fn enough(&self, decision: &Decision, moment: Moment) -> bool {
        let (worst, least) = match moment {
            Moment::Pause => (Doubt::WordUnfinished, 0.0),
            Moment::End => (Doubt::PhraseUnfinished, 0.0),
            _ => (Doubt::None, eager::MIN_CONFIDENCE),
        };
        let confident = |command: usize| decision.confidence >= Some(self.0[command].max(least));
        decision.doubt <= worst && decision.command.is_some_and(confident)
    }
}

struct Speech<'a> {
    samples: &'a [i16],
    /// Maybe more than there are.
    spoken: Range<usize>,
    background: Option<&'a Background>,
    cleaned: OnceCell<Option<Vec<i16>>>,
}

impl<'a> Speech<'a> {
    fn new(samples: &'a [i16], spoken: Range<usize>, background: Option<&'a Background>) -> Self {
        Self {
            samples,
            spoken,
            background,
            cleaned: OnceCell::new(),
        }
    }

    fn cleaned(&self) -> Option<&[i16]> {
        let background = self.background?;
        let clean = || {
            let loud = background.is_loud_behind(part(self.samples, &self.spoken));
            loud.then(|| background.taken_off(self.samples))
        };
        self.cleaned.get_or_init(clean).as_deref()
    }

    /// The best first: the phrase may be too short to tell.
    fn parts(&self, said: &Range<usize>) -> impl Iterator<Item = &[i16]> {
        let ranges = [said.clone(), self.spoken.clone()];
        let cleaned = std::iter::once_with(|| self.cleaned()).flatten();
        (std::iter::once(self.samples).chain(cleaned))
            .flat_map(move |samples| ranges.clone().map(|range| part(samples, &range)))
    }
}

fn part<'a>(samples: &'a [i16], range: &Range<usize>) -> &'a [i16] {
    let end = range.end.min(samples.len());
    samples.get(range.start..end).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::recordings_config;

    #[test]
    fn the_sooner_voicy_answers_the_surer_it_must_be() {
        let limits = Limits(vec![0.5]);
        let obeyed = |confidence: f64, doubt: Doubt| {
            let decision = Decision {
                command: Some(0),
                confidence: Some(confidence),
                doubt,
                ..Decision::default()
            };
            [Moment::Speech, Moment::Pause, Moment::End]
                .map(|moment| limits.enough(&decision, moment))
        };
        assert_eq!(obeyed(0.95, Doubt::None), [true, true, true]);
        assert_eq!(obeyed(0.7, Doubt::None), [false, true, true]);
        // "kit clo" may be "kit close": the last sound tells.
        assert_eq!(obeyed(0.95, Doubt::WordUnfinished), [false, true, true]);
        assert_eq!(obeyed(0.95, Doubt::PhraseUnfinished), [false, false, true]);
        assert_eq!(obeyed(0.95, Doubt::Ambiguous), [false, false, false]);
        assert_eq!(obeyed(0.4, Doubt::None), [false, false, false]);
    }

    #[test]
    fn another_microphone_has_another_noise() {
        let model = Model::load().unwrap();
        let (mut judge, _) = Judge::new(&model, &recordings_config()).unwrap();
        let sound: Frame = std::array::from_fn(|i| if i % 2 == 0 { 3000 } else { -3000 });
        for _ in 0..100 {
            judge.hear_background(&sound);
        }
        let speech = sound.repeat(4);
        assert!(judge.background.is_loud_behind(&speech));
        judge.hear_through(&Source {
            name: "earbuds".into(),
            description: "Earbuds".into(),
        });
        assert!(!judge.background.is_loud_behind(&speech));
    }
}
