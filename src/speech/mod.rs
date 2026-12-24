//! Hears the config's phrases by their sounds: Vosk's French network scores each
//! part of each phone, and voicy looks for the phrases among them. No list of
//! words: any phrase that can be read, or written as it sounds, can be heard.

mod acoustic;
mod ivector;
mod kaldi;
mod layer;
mod lexicon;
mod matrix;
mod mfcc;
mod spelling;
mod spotter;

use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;

use acoustic::{AHEAD, Acoustic, Features, Memory, STEP};
use ivector::{Adaptation, Extractor};
use lexicon::{Lexicon, Parts, Sound};
use mfcc::{Mfcc, SHIFT};
use spotter::{Progress, Spotter};

use crate::download::Download;
use crate::sys::files;

/// Vosk's small French network, without its decoder.
pub const FRENCH: Download = Download {
    name: "vosk-model-small-fr-0.22",
    extension: "zip",
    site: "https://alphacephei.com/vosk/models",
    sha256: "cabf6180e177eb9b3a9a9d43a437bd5e549f3a7d09525e5d69a3fed787be12ad",
};

/// Below this confidence, a speech isn't a phrase, not even an unsure one.
const LIKE_A_PHRASE: f32 = 0.3;
/// The least likelihood, in nats, that tells a command from the second best.
const MARGIN: f32 = 2.0;
/// The same, from a longer command that may be being said: "kit code" is nearly
/// the start of "kit copilote".
const UNFINISHED: f32 = 5.0;
/// The same, from another word whose last sound may be being said: "clo" starts
/// "claude", and "close". More of it would miss commands.
const LAST_SOUND: f32 = 1.0;
/// How much likelier a French word one sound away must be, to have been said
/// instead: "kit close", not "kit claude".
const OTHER_WORD: f32 = 2.0;

/// What a phrase heard may be instead, the worst last. Said to its end, it is no longer
/// the start of anything.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Doubt {
    #[default]
    None,
    /// A phrase nobody asked for, which only differs from it by its last sounds.
    WordUnfinished,
    /// The start of another command's.
    PhraseUnfinished,
    /// Another command, or a phrase nobody asked for: they fit nearly as well.
    Ambiguous,
}

#[derive(Default)]
pub struct Decision {
    /// Index of the command asked for, maybe not surely.
    pub command: Option<usize>,
    /// The command best heard so far, whatever was said next.
    pub starts_with: Option<usize>,
    /// The command's phrase; else the sounds, in French letters; else nothing.
    pub heard: String,
    /// The command's, from 0 to 1. Every `min_confidence` relies on its scale: 1 is a
    /// perfect match, 0.6 the worst that is usual.
    pub confidence: Option<f64>,
    pub doubt: Doubt,
    /// The samples the phrase was said in.
    pub said: Range<usize>,
}

/// The networks, loaded.
pub struct Model {
    dir: PathBuf,
    mfcc: Mfcc,
    acoustic: Acoustic,
    parts: Parts,
    extractor: Extractor,
}

impl Model {
    /// Loads them, downloading them on first run.
    pub fn load() -> Result<Arc<Self>, String> {
        let dir = FRENCH.fetched()?;
        let network = || {
            let model = files::read_bytes(&dir.join("am/final.mdl"))?;
            Ok::<_, String>((Acoustic::read(&model)?, lexicon::parts(&model)?))
        };
        let (network, extractor) = std::thread::scope(|scope| {
            let extractor = scope.spawn(|| Extractor::read(&dir.join("ivector")));
            (network(), extractor.join())
        });
        let (acoustic, parts) = network?;
        Ok(Arc::new(Self {
            mfcc: Mfcc::new(),
            acoustic,
            parts,
            extractor: extractor.map_err(|_| "loading the model crashed")??,
            dir,
        }))
    }

    /// The words of `phrase` whose sounds are only guessed from their letters.
    pub fn guessed(&self, phrase: &str) -> Result<Vec<String>, String> {
        let words: Vec<&str> = phrase.split(' ').collect();
        let lexicon = self.lexicon(&words)?;
        let sure = |word: &str| lexicon.words.contains_key(word) || spelling::is_sure(word);
        Ok((words.into_iter())
            .filter(|word| !sure(word))
            .map(str::to_owned)
            .collect())
    }

