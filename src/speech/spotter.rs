//! Finds phrases among sounds. Each phrase, a chain of phones, competes with
//! any other sounds, chained as French words chain them: what the phrase's best
//! path lacks to be the best of all is its mismatch, 0 when it is exactly what
//! was said. Each word must be there, not only most of the phrase.

use std::ops::Range;

use super::lexicon::{self, Lexicon, PHONES, Phone, SILENCE, Scores, Sound};

/// The mismatch at the limit of what passes for a phrase, in nats: of one of its
/// words...
const WORD: f32 = 15.0;
/// ...of the first one, of 3 sounds at most, and for each more. The others may
/// be said without it: "le terminal", for "kit terminal"...
const FIRST_WORD: f32 = 8.0;
const FIRST_WORD_SOUND: f32 = 1.0;
/// ...and of the whole phrase, of 7 sounds at most, and for each more.
const PHRASE: f32 = 14.0;
const PHRASE_SOUNDS: usize = 7;
const PHRASE_SOUND: f32 = 2.0;
/// The confidence at this limit. It is 1 without any mismatch.
const AT_LIMIT: f32 = 0.6;

/// In frames of 30 ms: the longest silence between two words, and how long a
/// phrase lasts at most, by sound.
const LONGEST_GAP: u8 = 10;
const SLOWEST: usize = 6;
/// Two phrases that start less than this apart, in frames, are heard in the
/// same sounds.
const SAME_START: usize = 3;
/// A path this far behind is lost.
const LOST: f32 = 60.0;
/// The sounds before the end of a phrase from which it may be over: some are
/// said, but not scored yet.
const NEAR_END: u8 = 4;
/// The mismatch at the limit there: of a whole phrase of 14 sounds.
const NEAR_END_LIMIT: f32 = PHRASE + 7.0 * PHRASE_SOUND;

const NEVER: f32 = f32::NEG_INFINITY;
/// The start of [`Progress::heard`].
const NOTHING: u32 = u32::MAX;

/// The ways to say each word of a phrase.
pub type Words = Vec<Vec<Vec<Sound>>>;

pub struct Spotter {
    any: AnySounds,
    nodes: Vec<Node>,
    /// Each one's nodes.
    phrases: Vec<Phrase>,
    /// The same with another word, which nobody asked for.
    others: Vec<Phrase>,
    /// The same, with a word that only its last sounds tell from the phrase's.
    endings: Vec<Phrase>,
}

struct Phrase {
    nodes: Range<usize>,
    /// In its shortest way.
    sounds: usize,
}

/// A phone of a phrase, after a given one.
struct Node {
    scores: Scores,
    cost: f32,
    /// The nodes before it; the first one of a phrase follows any sounds.
    from: Vec<usize>,
    /// The mismatch allowed for its word.
    limit: f32,
    silence: bool,
    /// Its word's index: for a silence, that of the word before.
    word: usize,
    /// Sounds still to come after it.
    left: u8,
}

/// The best path to a node.
#[derive(Clone, Copy)]
struct Path {
    /// How far ahead of the best path of any sounds: 0 or less.
    score: f32,
    /// What its phones cost, included in the score.
    cost: f32,
    /// The score when its current word started.
    before_word: f32,
    /// The worst word so far, relative to its limit.
    worst: f32,
    /// The frame of its first sound.
    start: u32,
    /// Its frames that aren't silence.
    voiced: u32,
    /// Frames of the silence it is in.
    quiet: u8,
}

const NO_PATH: Path = Path {
    score: NEVER,
    cost: 0.0,
    before_word: 0.0,
    worst: 0.0,
    start: 0,
    voiced: 0,
    quiet: 0,
};

/// Any sounds: each pair of phones, in struct-of-arrays.
struct AnySounds {
    lasts: Vec<Phone>,
    scores: Vec<Scores>,
    costs: Vec<f32>,
    /// By phone, where it is the second of its pair.
    of: Vec<Range<usize>>,
}

/// What was heard of a speech so far.
#[derive(Clone)]
pub struct Progress {
    paths: Vec<Path>,
    /// By pair of phones, the best path that ends in the second, and where the
    /// first is in `heard`.
    any: Vec<(f32, u32)>,
    /// By phone, the best of these.
    ends: Vec<(f32, u32)>,
    /// How far ahead of the best end of a word the best path is.
    ahead: f32,
    /// The phones on the best paths: each one, and where the one before is.
    heard: Vec<(Phone, u32)>,
    frame: u32,
    /// The phrase best heard until now, whatever followed it.
    pub passed: Option<Found>,
}

