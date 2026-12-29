//! What Vosk's graph knows of a language. It is an FST from the parts of phones to words:
//! its lexicon is each path from its start to the end of a word.

use std::collections::HashMap;
use std::ops::{Index, IndexMut, RangeInclusive};
use std::path::Path;

use super::kaldi::{Read, Reader};
use super::language::{Traits, Ways};
use crate::sys::files;

/// Whatever its place in a word: its rank in the model.
pub type Sound = u8;

/// A sound at its place in a word, or silence or noise, from 1. 0 for none.
pub type Phone = u8;
pub const SILENCE: Phone = 1;
const NOISE: Phone = 10;
const LAST_NO_SOUND: Phone = 10;

/// In nats: a word in a million. Rarer ones are never said.
const RARE_WORD_COST: f32 = 14.0;

/// After a word.
const SILENCE_PROBABILITY: f32 = 0.2;
const NOISE_PROBABILITY: f32 = 0.02;
const WORD_PROBABILITY: f32 = 0.78;

/// Of a phone's first frame, and of its next ones.
pub type Scores = (u16, u16);
pub type Parts = Vec<(Phone, Scores)>;

/// By phone, then by the one after it.
struct Pairs<T> {
    values: Vec<T>,
    last_phone: Phone,
}

pub struct Lexicon {
    language: &'static Traits,
    words: HashMap<String, Ways>,
    /// On end, without the rare ones, and where each word ends.
    usual: (Vec<Sound>, Vec<usize>),
    /// None if the graph lacks the pair.
    scores: Pairs<Option<Scores>>,
    /// In nats.
    costs: Pairs<f32>,
}

pub fn placed(sounds: &[Sound]) -> impl Iterator<Item = Phone> {
    let last = sounds.len() - 1;
    sounds.iter().enumerate().map(move |(i, sound)| {
        let place = match i {
            0 if last == 0 => 3,
            0 => 0,
            _ if i == last => 1,
            _ => 2,
        };
        LAST_NO_SOUND + 1 + 4 * sound + place
    })
}

pub fn sound(phone: Phone) -> Option<Sound> {
    Some(phone.checked_sub(LAST_NO_SOUND + 1)? / 4)
}

pub fn starts_word(phone: Phone) -> bool {
    phone <= LAST_NO_SOUND || matches!((phone - LAST_NO_SOUND - 1) % 4, 0 | 3)
}

pub fn ends_word(phone: Phone) -> bool {
    phone <= LAST_NO_SOUND || matches!((phone - LAST_NO_SOUND - 1) % 4, 1 | 3)
}

impl<T: Clone> Pairs<T> {
    fn new(value: T, last_phone: Phone) -> Self {
        let phones = usize::from(last_phone) + 1;
        Self {
            values: vec![value; phones * phones],
            last_phone,
        }
    }

    fn phones(&self) -> RangeInclusive<Phone> {
        0..=self.last_phone
    }
}

impl<T> Pairs<T> {
    fn at(&self, (last, phone): (Phone, Phone)) -> usize {
        usize::from(last) * (usize::from(self.last_phone) + 1) + usize::from(phone)
    }
}

impl<T> Index<(Phone, Phone)> for Pairs<T> {
    type Output = T;

    fn index(&self, pair: (Phone, Phone)) -> &T {
        &self.values[self.at(pair)]
    }
}