    /// The sounds of `words`, said one way.
    fn sounds_of(&self, words: &str) -> Result<Vec<Sound>, String> {
        let words: Vec<&str> = words.split_whitespace().collect();
        if words.is_empty() {
            return Ok(vec![]);
        }
        let lexicon = self.lexicon(&words)?;
        let way = |word: &&str| {
            spelling::ways(word, lexicon.words.get(*word))
                .into_iter()
                .next()
        };
        Ok(words.iter().filter_map(way).flatten().collect())
    }

    fn lexicon(&self, words: &[&str]) -> Result<Lexicon, String> {
        Lexicon::read(&self.dir, &self.parts, words)
    }

    /// Of `samples`, every 10 ms.
    fn features(&self, samples: &[i16]) -> Vec<Features> {
        self.mfcc.frames(&louder(samples)).collect()
    }
}

/// Listens for the config's phrases, one speech at a time.
pub struct Recognizer {
    model: Arc<Model>,
    spotter: Spotter,
    /// Each phrase, and the index of its command.
    phrases: Vec<(String, usize)>,
    /// Of the speech so far, every 10 ms.
    features: Vec<Features>,
    hearing: Hearing,
    /// To the last voices heard.
    adaptation: Adaptation,
}

/// Where the network and the search are in the speech.
#[derive(Clone)]
struct Hearing {
    memory: Memory,
    progress: Progress,
}

impl Recognizer {
    /// Listens for `phrases`. Also returns what is wrong with some: left out, for a
    /// word that can't be read, or the same as another command's, once said.
    pub fn new(
        model: &Arc<Model>,
        phrases: &[(String, usize)],
    ) -> Result<(Self, Vec<String>), String> {
        let words: Vec<&str> = phrases
            .iter()
            .flat_map(|(phrase, _)| phrase.split(' '))
            .collect();
        let lexicon = model.lexicon(&words)?;
        let ways = |word: &str| spelling::ways(word, lexicon.words.get(word));
        let mut problems = vec![];
        let mut sounds: Vec<spotter::Words> = vec![];
        let (mut others, mut endings) = (vec![], vec![]);
        let mut kept: Vec<(String, usize)> = vec![];
        for (phrase, command) in phrases.iter().cloned() {
            let words: spotter::Words = phrase.split(' ').map(ways).collect();
            let unread = phrase.split(' ').zip(&words).find(|word| word.1.is_empty());
            if let Some((word, _)) = unread {
                problems.push(format!(
                    "\"{phrase}\" can't be heard: voicy can't read \"{word}\". Write it as it \
                     sounds, in IPA: /ʒitʃat/"
                ));
                continue;
            }
            let alike = (kept.iter().zip(&sounds))
                .find(|((_, other), said)| *other != command && sound_alike(said, &words));
            if let Some(((other, _), _)) = alike {
                problems.push(format!(
                    "\"{phrase}\" sounds the same as \"{other}\", another command's: voicy \
                     can't tell which one you say. Change one"
                ));
            }
            // Not the first of two, as "kit", nor longer phrases: enough tells them.
            if words.len() <= 2
                && let Some((last, before)) = words.split_last()
            {
                let ending = |word: &Vec<Sound>| last.iter().any(|way| same_start(way, word));
                let near = lexicon.neighbours(last).into_iter();
                let (ending, other): (Vec<_>, Vec<_>) = near.partition(ending);
                for (near, phrases) in [(ending, &mut endings), (other, &mut others)] {
                    if !near.is_empty() {
                        phrases.push([before, &[near]].concat());
                    }
                }
            }
            sounds.push(words);
            kept.push((phrase, command));
        }
        if kept.is_empty() {
            return Err(format!("no phrase can be heard: {}", problems.join("; ")));
        }
        // One of the phrases is as likely as itself: the margin tells it from the others.
        for ending in &mut endings {
            leave_out(&sounds, ending);
        }
        endings.retain(|ending| !ending.iter().any(Vec::is_empty));
        let spotter = Spotter::new(&lexicon, &sounds, &others, &endings)?;
        let recognizer = Self {
            features: vec![],
            hearing: Hearing::new(&spotter),
            spotter,
            phrases: kept,
            adaptation: model.extractor.start(),
            model: Arc::clone(model),
        };
        Ok((recognizer, problems))
    }

    /// The phrases it can hear, and the index of each one's command.
    pub fn phrases(&self) -> &[(String, usize)] {
        &self.phrases
    }

    /// Takes the speech, 16 kHz mono, from its start to now.
    pub fn follow(&mut self, samples: &[i16]) {
        let new = self.features.len() * SHIFT;
        let voice = &self.adaptation.voice;
        for features in (self.model).features(samples.get(new..).unwrap_or_default()) {
            self.features.push(features);
            (self.hearing).hear(&features, &self.model.acoustic, &self.spotter, voice);
        }
    }