/// A phrase that ends the speech.
#[derive(Clone, Debug)]
pub struct Found {
    pub phrase: usize,
    /// From 0 to 1.
    pub confidence: f32,
    /// How likely the sound is, if it is this phrase.
    pub likelihood: f32,
    /// The frames of its sounds.
    pub said: Range<usize>,
}

impl Spotter {
    pub fn new(
        lexicon: &Lexicon,
        phrases: &[Words],
        others: &[Words],
        endings: &[Words],
    ) -> Result<Self, String> {
        let mut nodes = vec![];
        let mut add = |phrases: &[Words]| {
            (phrases.iter())
                .map(|words| Phrase::new(words, lexicon, &mut nodes))
                .collect::<Option<Vec<_>>>()
                .ok_or("the model lacks a sound")
        };
        Ok(Self {
            phrases: add(phrases)?,
            others: add(others)?,
            endings: add(endings)?,
            any: AnySounds::new(lexicon),
            nodes,
        })
    }

    pub fn start(&self) -> Progress {
        let mut ends = vec![(NEVER, NOTHING); PHONES + 1];
        ends[0].0 = 0.0;
        Progress {
            paths: vec![NO_PATH; self.nodes.len()],
            any: vec![(NEVER, NOTHING); self.any.lasts.len()],
            ends,
            ahead: 0.0,
            heard: vec![],
            frame: 0,
            passed: None,
        }
    }

    /// Takes the scores of the next 30 ms.
    pub fn hear(&self, progress: &mut Progress, scores: &[f32]) {
        let best = self.any.hear(progress, scores);
        let before = progress.paths.clone();
        for (i, node) in self.nodes.iter().enumerate() {
            let (first, next) = node.scores;
            let mut stay = before[i];
            stay.score += scores[usize::from(next)] - best;
            stay.quiet += u8::from(node.silence);
            let mut enter = self.entering(node, &before, progress.frame);
            enter.score += scores[usize::from(first)] - best;
            let mut path = if stay.score >= enter.score {
                stay
            } else {
                enter
            };
            path.voiced += u32::from(!node.silence);
            let lost = path.score < -LOST
                || (path.quiet > LONGEST_GAP && node.left > 0 && !node.from.is_empty());
            progress.paths[i] = if lost { NO_PATH } else { path };
        }
        progress.frame += 1;
        if let Some(found) = self.found(progress)
            && (progress.passed.as_ref()).is_none_or(|passed| passed.confidence < found.confidence)
        {
            progress.passed = Some(found);
        }
    }

    /// The best path into `node`, before its first frame.
    fn entering(&self, node: &Node, before: &[Path], frame: u32) -> Path {
        let Some(&from) =
            (node.from.iter()).max_by(|&&a, &&b| before[a].score.total_cmp(&before[b].score))
        else {
            // From any sounds.
            return Path {
                score: -node.cost,
                cost: node.cost,
                ..NO_PATH
            };
        };
        let last = &self.nodes[from];
        let mut path = before[from];
        path.quiet = u8::from(node.silence);
        if last.from.is_empty() {
            path.start = frame;
            path.voiced = 0;
            path.before_word = path.score;
        } else if !last.silence && (node.silence || node.word != last.word) {
            path = path.after_word(last);
        } else if last.silence {
            path.before_word = path.score;
        }
        path.score -= node.cost;
        path.cost += node.cost;
        path
    }

    /// The likeliest phrase, if the speech ends now with one. Its confidence may
    /// be low.
    pub fn found(&self, progress: &Progress) -> Option<Found> {
        self.all_found(progress)
            .max_by(|a, b| a.likelihood.total_cmp(&b.likelihood))
    }

    /// Each phrase that may end the speech.
    pub fn all_found(&self, progress: &Progress) -> impl Iterator<Item = Found> {
        self.found_in(&self.phrases, progress)
    }

    /// How likely the sound is, if it is one of the `others`.
    pub fn other(&self, progress: &Progress) -> f32 {
        self.likeliest(&self.others, progress)
    }

    /// The same, for the `endings`.
    pub fn ending(&self, progress: &Progress) -> f32 {
        self.likeliest(&self.endings, progress)
    }

    fn likeliest(&self, phrases: &[Phrase], progress: &Progress) -> f32 {
        self.found_in(phrases, progress)
            .map(|found| found.likelihood)
            .fold(NEVER, f32::max)
    }

