use super::lexicon::Sound;
use crate::config::Language;
use crate::download::Download;

pub struct Traits {
    pub language: Language,
    pub model: Download,
    /// In IPA, in the model's order. Some stand for two it doesn't tell apart.
    sounds: &'static [&'static str],
    synonyms: &'static [(&'static str, &'static str)],
    alike: &'static [&'static [&'static str]],
    often_dropped: Option<&'static str>,
}

const VOSK: &str = "https://alphacephei.com/vosk/models";

static FRENCH: Traits = Traits {
    language: Language::French,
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
    synonyms: &[
        ("ɲ", "ɔ̃"),
        ("r", "ʁ"),
        ("ɡ", "g"),
        ("ʀ", "ʁ"),
        ("ɑ", "a"),
        ("h", ""),
        ("ː", ""),
    ],
    alike: &[&["o", "ɔ"], &["e", "ɛ"], &["ø", "œ", "ə"], &["ɛ̃", "œ̃"]],
    often_dropped: Some("ə"),
};

static ENGLISH: Traits = Traits {
    language: Language::English,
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
        ("ɡ", "g"),
        ("t͡ʃ", "tʃ"),
        ("d͡ʒ", "dʒ"),
        ("ʧ", "tʃ"),
        ("ʤ", "dʒ"),
        ("ː", ""),
        ("ˈ", ""),
        ("ˌ", ""),
    ],
    alike: &[],
    often_dropped: None,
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

    pub fn read_ipa(&self, ipa: &str) -> Option<Vec<Sound>> {
        let mut sounds = vec![];
        let mut rest = ipa;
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