    /// Whether what was heard until now may be about to be a phrase.
    pub fn near_end(&self) -> bool {
        self.spotter.near_end(&self.hearing.progress)
    }

    /// What the speech says, if it ends here. It may go on.
    pub fn decide(&mut self, samples: &[i16]) -> Decision {
        self.follow(samples);
        self.decision(&self.ended_now())
    }

    /// `decision`, what [`Self::decide`] just gave, or a surer one: the speech is
    /// heard again in each way left, until one is `enough`. That is with an ear for
    /// its own voice, given `spoken`, its samples that aren't silence; and `cleaned`
    /// of its noise, if there is any.
    pub fn surer<'c>(
        &self,
        decision: Decision,
        cleaned: impl FnOnce() -> Option<&'c [i16]>,
        spoken: Option<&Range<usize>>,
        enough: impl Fn(&Decision) -> bool,
    ) -> Decision {
        if enough(&decision) {
            return decision;
        }
        let mut surest = decision;
        let mut hear_again = |features: &[Features], voice: &Features| {
            let mut hearing = Hearing::new(&self.spotter);
            for features in features {
                hearing.hear(features, &self.model.acoustic, &self.spotter, voice);
            }
            let again = self.decision(&self.ended(hearing, features.last(), voice));
            if again.confidence > surest.confidence {
                surest = again;
            }
            enough(&surest)
        };
        let own_voice = |features: &[Features]| {
            let mut adaptation = self.adaptation.clone();
            let spoken = within(features, spoken?.clone());
            self.model.extractor.adapt(&mut adaptation, spoken);
            Some(adaptation.voice)
        };
        if let Some(voice) = own_voice(&self.features)
            && hear_again(&self.features, &voice)
        {
            return surest;
        }
        let Some(cleaned) = cleaned() else {
            return surest;
        };
        let cleaned = self.model.features(cleaned);
        if !hear_again(&cleaned, &self.adaptation.voice)
            && let Some(voice) = own_voice(&cleaned)
        {
            hear_again(&cleaned, &voice);
        }
        surest
    }

    /// The speech followed, if it ends here.
    fn ended_now(&self) -> Progress {
        let voice = &self.adaptation.voice;
        self.ended(self.hearing.clone(), self.features.last(), voice)
    }

    /// As if the `last` frame lasted: what the network still waits for.
    fn ended(&self, mut hearing: Hearing, last: Option<&Features>, voice: &Features) -> Progress {
        for last in last.into_iter().cycle().take(AHEAD) {
            hearing.hear(last, &self.model.acoustic, &self.spotter, voice);
        }
        hearing.progress
    }

    fn decision(&self, progress: &Progress) -> Decision {
        let command_of = |found: &spotter::Found| self.phrases[found.phrase].1;
        let like_a_phrase = |found: &spotter::Found| found.confidence >= LIKE_A_PHRASE;
        let passed = progress.passed.as_ref();
        let starts_with = passed.filter(|found| like_a_phrase(found)).map(command_of);
        let Some(found) = self.spotter.found(progress).filter(like_a_phrase) else {
            let words = Spotter::sounds(progress);
            let words: Vec<String> = words.iter().map(|word| spelling::letters(word)).collect();
            return Decision {
                starts_with,
                heard: words.join(" "),
                ..Decision::default()
            };
        };
        let (phrase, command) = &self.phrases[found.phrase];
        let second = (self.spotter.all_found(progress))
            .filter(|other| command_of(other) != *command)
            .map(|other| other.likelihood)
            .fold(f32::NEG_INFINITY, f32::max);
        let ending = self.spotter.ending(progress);
        let other = self.spotter.other(progress).max(ending);
        let longer = || {
            (self.spotter.begun(progress, found.said.start))
                .filter(|(other, _)| self.phrases[*other].1 != *command)
                .any(|(other, likelihood)| {
                    found.likelihood - likelihood < UNFINISHED
                        || starts_with_words(&self.phrases[other].0, phrase)
                })
        };
        let doubt = if found.likelihood - second < MARGIN || other - found.likelihood > OTHER_WORD {
            Doubt::Ambiguous
        } else if longer() {
            Doubt::PhraseUnfinished
        } else if found.likelihood - ending < LAST_SOUND {
            Doubt::WordUnfinished
        } else {
            Doubt::None
        };
        let confidence = match doubt {
            // The least there is: hearing it again may tell.
            Doubt::Ambiguous => LIKE_A_PHRASE,
            _ => found.confidence,
        };
        Decision {
            command: Some(*command),
            starts_with,
            heard: phrase.clone(),
            confidence: Some(confidence.into()),
            doubt,
            said: found.said.start * STEP * SHIFT..found.said.end * STEP * SHIFT,
        }
    }

    /// How what the user says between the words `before` and `after` sounds in each of
    /// `takes`, as a phrase may write it: `/ʒitʃat/`. Nothing for a take without any.
    pub fn spelled(
        &mut self,
        (before, after): (&str, &str),
        takes: &[Vec<i16>],
    ) -> Result<Vec<String>, String> {
        let before = self.model.sounds_of(before)?;
        let after = self.model.sounds_of(after)?;
        // Twice: it gets used to the voice first.
        for take in takes {
            self.sounds_in(take);
        }
        let mut spelled = vec![];
        for take in takes {
            let heard = self.sounds_in(take);
            let sounds = spelling::between(&before, &heard, &after);
            if !sounds.is_empty() {
                spelled.push(format!("/{}/", spelling::ipa(sounds)));
            }
        }
        Ok(spelled)
    }

    /// The sounds in a speech of its own, whatever it means.
    fn sounds_in(&mut self, speech: &[i16]) -> Vec<Sound> {
        self.end(0..0);
        self.follow(speech);
        let sounds = Spotter::sounds(&self.ended_now()).concat();
        self.end(0..speech.len());
        sounds
    }

    /// Forgets how the last voices sounded: the microphone changed.
    pub fn forget_voice(&mut self) {
        self.adaptation = self.model.extractor.start();
    }

    /// The speech is over: forgets it, but how it sounded in these samples, for
    /// voicy to hear the next ones better. Only the user's: those of a command.
    pub fn end(&mut self, spoken: Range<usize>) {
        self.hearing = Hearing::new(&self.spotter);
        let spoken = within(&self.features, spoken);
        self.model.extractor.adapt(&mut self.adaptation, spoken);
        self.features.clear();
    }
}