    fn found_in(&self, phrases: &[Phrase], progress: &Progress) -> impl Iterator<Item = Found> {
        phrases.iter().enumerate().filter_map(|(i, phrase)| {
            let (node, mut path) = (self.paths(phrase, progress))
                .filter(|(node, _)| node.left == 0)
                .max_by(|a, b| a.1.score.total_cmp(&b.1.score))
                .map(|(node, path)| (node, *path))?;
            if path.score == NEVER || path.voiced as usize > SLOWEST * phrase.sounds {
                return None;
            }
            // Short of the best path, maybe within a word.
            path.score -= progress.ahead;
            if !node.silence {
                path = path.after_word(node);
            }
            #[expect(clippy::cast_precision_loss, reason = "a few sounds")]
            let more = phrase.sounds.saturating_sub(PHRASE_SOUNDS) as f32;
            let whole = -path.score / (PHRASE + PHRASE_SOUND * more);
            let mismatch = path.worst.max(whole).max(0.0);
            Some(Found {
                phrase: i,
                confidence: (1.0 - (1.0 - AT_LIMIT) * mismatch * mismatch).max(0.0),
                likelihood: path.score + path.cost,
                said: path.start as usize..progress.frame as usize - usize::from(path.quiet),
            })
        })
    }

    /// Each phrase begun but not over, from about the frame `start`, and how
    /// likely the sound is if it is this one.
    pub fn begun(&self, progress: &Progress, start: usize) -> impl Iterator<Item = (usize, f32)> {
        self.phrases.iter().enumerate().map(move |(i, phrase)| {
            let likelihood = (self.paths(phrase, progress))
                .filter(|(node, _)| node.left > 0 && !node.from.is_empty())
                .filter(|(_, path)| (path.start as usize).abs_diff(start) <= SAME_START)
                .map(|(_, path)| path.score + path.cost - progress.ahead)
                .fold(NEVER, f32::max);
            (i, likelihood)
        })
    }

    fn paths<'a>(
        &'a self,
        phrase: &Phrase,
        progress: &'a Progress,
    ) -> impl Iterator<Item = (&'a Node, &'a Path)> + use<'a> {
        let nodes = phrase.nodes.clone();
        self.nodes[nodes.clone()].iter().zip(&progress.paths[nodes])
    }

    /// Whether a phrase may be over, once what was said is all scored.
    pub fn near_end(&self, progress: &Progress) -> bool {
        let asked = self.phrases.last().map_or(0, |phrase| phrase.nodes.end);
        (self.nodes[..asked].iter().zip(&progress.paths)).any(|(node, path)| {
            node.left <= NEAR_END && path.score > -NEAR_END_LIMIT && path.worst <= 1.0
        })
    }

    /// What was heard, word by word, whatever it means.
    pub fn sounds(progress: &Progress) -> Vec<Vec<Sound>> {
        let mut at = (0_u8..)
            .zip(&progress.ends)
            .filter(|&(phone, _)| lexicon::ends_word(phone))
            .max_by(|(_, a), (_, b)| a.0.total_cmp(&b.0))
            .map_or(NOTHING, |(_, end)| end.1);
        let mut phones = vec![];
        while let Some(&(phone, before)) = progress.heard.get(at as usize) {
            phones.push(phone);
            at = before;
        }
        let mut words: Vec<Vec<Sound>> = vec![];
        for &phone in phones.iter().rev() {
            let Some(sound) = lexicon::sound(phone) else {
                continue;
            };
            match words.last_mut() {
                Some(word) if !lexicon::starts_word(phone) => word.push(sound),
                _ => words.push(vec![sound]),
            }
        }
        words
    }
}

impl Path {
    /// Once the word that ends at `node` is over.
    fn after_word(mut self, node: &Node) -> Self {
        self.worst = self.worst.max((self.before_word - self.score) / node.limit);
        self.before_word = self.score;
        self
    }
}

