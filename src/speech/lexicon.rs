//! What Vosk's graph knows of French: the sounds of each word, which sounds
//! follow which, and which of the network's scores are about each.
//!
//! The graph is an FST from the parts of phones to words: its lexicon is each
//! path from its start to the end of a word.

use std::collections::HashMap;
use std::path::Path;

use super::kaldi::{Read, Reader};
use crate::sys::files;

/// A sound, whatever its place in a word: its index in [`SYMBOLS`].
pub type Sound = u8;
/// The model's sounds, in its order. Some stand for two it doesn't tell apart.
pub const SYMBOLS: [&str; 36] = [
    "u", "i", "œ̃", "t", "ɔ̃", "x", "z", "f", "p", "ɛ̃", "ø", "ɔ", "j", "a", "k", "l", "d", "b", "w",
    "g", "œ", "ʒ", "ʃ", "ə", "v", "ŋ", "s", "n", "ʁ", "ɑ̃", "ɛ", "y", "ɥ", "e", "m", "o",
];

/// A sound at its place in a word, or silence or noise: 1 to [`PHONES`], and 0
/// for none.
pub type Phone = u8;
pub const PHONES: usize = 154;
pub const SILENCE: Phone = 1;
const NOISE: Phone = 10;
/// The phones up to this one are no sound of a word.
const NO_SOUND: Phone = 10;

/// Sounds often said one for the other.
const ALIKE: [&[&str]; 4] = [&["o", "ɔ"], &["e", "ɛ"], &["ø", "œ", "ə"], &["ɛ̃", "œ̃"]];

/// A word more unlikely than this, in nats, is never said: one of a million.
const RARE: f32 = 14.0;

/// How likely a silence, a noise and a word are after a word.
const SILENCES: f32 = 0.2;
const NOISES: f32 = 0.02;
const WORDS: f32 = 0.78;

/// The scores of a phone's first frame, and of its next ones.
pub type Scores = (u16, u16);
/// The phone and the scores of each part of the graph.
pub type Parts = Vec<(Phone, Scores)>;

fn phones() -> impl Iterator<Item = Phone> {
    (0..=PHONES).filter_map(|phone| Phone::try_from(phone).ok())
}

pub fn symbol(sound: Sound) -> &'static str {
    SYMBOLS[usize::from(sound)]
}

pub struct Lexicon {
    /// The ways to say each of the words asked for.
    pub words: HashMap<String, Vec<Vec<Sound>>>,
    /// The sounds of the French words, but the rare ones, on end, and where each
    /// word ends.
    french: (Vec<Sound>, Vec<usize>),
    /// By [`pair`] of phones, for those the graph has.
    scores: Vec<Option<Scores>>,
    /// How unlikely each phone is after another, by [`pair`].
    costs: Vec<f32>,
}

/// Where a sound is in its word: the first, the last, inside, or alone.
pub fn placed(sounds: &[Sound]) -> impl Iterator<Item = Phone> {
    let last = sounds.len() - 1;
    sounds.iter().enumerate().map(move |(i, sound)| {
        let place = match i {
            0 if last == 0 => 3,
            0 => 0,
            _ if i == last => 1,
            _ => 2,
        };
        NO_SOUND + 1 + 4 * sound + place
    })
}

pub fn sound(phone: Phone) -> Option<Sound> {
    Some(phone.checked_sub(NO_SOUND + 1)? / 4)
}

pub fn starts_word(phone: Phone) -> bool {
    phone <= NO_SOUND || matches!((phone - NO_SOUND - 1) % 4, 0 | 3)
}

pub fn ends_word(phone: Phone) -> bool {
    phone <= NO_SOUND || matches!((phone - NO_SOUND - 1) % 4, 1 | 3)
}

fn pair(last: Phone, phone: Phone) -> usize {
    usize::from(last) * (PHONES + 1) + usize::from(phone)
}

/// The sound of each that tells two words apart, when it is only one, or one more.
fn one_apart(a: &[Sound], b: &[Sound]) -> Option<(Option<Sound>, Option<Sound>)> {
    if a.len().abs_diff(b.len()) > 1 {
        return None;
    }
    let same = a.iter().zip(b).take_while(|(a, b)| a == b).count();
    match (&a[same..], &b[same..]) {
        ([x, a @ ..], [y, b @ ..]) if a == b => Some((Some(*x), Some(*y))),
        ([x, a @ ..], b) if a == b => Some((Some(*x), None)),
        (a, [y, b @ ..]) if a == b => Some((None, Some(*y))),
        _ => None,
    }
}

/// Whether this difference between two words is easily not heard, or not made.
pub fn is_slight((a, b): (Option<Sound>, Option<Sound>)) -> bool {
    match (a.map(symbol), b.map(symbol)) {
        (Some(a), Some(b)) => ALIKE
            .iter()
            .any(|alike| alike.contains(&a) && alike.contains(&b)),
        (a, b) => a.or(b) == Some("ə"),
    }
}

