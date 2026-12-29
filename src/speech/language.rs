use super::lexicon::Sound;
use super::spelling;
use crate::config::Language;
use crate::download::Download;

pub type Ways = Vec<Vec<Sound>>;

pub struct Traits {
    pub model: Download,
    /// In IPA, in the model's order. Some stand for two it doesn't tell apart.
    sounds: &'static [&'static str],
    synonyms: &'static [(&'static str, &'static str)],
    alike: &'static [&'static [&'static str]],
    often_dropped: Option<&'static str>,
    spelling: Option<Spelling>,
}

struct Spelling {
    ways: fn(&str, Option<&Ways>) -> Ways,
    letters: fn(&[Sound]) -> String,
}

const VOSK: &str = "https://alphacephei.com/vosk/models";

pub static FRENCH: Traits = Traits {
    model: Download {
        name: "vosk-model-small-fr-0.22",
        extension: "zip",
        site: VOSK,
        sha256: "cabf6180e177eb9b3a9a9d43a437bd5e549f3a7d09525e5d69a3fed787be12ad",
    },
    sounds: &[
        "u", "i", "œ̃", "t", "ɔ̃", "x", "z", "f", "p", "ɛ̃", "ø", "ɔ", "j", "a", "k", "l", "d", "b",
        "w", "g", "œ", "ʒ", "ʃ", "ə", "v", "ŋ", "s", "n", "ʁ", "ɑ̃", "ɛ", "y", "ɥ", "e", "m", "o",
    ],
    synonyms: &[("ɲ", "ɔ̃"), ("r", "ʁ"), ("ʀ", "ʁ"), ("ɑ", "a"), ("h", "")],
    alike: &[&["o", "ɔ"], &["e", "ɛ"], &["ø", "œ", "ə"], &["ɛ̃", "œ̃"]],
    often_dropped: Some("ə"),
    spelling: Some(Spelling {
        ways: spelling::ways,
        letters: spelling::letters,
    }),
};

static ENGLISH: Traits = Traits {
    model: Download {
        name: "vosk-model-small-en-us-0.15",
        extension: "zip",
        site: VOSK,
        sha256: "30f26242c4eb449f948e42cb302dd7a686cb29a3423a8367f99ff41780942498",
    },
    sounds: &[
        "ɑ", "æ", "ʌ", "ɔ", "aʊ", "aɪ", "b", "tʃ", "d", "ð", "ɛ", "ɝ", "eɪ", "f", "g", "h", "ɪ",
        "i", "dʒ", "k", "l", "m", "n", "ŋ", "oʊ", "ɔɪ", "p", "ɹ", "s", "ʃ", "t", "θ", "ʊ", "u",
        "v", "w", "j", "z", "ʒ",
    ],
    synonyms: &[
        ("əʊ", "oʊ"),
        ("ə", "ʌ"),
        ("ɚ", "ɝ"),
        ("ɜ", "ɝ"),
        ("ɒ", "ɑ"),
        ("e", "ɛ"),
        ("a", "æ"),
        ("o", "oʊ"),
        ("r", "ɹ"),
        ("ʧ", "tʃ"),
        ("ʤ", "dʒ"),
    ],
    alike: &[],
    often_dropped: None,
    spelling: None,
};

pub fn traits(language: Language) -> &'static Traits {
    match language {
        Language::French => &FRENCH,
        Language::English => &ENGLISH,
    }
}

impl Traits {
    pub fn sound_count(&self) -> usize {
        self.sounds.len()
    }

    pub fn symbol(&self, sound: Sound) -> &'static str {
        self.sounds[usize::from(sound)]
    }

    pub fn ipa(&self, way: &[Sound]) -> String {
        way.iter().map(|&sound| self.symbol(sound)).collect()
    }

    /// Empty if it can't be read.
    pub fn ways(&self, word: &str, known: Option<&Ways>) -> Ways {
        let ipa = (word.strip_prefix('/')).and_then(|word| word.strip_suffix('/'));
        match (ipa, &self.spelling) {
            (Some(ipa), _) => self.read_ipa(ipa).into_iter().collect(),
            (None, Some(spelling)) => (spelling.ways)(word, known),
            (None, None) => known.cloned().unwrap_or_default(),
        }
    }

    pub fn written(&self, way: &[Sound]) -> String {
        match &self.spelling {
            Some(spelling) => (spelling.letters)(way),
            None => self.ipa(way),
        }
    }

    pub fn read_ipa(&self, ipa: &str) -> Option<Vec<Sound>> {
        // Lengths, stresses and ties: the models tell none apart.
        let ipa = ipa
            .replace(['ː', 'ˈ', 'ˌ', '\u{361}'], "")
            .replace('ɡ', "g");
        let mut sounds = vec![];
        let mut rest = &ipa[..];
        while !rest.is_empty() {
            // The longest: an "ɔ̃" starts with an "ɔ".
            let (symbol, same) = (self.sounds.iter().map(|symbol| (*symbol, *symbol)))
                .chain(self.synonyms.iter().copied())
                .filter(|(symbol, _)| rest.starts_with(symbol))
                .max_by_key(|(symbol, _)| symbol.len())?;
            let sound = (0..).zip(self.sounds).find(|(_, symbol)| **symbol == same);
            sounds.extend(sound.map(|(sound, _)| sound));
            rest = &rest[symbol.len()..];
        }
        (!sounds.is_empty()).then_some(sounds)
    }

    pub fn is_slight(&self, (a, b): (Option<Sound>, Option<Sound>)) -> bool {
        match (a.map(|a| self.symbol(a)), b.map(|b| self.symbol(b))) {
            (Some(a), Some(b)) => {
                (self.alike.iter()).any(|alike| alike.contains(&a) && alike.contains(&b))
            }
            (a, b) => a.or(b) == self.often_dropped,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_language_only_names_its_own_sounds() {
        for language in [&FRENCH, &ENGLISH] {
            let same = language.synonyms.iter().map(|(_, same)| same);
            let named = (same.filter(|same| !same.is_empty()))
                .chain(language.alike.iter().copied().flatten())
                .chain(&language.often_dropped);
            for symbol in named {
                assert!(language.sounds.contains(symbol), "{symbol}");
            }
        }
    }

    #[test]
    fn ipa_may_come_from_a_dictionary() {
        let read = |language: &Traits, ipa| language.read_ipa(ipa).map(|way| language.ipa(&way));
        assert_eq!(read(&ENGLISH, "ˈt͡ʃætˌbɒt").unwrap(), "tʃætbɑt");
        assert_eq!(read(&ENGLISH, "fəʊn").unwrap(), "foʊn");
        assert_eq!(read(&ENGLISH, "fɔ̃"), None);
        assert_eq!(read(&FRENCH, "ˈt͡ʃaːt").unwrap(), "tʃat");
    }

    #[test]
    fn an_unknown_english_word_is_not_guessed() {
        let guesses = |language: &Traits| language.ways("konsole", None).len();
        assert_eq!(guesses(&ENGLISH), 0);
        assert!(guesses(&FRENCH) > 0);
    }
}
