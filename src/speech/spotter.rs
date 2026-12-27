//! Finds phrases among sounds. Each phrase, a chain of phones, competes with
//! any other sounds, chained as French words chain them: what the phrase's best
//! path lacks to be the best of all is its mismatch, 0 when it is exactly what
//! was said. The first word must be there, not only most of the phrase.

use std::ops::Range;

use super::lexicon::{self, Lexicon, PHONES, Phone, SILENCE, Scores, Sound};

/// The mismatch allowed for each sound of a phrase, in nats. At 1.5, voicy misses more
/// commands; at 2.5, it obeys more often by mistake.
const LIMIT_PER_SOUND: f32 = 2.0;
/// That of the first word of several, in nats: the others may be said without it, "le
/// terminal" for "kit terminal". At 6, voicy misses more commands; at 10, it starts to
/// obey without the first word.
const FIRST_WORD_LIMIT: f32 = 8.0;
const CONFIDENCE_AT_LIMIT: f32 = 0.6;
/// 90 ms, less than any word lasts: "code rouge", begun at the "code" of "kit code",
/// isn't a longer "kit code".
const SAME_START_FRAMES: usize = 3;

const NEVER: f32 = f32::NEG_INFINITY;
/// Ends a chain of [`Progress::heard`].
const NOTHING: u32 = u32::MAX;

pub type Words = Vec<Vec<Vec<Sound>>>;

pub struct Spotter {
    any: AnySounds,
    nodes: Vec<Node>,
    phrases: Vec<Phrase>,
    /// The phrases, with another word, which nobody asked for.
    others: Vec<Phrase>,
    /// The phrases, with a word that only its last sounds tell from theirs.
    endings: Vec<Phrase>,
}

struct Phrase {
    nodes: Range<usize>,
    /// In its shortest way.
    sounds: usize,
}

struct Node {
    scores: Scores,
    cost: f32,
    /// None for the first one, which follows any sounds.
    from: Vec<usize>,
    silence: bool,
    /// A sound of the first word, when others follow it.
    first_word: bool,
    ends_phrase: bool,
}

#[derive(Clone, Copy)]
struct Path {
    /// How far ahead of the best path of any sounds: 0 or less.
    score: f32,
    /// What its phones cost, included in the score.
    cost: f32,
    /// The score when it started.
    before: f32,
    /// The mismatch of its first word, once said.
    first_word: f32,
    start: u32,
    /// Frames of the silence it is in.
    quiet: u32,
}

const NO_PATH: Path = Path {
    score: NEVER,
    cost: 0.0,
    before: 0.0,
    first_word: 0.0,
    start: 0,
    quiet: 0,
};

/// Each pair of phones, in struct-of-arrays.
struct AnySounds {
    lasts: Vec<Phone>,
    scores: Vec<Scores>,
    costs: Vec<f32>,
    /// By phone, where it is the second of its pair.
    of: Vec<Range<usize>>,
}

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

#[derive(Clone, Debug)]
pub struct Found {
    pub phrase: usize,
    pub confidence: f32,
    pub likelihood: f32,
    /// In frames.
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