/// Leaves out of `ending` the last words that make one of these `phrases`.
fn leave_out(phrases: &[spotter::Words], ending: &mut spotter::Words) {
    let Some((last, before)) = ending.split_last_mut() else {
        return;
    };
    let same = |phrase: &&spotter::Words| sound_alike(&phrase[..phrase.len() - 1], before);
    for word in phrases.iter().filter(same).filter_map(|words| words.last()) {
        last.retain(|way| !word.contains(way));
    }
}

/// Whether two phrases may be said the same way.
fn sound_alike(a: &[Vec<Vec<Sound>>], b: &[Vec<Vec<Sound>>]) -> bool {
    let word_alike = |(a, b): (&Vec<_>, &Vec<_>)| a.iter().any(|way| b.contains(way));
    a.len() == b.len() && a.iter().zip(b).all(word_alike)
}

/// Whether `word` is said as `way` is, but for the end.
fn same_start(way: &[Sound], word: &[Sound]) -> bool {
    word.starts_with(&way[..way.len() - 1])
}

/// Whether `text` is `start`, or goes on with another word.
fn starts_with_words(text: &str, start: &str) -> bool {
    text.strip_prefix(start)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(' '))
}

/// The `features` of these samples.
fn within(features: &[Features], samples: Range<usize>) -> &[Features] {
    let last = features.len();
    &features[(samples.start / SHIFT).min(last)..(samples.end / SHIFT).min(last)]
}

/// Twice, clipped as 16 bits would: what the limits were measured with.
fn louder(samples: &[i16]) -> Vec<f32> {
    (samples.iter())
        .map(|&x| (f32::from(x) * 2.0).clamp(i16::MIN.into(), i16::MAX.into()))
        .collect()
}

impl Hearing {
    fn new(spotter: &Spotter) -> Self {
        Self {
            memory: Memory::default(),
            progress: spotter.start(),
        }
    }

    fn hear(
        &mut self,
        features: &Features,
        acoustic: &Acoustic,
        spotter: &Spotter,
        voice: &Features,
    ) {
        if let Some(scores) = acoustic.hear(&mut self.memory, features, voice) {
            spotter.hear(&mut self.progress, &scores);
        }
    }
}