impl<T> IndexMut<(Phone, Phone)> for Pairs<T> {
    fn index_mut(&mut self, pair: (Phone, Phone)) -> &mut T {
        let at = self.at(pair);
        &mut self.values[at]
    }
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

struct Graph {
    arcs: Vec<Step>,
    states: Vec<std::ops::Range<usize>>,
    start: usize,
}

struct Step {
    phone: Option<(Phone, Scores)>,
    word: usize,
    to: usize,
}

pub fn parts(model: &[u8], language: &Traits) -> Read<Parts> {
    let model = &mut Reader::new(model);
    model.seek("<Tuples>")?;
    let short = |x: usize| u16::try_from(x).map_err(|e| format!("the model's graph: {e}"));
    let parts = (0..model.sized()?)
        .map(|_| {
            let (phone, _state) = (model.sized()?, model.sized()?);
            let scores = (short(model.sized()?)?, short(model.sized()?)?);
            let phone = Phone::try_from(phone).map_err(|e| format!("the model's phones: {e}"));
            Ok((phone?, scores))
        })
        .collect::<Read<Parts>>()?;
    let sounds = sound(last_phone(&parts)).map_or(0, |last| usize::from(last) + 1);
    if sounds != language.sound_count() {
        return Err("the model has other sounds than its language".into());
    }
    Ok(parts)
}

fn last_phone(parts: &Parts) -> Phone {
    parts.iter().map(|&(phone, _)| phone).max().unwrap_or(0)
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
                    if phones[0] > LAST_NO_SOUND {
                        each(word, &phones);
                    }
                    phones.truncate(length);
                } else {
                    paths.push((arc.to, phones.len(), word, phone));
                }
            }
        }
    }

    fn scores(&self, last_phone: Phone) -> Pairs<Option<Scores>> {
        let mut scores = Pairs::new(None, last_phone);
        let mut seen = vec![[0_u64; Phone::MAX as usize / 64 + 1]; self.states.len()];
        let mut paths = vec![(self.start, 0)];
        while let Some((state, last)) = paths.pop() {
            for arc in self.from(state) {
                let phone = arc.phone.map_or(last, |(phone, found)| {
                    scores[(last, phone)] = Some(found);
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
    pub fn read(
        dir: &Path,
        language: &'static Traits,
        parts: &Parts,
        words: &[&str],
    ) -> Read<Self> {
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
        let mut found = HashMap::<String, Ways>::new();
        let (mut usual, mut ends) = (vec![], vec![]);
        // Added to each count, for no pair to be impossible.
        let last_phone = last_phone(parts);
        let mut pairs = Pairs::new(0.5_f32, last_phone);
        graph.words(|number, phones| {
            pairs[(0, phones[0])] += 1.0;
            for near in phones.windows(2) {
                pairs[(near[0], near[1])] += 1.0;
            }
            let sounds = phones.iter().filter_map(|&phone| sound(phone));
            if unlikeliness
                .get(number)
                .is_some_and(|&cost| cost < RARE_WORD_COST)
            {
                usual.extend(sounds.clone());
                ends.push(usual.len());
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
            language,
            words: found,
            usual: (usual, ends),
            scores: graph.scores(last_phone),
            costs: costs(&pairs),
        })
    }

    /// Empty if it can't be read.
    pub fn ways(&self, word: &str) -> Ways {
        self.language.ways(word, self.words.get(word))
    }

    /// One sound away from a word said in one of these `ways`. Not the rare ones, which
    /// would only stop commands: "classed" for "claude". None for a word too short to
    /// be told from so many: "j", "la".
    pub fn neighbours(&self, ways: &[Vec<Sound>]) -> Vec<Vec<Sound>> {
        if ways.iter().any(|way| way.len() < 3) {
            return vec![];
        }
        let (sounds, ends) = &self.usual;
        let starts = std::iter::once(&0).chain(ends);
        let mut found: Vec<Vec<Sound>> = (starts.zip(ends))
            .map(|(&start, &end)| &sounds[start..end])
            .filter(|&word| {
                let mut near = (ways.iter())
                    .filter_map(|way| one_apart(way, word))
                    .peekable();
                near.peek().is_some() && !near.any(|sound| self.language.is_slight(sound))
            })
            .map(<[Sound]>::to_vec)
            .filter(|word| !ways.contains(word))
            .collect();
        found.sort_unstable();
        found.dedup();
        found
    }

    pub fn phones(&self) -> RangeInclusive<Phone> {
        self.scores.phones()
    }

    pub fn cost(&self, last: Phone, phone: Phone) -> f32 {
        self.costs[(last, phone)]
    }

    /// At another place in a word, if the graph doesn't have them there.
    pub fn scores(&self, last: Phone, phone: Phone) -> Option<Scores> {
        let anywhere = |phone: Phone| {
            let any = sound(phone).map(|sound| LAST_NO_SOUND + 1 + 4 * sound);
            std::iter::once(phone).chain(any.into_iter().flat_map(|first| first..first + 4))
        };
        (anywhere(phone))
            .flat_map(|phone| anywhere(last).map(move |last| (last, phone)))
            .chain(self.phones().map(|last| (last, phone)))
            .find_map(|pair| self.scores[pair])
    }

    pub fn pairs(&self) -> impl Iterator<Item = (Phone, Phone, Scores)> {
        // Some silences and noises are the same.
        let one_of_each = |phone: &Phone| !(SILENCE + 1..NOISE).contains(phone);
        (self.phones().filter(one_of_each))
            .flat_map(move |last| {
                (self.phones().filter(one_of_each)).map(move |phone| (last, phone))
            })
            .filter_map(|(last, phone)| Some((last, phone, self.scores[(last, phone)]?)))
    }
}

fn costs(pairs: &Pairs<f32>) -> Pairs<f32> {
    let phones = || pairs.phones();
    let mut costs = Pairs::new(f32::INFINITY, pairs.last_phone);
    let starts: f32 = (phones().filter(|&p| p > LAST_NO_SOUND && starts_word(p)))
        .map(|p| pairs[(0, p)])
        .sum();
    for last in phones() {
        let nexts = || phones().filter(|&p| p > LAST_NO_SOUND && !starts_word(p));
        let sum: f32 = nexts().map(|p| pairs[(last, p)]).sum();
        for phone in phones() {
            let likely = if !ends_word(last) {
                pairs[(last, phone)] / sum
            } else if phone == SILENCE {
                SILENCE_PROBABILITY
            } else if phone <= LAST_NO_SOUND {
                NOISE_PROBABILITY
            } else {
                WORD_PROBABILITY * pairs[(0, phone)] / starts
            };
            costs[(last, phone)] = -likely.ln();
        }
    }
    costs
}