    pub fn hear(&self, progress: &mut Progress, scores: &[f32]) {
        let best = self.any.hear(progress, scores);
        let before = progress.paths.clone();
        for (i, node) in self.nodes.iter().enumerate() {
            let (first, next) = node.scores;
            let mut stay = before[i];
            stay.score += scores[usize::from(next)] - best;
            stay.quiet += u32::from(node.silence);
            let mut enter = self.entering(node, &before, progress.frame);
            enter.score += scores[usize::from(first)] - best;
            progress.paths[i] = if stay.score >= enter.score {
                stay
            } else {
                enter
            };
        }
        progress.frame += 1;
        if let Some(found) = self.found(progress)
            && (progress.passed.as_ref()).is_none_or(|passed| passed.confidence < found.confidence)
        {
            progress.passed = Some(found);
        }
    }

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
        path.quiet = u32::from(node.silence);
        if last.from.is_empty() {
            path.start = frame;
            path.before = path.score;
        } else if last.first_word && !node.first_word {
            path.first_word = path.before - path.score;
        }
        path.score -= node.cost;
        path.cost += node.cost;
        path
    }

    /// Its confidence may be low.
    pub fn found(&self, progress: &Progress) -> Option<Found> {
        self.all_found(progress)
            .max_by(|a, b| a.likelihood.total_cmp(&b.likelihood))
    }

    pub fn all_found(&self, progress: &Progress) -> impl Iterator<Item = Found> {
        self.found_in(&self.phrases, progress)
    }

    pub fn other(&self, progress: &Progress) -> f32 {
        self.likeliest(&self.others, progress)
    }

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
            let mut path = (self.paths(phrase, progress))
                .filter(|(node, _)| node.ends_phrase)
                .map(|(_, path)| *path)
                .max_by(|a, b| a.score.total_cmp(&b.score))?;
            if path.score == NEVER {
                return None;
            }
            // Short of the best path, maybe within a word.
            path.score -= progress.ahead;
            #[expect(clippy::cast_precision_loss, reason = "a few sounds")]
            let whole = -path.score / (LIMIT_PER_SOUND * phrase.sounds as f32);
            let mismatch = whole.max(path.first_word / FIRST_WORD_LIMIT).max(0.0);
            Some(Found {
                phrase: i,
                confidence: (1.0 - (1.0 - CONFIDENCE_AT_LIMIT) * mismatch * mismatch).max(0.0),
                likelihood: path.score + path.cost,
                said: path.start as usize..(progress.frame - path.quiet) as usize,
            })
        })
    }

    /// Each phrase begun at about the frame `start` but not over, and how likely the sound
    /// is if it is this one.
    pub fn begun(&self, progress: &Progress, start: usize) -> impl Iterator<Item = (usize, f32)> {
        self.phrases.iter().enumerate().map(move |(i, phrase)| {
            let likelihood = (self.paths(phrase, progress))
                .filter(|(node, _)| !node.ends_phrase && !node.from.is_empty())
                .filter(|(_, path)| (path.start as usize).abs_diff(start) <= SAME_START_FRAMES)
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

impl Phrase {
    fn new(words: &Words, lexicon: &Lexicon, nodes: &mut Vec<Node>) -> Option<Self> {
        let shortest = |ways: &Vec<Vec<Sound>>| ways.iter().map(Vec::len).min().unwrap_or(0);
        let start = nodes.len();
        let mut add = |last, phone, from, first_word, ends_phrase| {
            nodes.push(Node {
                scores: lexicon.scores(last, phone)?,
                cost: lexicon.cost(last, phone),
                from,
                silence: phone == SILENCE,
                first_word,
                ends_phrase,
            });
            Some(nodes.len() - 1)
        };
        // The nodes that the next word may follow, by phone.
        let mut before: Vec<(Phone, Vec<usize>)> =
            vec![(SILENCE, vec![add(0, SILENCE, vec![], false, false)?])];
        for (w, ways) in words.iter().enumerate() {
            let first_word = w == 0 && words.len() > 1;
            let last_word = w + 1 == words.len();
            let mut ends: Vec<(Phone, Vec<usize>)> = vec![];
            for way in ways {
                let phones: Vec<Phone> = lexicon::placed(way).collect();
                let mut last: Vec<(Phone, Vec<usize>)> = before.clone();
                for (i, &phone) in phones.iter().enumerate() {
                    let ends_phrase = last_word && i + 1 == phones.len();
                    let here = last
                        .into_iter()
                        .map(|(last, from)| add(last, phone, from, first_word, ends_phrase))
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
                .map(|(phone, from)| add(*phone, SILENCE, from.clone(), false, last_word))
                .collect::<Option<Vec<_>>>()?;
            before = ends;
            before.push((SILENCE, silences));
        }
        Some(Self {
            nodes: start..nodes.len(),
            sounds: words.iter().map(shortest).sum(),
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