impl Phrase {
    /// Adds its nodes to `nodes`. None if the model lacks one of its sounds.
    fn new(words: &Words, lexicon: &Lexicon, nodes: &mut Vec<Node>) -> Option<Self> {
        let shortest = |ways: &Vec<Vec<Sound>>| ways.iter().map(Vec::len).min().unwrap_or(0);
        let lengths: Vec<usize> = words.iter().map(shortest).collect();
        let start = nodes.len();
        let mut add = |last, phone, from, word, limit, left: usize| {
            nodes.push(Node {
                scores: lexicon.scores(last, phone)?,
                cost: lexicon.cost(last, phone),
                from,
                limit,
                silence: phone == SILENCE,
                word,
                left: u8::try_from(left).unwrap_or(u8::MAX),
            });
            Some(nodes.len() - 1)
        };
        let sounds: usize = lengths.iter().sum();
        // The nodes that the next word may follow, by phone.
        let mut before: Vec<(Phone, Vec<usize>)> =
            vec![(SILENCE, vec![add(0, SILENCE, vec![], 0, WORD, sounds)?])];
        for (w, ways) in words.iter().enumerate() {
            #[expect(clippy::cast_precision_loss, reason = "a few sounds")]
            let limit = if w == 0 && words.len() > 1 {
                (FIRST_WORD + FIRST_WORD_SOUND * lengths[0].saturating_sub(3) as f32).min(WORD)
            } else {
                WORD
            };
            let after: usize = lengths[w + 1..].iter().sum();
            let mut ends: Vec<(Phone, Vec<usize>)> = vec![];
            for way in ways {
                let phones: Vec<Phone> = lexicon::placed(way).collect();
                let mut last: Vec<(Phone, Vec<usize>)> = before.clone();
                for (i, &phone) in phones.iter().enumerate() {
                    let left = after + phones.len() - 1 - i;
                    let here = last
                        .into_iter()
                        .map(|(last, from)| add(last, phone, from, w, limit, left))
                        .collect::<Option<Vec<_>>>()?;
                    last = vec![(phone, here)];
                }
                for (phone, here) in last {
                    match ends.iter_mut().find(|end| end.0 == phone) {
                        Some(end) => end.1.extend(here),
                        None => ends.push((phone, here)),
                    }
                }
            }
            let silences = ends
                .iter()
                .map(|(phone, from)| add(*phone, SILENCE, from.clone(), w, limit, after))
                .collect::<Option<Vec<_>>>()?;
            before = ends;
            before.push((SILENCE, silences));
        }
        Some(Self {
            nodes: start..nodes.len(),
            sounds,
        })
    }
}

impl AnySounds {
    fn new(lexicon: &Lexicon) -> Self {
        let mut pairs: Vec<_> = lexicon.pairs().collect();
        pairs.sort_unstable_by_key(|&(last, phone, _)| (phone, last));
        let of = (0..=PHONES)
            .map(|phone| {
                let from = pairs.partition_point(|pair| usize::from(pair.1) < phone);
                let to = pairs.partition_point(|pair| usize::from(pair.1) <= phone);
                from..to
            })
            .collect();
        Self {
            lasts: pairs.iter().map(|pair| pair.0).collect(),
            scores: pairs.iter().map(|pair| pair.2).collect(),
            costs: (pairs.iter())
                .map(|&(last, phone, _)| lexicon.cost(last, phone))
                .collect(),
            of,
        }
    }

    /// Returns the score of the best path that ends a word: those of
    /// `progress` are relative to it.
    fn hear(&self, progress: &mut Progress, scores: &[f32]) -> f32 {
        let Progress {
            any, ends, heard, ..
        } = progress;
        let pairs = (self.lasts.iter().zip(&self.scores)).zip(&self.costs);
        for (path, ((&last, &(first, next)), cost)) in any.iter_mut().zip(pairs) {
            let stay = path.0 + scores[usize::from(next)];
            let end = ends[usize::from(last)];
            let enter = end.0 - cost + scores[usize::from(first)];
            *path = if stay >= enter {
                (stay, path.1)
            } else {
                (enter, end.1)
            };
        }
        let (mut best, mut best_end) = (NEVER, NEVER);
        for (phone, (end, range)) in (0_u8..).zip(ends.iter_mut().zip(&self.of)) {
            let path = (any[range.clone()].iter()).max_by(|a, b| a.0.total_cmp(&b.0));
            let Some(&(score, before)) = path else {
                *end = (NEVER, NOTHING);
                continue;
            };
            *end = (score, u32::try_from(heard.len()).unwrap_or(NOTHING));
            heard.push((phone, before));
            best = best.max(score);
            if lexicon::ends_word(phone) {
                best_end = best_end.max(score);
            }
        }
        for path in any.iter_mut().chain(ends) {
            path.0 -= best_end;
        }
        progress.ahead = best - best_end;
        best_end
    }
}