/// The model's graph: its arcs, from each state.
struct Graph {
    arcs: Vec<Step>,
    states: Vec<std::ops::Range<usize>>,
    start: usize,
}

struct Step {
    /// The phone it starts, and its scores; None for a step without sound.
    phone: Option<(Phone, Scores)>,
    word: usize,
    to: usize,
}

/// From the network's file, `final.mdl`.
pub fn parts(model: &[u8]) -> Read<Parts> {
    let model = &mut Reader::new(model);
    model.seek("<Tuples>")?;
    let short = |x: usize| u16::try_from(x).map_err(|e| format!("the model's graph: {e}"));
    (0..model.sized()?)
        .map(|_| {
            let (phone, _state) = (model.sized()?, model.sized()?);
            let scores = (short(model.sized()?)?, short(model.sized()?)?);
            let phone = Phone::try_from(phone)
                .ok()
                .filter(|&p| usize::from(p) <= PHONES);
            Ok((phone.ok_or("the model has other phones")?, scores))
        })
        .collect()
}

impl Graph {
    fn read(parts: &Parts, graph: &[u8]) -> Read<Self> {
        let graph = &mut Reader::new(graph);
        // A lookahead FST, around a constant one.
        graph.fst_header()?;
        graph.size()?;
        let header = graph.fst_header()?;
        let states = (0..header.states)
            .map(|_| {
                let _weight = graph.size()?;
                let (first, count) = (graph.size()?, graph.size()?);
                graph.long()?;
                Ok(first..first + count)
            })
            .collect::<Read<_>>()?;
        let mut arcs = Vec::with_capacity(header.arcs);
        // Loops on a phone are left out: the last arc of a state, or so.
        for _ in 0..header.arcs {
            let (part, word) = (graph.size()?, graph.size()?);
            let (_weight, to) = (graph.size()?, graph.size()?);
            // Two parts for each phone: the odd ones stay on it.
            let known = part > 0 && part <= 2 * parts.len();
            let stays = known && part % 2 == 1;
            let phone = known.then(|| parts[(part - 1) / 2]);
            arcs.push(Step {
                phone,
                word: if stays { usize::MAX } else { word },
                to,
            });
        }
        Ok(Self {
            arcs,
            states,
            start: header.start,
        })
    }

    fn from(&self, state: usize) -> impl Iterator<Item = &Step> {
        let arcs = self
            .states
            .get(state)
            .cloned()
            .and_then(|range| self.arcs.get(range));
        arcs.unwrap_or_default()
            .iter()
            .filter(|arc| arc.word != usize::MAX)
    }

    /// Calls `each` with every word's number and phones.
    fn words(&self, mut each: impl FnMut(usize, &[Phone])) {
        let mut phones: Vec<Phone> = vec![];
        let mut paths = vec![(self.start, 0, 0, None)];
        while let Some((state, length, word, phone)) = paths.pop() {
            phones.truncate(length);
            phones.extend(phone);
            for arc in self.from(state) {
                let ((word, 0) | (0, word)) = (word, arc.word) else {
                    continue;
                };
                let ended = phones.last().is_some_and(|&last| ends_word(last));
                match arc.phone {
                    // A silence may come first.
                    Some(_) if ended && phones != [SILENCE] => continue,
                    None if arc.to == state => continue,
                    _ => {}
                }
                let phone = arc.phone.map(|(phone, _)| phone);
                let last = phone.or(phones.last().copied());
                if word != 0 && last.is_some_and(ends_word) {
                    let length = phones.len();
                    phones.extend(phone);
                    if phones[0] > NO_SOUND {
                        each(word, &phones);
                    }
                    phones.truncate(length);
                } else {
                    paths.push((arc.to, phones.len(), word, phone));
                }
            }
        }
    }

    /// The scores of each phone after another.
    fn scores(&self) -> Vec<Option<Scores>> {
        let mut scores = vec![None; (PHONES + 1) * (PHONES + 1)];
        let mut seen = vec![[0_u64; PHONES / 64 + 1]; self.states.len()];
        let mut paths = vec![(self.start, 0)];
        while let Some((state, last)) = paths.pop() {
            for arc in self.from(state) {
                let phone = arc.phone.map_or(last, |(phone, found)| {
                    scores[pair(last, phone)] = Some(found);
                    phone
                });
                let (word, bit) = (usize::from(phone / 64), 1 << (phone % 64));
                if let Some(seen) = seen.get_mut(arc.to)
                    && seen[word] & bit == 0
                {
                    seen[word] |= bit;
                    paths.push((arc.to, phone));
                }
            }
        }
        scores
    }
}