/// Need the French model, as the tests of the whole pipeline.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures;

    fn recognizer(phrases: &[&str]) -> (Recognizer, Vec<String>) {
        let phrases: Vec<_> = (phrases.iter().zip(0..))
            .map(|(phrase, command)| ((*phrase).to_owned(), command))
            .collect();
        Recognizer::new(&Model::load().unwrap(), &phrases).unwrap()
    }

    fn go_terminal() -> Vec<i16> {
        fixtures::recording("go-terminal").concat()
    }

    #[test]
    fn a_word_may_be_new_or_written_as_it_sounds() {
        for phrase in ["go terminal", "go tairminalle", "go /tɛʁminal/"] {
            let (mut recognizer, _) = recognizer(&["go firefox", phrase]);
            let decision = recognizer.decide(&go_terminal());
            assert_eq!(decision.starts_with, Some(1), "{phrase}");
        }
    }

    #[test]
    fn what_is_no_phrase_is_told_in_letters() {
        let (mut recognizer, _) = recognizer(&["kit firefox"]);
        let decision = recognizer.decide(&go_terminal());
        assert_eq!(decision.command, None);
        assert!(decision.heard.contains("tèrminal"), "{}", decision.heard);
    }

    #[test]
    fn a_word_one_sound_away_is_another() {
        let model = Model::load().unwrap();
        let lexicon = model.lexicon(&["claude", "code"]).unwrap();
        let near = |word: &str| -> Vec<String> {
            let near = lexicon.neighbours(&spelling::ways(word, lexicon.words.get(word)));
            near.iter().map(|way| spelling::ipa(way)).collect()
        };
        let (claude, code) = (near("claude"), near("code"));
        assert!(claude.contains(&"kloz".to_owned()), "{claude:?}");
        assert!(code.contains(&"kɔt".to_owned()), "{code:?}");
        // "claude" itself, as some say it, and "classed".
        for same in ["klod", "klɔd", "klad"] {
            assert!(!claude.contains(&same.to_owned()), "{claude:?}");
        }
    }

    #[test]
    fn a_word_isnt_over_before_its_last_sound() {
        let samples = fixtures::samples("go-claude");
        let (mut recognizer, _) = recognizer(&["go claude"]);
        let sure: Vec<Doubt> = (0..=samples.len())
            .step_by(SHIFT)
            .map(|end| recognizer.decide(&samples[..end]))
            .filter(|decision| decision.confidence >= Some(0.6))
            .map(|decision| decision.doubt)
            .filter(|&doubt| doubt <= Doubt::WordUnfinished)
            .collect();
        assert!(sure.contains(&Doubt::WordUnfinished));
        assert_eq!(sure.last(), Some(&Doubt::None));
    }

    #[test]
    fn a_phrase_doesnt_wait_for_another_that_ends_otherwise() {
        let samples = fixtures::samples("go-claude");
        let surest = |phrases: &[&str]| {
            let (mut recognizer, _) = recognizer(phrases);
            recognizer.decide(&samples).doubt
        };
        assert_eq!(surest(&["go claude"]), Doubt::None);
        assert_eq!(surest(&["go claude", "go close"]), Doubt::None);
        assert_eq!(surest(&["go close", "go claude"]), Doubt::None);
    }

    #[test]
    fn a_phrase_that_cant_be_read_is_left_out() {
        let (recognizer, left_out) = recognizer(&["go terminal", "go 日本"]);
        assert_eq!(recognizer.phrases().len(), 1);
        assert!(left_out[0].contains("日本"), "{left_out:?}");
    }

    #[test]
    fn phrases_that_sound_the_same_are_told() {
        let (_, problems) = recognizer(&["go terminal", "go firefox", "go tèrminal"]);
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].contains("\"go terminal\""), "{problems:?}");
    }

    #[test]
    fn what_was_heard_doesnt_depend_on_how_it_came() {
        let samples = go_terminal();
        let (mut whole, _) = recognizer(&["go terminal"]);
        let (mut parts, _) = recognizer(&["go terminal"]);
        for end in (0..samples.len()).step_by(256) {
            parts.decide(&samples[..end]);
        }
        let (whole, parts) = (whole.decide(&samples), parts.decide(&samples));
        assert_eq!(whole.confidence, parts.confidence);
        assert_eq!(whole.said, parts.said);
    }

    #[test]
    fn a_command_tunes_it_to_its_voice() {
        let samples = go_terminal();
        let (mut recognizer, _) = recognizer(&["go terminal"]);
        let before = recognizer.adaptation.voice;
        recognizer.decide(&samples);
        recognizer.end(0..0);
        assert_eq!(recognizer.adaptation.voice, before);
        recognizer.decide(&samples);
        recognizer.end(0..samples.len());
        assert_ne!(recognizer.adaptation.voice, before);
    }
}