impl Lexicon {
    /// From the model's directory, with only the pronunciations of `words`.
    pub fn read(dir: &Path, parts: &Parts, words: &[&str]) -> Read<Self> {
        // One file after the other: they are large.
        let (asked, unlikeliness) = {
            let grammar = files::read_bytes(&dir.join("graph/Gr.fst"))?;
            let grammar = &mut Reader::new(&grammar);
            grammar.fst_header()?;
            let asked: HashMap<usize, &str> = (grammar.symbols()?.into_iter())
                .filter_map(|(word, number)| {
                    Some((number, *words.iter().find(|&&asked| asked == word)?))
                })
                .collect();
            let _same = grammar.symbols()?;
            (asked, grammar.unlikeliness()?)
        };
        let graph = Graph::read(parts, &files::read_bytes(&dir.join("graph/HCLr.fst"))?)?;
        let mut found = HashMap::<String, Vec<Vec<Sound>>>::new();
        let (mut french, mut ends) = (vec![], vec![]);
        // Added to each count, for no pair to be impossible.
        let mut pairs = vec![0.5_f32; (PHONES + 1) * (PHONES + 1)];
        graph.words(|number, phones| {
            pairs[pair(0, phones[0])] += 1.0;
            for near in phones.windows(2) {
                pairs[pair(near[0], near[1])] += 1.0;
            }
            let sounds = phones.iter().filter_map(|&phone| sound(phone));
            if unlikeliness.get(number).is_some_and(|&cost| cost < RARE) {
                french.extend(sounds.clone());
                ends.push(french.len());
            }
            if let Some(&word) = asked.get(&number) {
                let sounds: Vec<Sound> = sounds.collect();
                let ways = found.entry(word.to_owned()).or_default();
                if !ways.contains(&sounds) {
                    ways.push(sounds);
                }
            }
        });
        Ok(Self {
            words: found,
            french: (french, ends),
            scores: graph.scores(),
            costs: costs(&pairs),
        })
    }

    /// The French words one sound away from a word said in one of these `ways`: what
    /// the user may have said instead of it. Not the rare ones, which would only stop
    /// commands: "classed" for "claude". None for a word too short to be told
    /// from so many: "j", "la".
    pub fn neighbours(&self, ways: &[Vec<Sound>]) -> Vec<Vec<Sound>> {
        if ways.iter().any(|way| way.len() < 3) {
            return vec![];
        }
        let (sounds, ends) = &self.french;
        let starts = std::iter::once(&0).chain(ends);
        let mut found: Vec<Vec<Sound>> = (starts.zip(ends))
            .map(|(&start, &end)| &sounds[start..end])
            .filter(|&word| {
                let mut near = (ways.iter())
                    .filter_map(|way| one_apart(way, word))
                    .peekable();
                near.peek().is_some() && !near.any(is_slight)
            })
            .map(<[Sound]>::to_vec)
            .filter(|word| !ways.contains(word))
            .collect();
        found.sort_unstable();
        found.dedup();
        found
    }

    /// How unlikely `phone` is after `last`: the opposite of a logarithm.
    pub fn cost(&self, last: Phone, phone: Phone) -> f32 {
        self.costs[pair(last, phone)]
    }

    /// Those of `phone` after `last`: at another place in a word, if the graph
    /// doesn't have them there.
    pub fn scores(&self, last: Phone, phone: Phone) -> Option<Scores> {
        let anywhere = |phone: Phone| {
            let any = sound(phone).map(|sound| NO_SOUND + 1 + 4 * sound);
            std::iter::once(phone).chain(any.into_iter().flat_map(|first| first..first + 4))
        };
        (anywhere(phone))
            .flat_map(|phone| anywhere(last).map(move |last| (last, phone)))
            .chain(phones().map(|last| (last, phone)))
            .find_map(|(last, phone)| self.scores[pair(last, phone)])
    }

    /// Each pair of phones the graph has, that any speech may be made of.
    pub fn pairs(&self) -> impl Iterator<Item = (Phone, Phone, Scores)> {
        // Some silences and noises are the same.
        let one_of_each = |phone: &Phone| !(SILENCE + 1..NOISE).contains(phone);
        phones()
            .filter(one_of_each)
            .flat_map(move |last| phones().filter(one_of_each).map(move |phone| (last, phone)))
            .filter_map(|(last, phone)| Some((last, phone, self.scores[pair(last, phone)]?)))
    }
}

/// From how many times each phone follows another in the words.
fn costs(pairs: &[f32]) -> Vec<f32> {
    let mut costs = vec![f32::INFINITY; pairs.len()];
    let starts: f32 = (phones().filter(|&p| p > NO_SOUND && starts_word(p)))
        .map(|p| pairs[pair(0, p)])
        .sum();
    for last in phones() {
        let nexts = || phones().filter(|&p| p > NO_SOUND && !starts_word(p));
        let sum: f32 = nexts().map(|p| pairs[pair(last, p)]).sum();
        for phone in phones() {
            let likely = if !ends_word(last) {
                pairs[pair(last, phone)] / sum
            } else if phone == SILENCE {
                SILENCES
            } else if phone <= NO_SOUND {
                NOISES
            } else {
                WORDS * pairs[pair(0, phone)] / starts
            };
            costs[pair(last, phone)] = -likely.ln();
        }
    }
    costs
}
