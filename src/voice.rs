//! Whose voice: once voicy has learnt the user's, it obeys no other one.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::audio::Source;
use crate::config::Config;
use crate::sys;
use crate::vosk::{Decision, Vosk};

/// The least similarity, from -1 to 1, to a voice learnt, of a voice obeyed.
pub const MIN_SIMILARITY: f32 = 0.3;

/// The voice learnt on one microphone: it differs from one to the other.
#[derive(Clone, Serialize, Deserialize)]
struct Learnt {
    /// Its `PipeWire` source's name.
    microphone: String,
    /// Of length 1.
    print: Vec<f32>,
}

/// Whose voice it was.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Voice {
    /// None was learnt, or it doesn't matter.
    Unchecked,
    /// Too little speech to tell.
    Unknown,
    /// How near it was to the nearest one learnt, from -1 to 1.
    Near(f32),
}

impl Voice {
    pub fn obeyed(self) -> bool {
        match self {
            Self::Unchecked => true,
            Self::Unknown => false,
            Self::Near(similarity) => similarity >= MIN_SIMILARITY,
        }
    }
}

/// The user's voices, as learnt.
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Voices(Vec<Learnt>);

impl Voices {
    fn file() -> PathBuf {
        sys::xdg_dir("XDG_DATA_HOME", ".local/share").join("voicy/voices.json")
    }

    /// None learnt, if none was.
    pub fn load() -> Result<Self, String> {
        let path = Self::file();
        match std::fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text).map_err(|e| {
                sys::at(&path)(format!("{e}: delete it, then run `voicy learn` again"))
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(sys::at(&path)(e)),
        }
    }

    /// Those `config` has voicy obey; none for any voice.
    pub fn to_obey(config: &Config) -> Result<Self, String> {
        if config.listen.only_my_voice {
            Self::load()
        } else {
            Ok(Self::default())
        }
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Whether the user's voice on `microphone` is learnt.
    pub fn on(&self, microphone: &Source) -> bool {
        self.0
            .iter()
            .any(|learnt| learnt.microphone == microphone.name)
    }

    /// The voice in `prints`, heard on `microphone`, replaces the one learnt
    /// there before; saved.
    pub fn learn(&mut self, microphone: &Source, prints: &[Vec<f32>]) -> Result<(), String> {
        let sum = prints
            .iter()
            .map(|print| unit(print))
            .reduce(|sum, print| sum.iter().zip(print).map(|(a, b)| a + b).collect())
            .ok_or("no voice heard")?;
        self.0.retain(|learnt| learnt.microphone != microphone.name);
        self.0.push(Learnt {
            microphone: microphone.name.clone(),
            print: unit(&sum),
        });
        let text = serde_json::to_string(self).map_err(|e| e.to_string())?;
        sys::write(&Self::file(), &text)
    }

    /// The voice of each of `speeches`, unsaved.
    #[cfg(test)]
    pub fn of(vosk: &mut Vosk, speeches: &[Vec<i16>]) -> Self {
        let learnt = |samples: &Vec<i16>| Learnt {
            microphone: String::new(),
            print: unit(&print(vosk, samples).unwrap()),
        };
        Self(speeches.iter().map(learnt).collect())
    }

    /// The voice in `decision`, which `vosk` made on `samples`.
    pub fn whose(&self, decision: &Decision, samples: &[i16], vosk: &mut Vosk) -> Voice {
        match &decision.print {
            None if !self.is_empty() => self.near(vosk.print_repeated(samples).as_deref()),
            print => self.near(print.as_deref()),
        }
    }

    /// The voice of this print, if any.
    pub fn near(&self, print: Option<&[f32]>) -> Voice {
        match print {
            _ if self.is_empty() => Voice::Unchecked,
            Some(print) => Voice::Near(self.similarity(print)),
            None => Voice::Unknown,
        }
    }

    /// How near `print` is to the nearest voice learnt.
    pub fn similarity(&self, print: &[f32]) -> f32 {
        let print = unit(print);
        self.0
            .iter()
            .map(|learnt| learnt.print.iter().zip(&print).map(|(a, b)| a * b).sum())
            .fold(-1.0, f32::max)
    }
}

/// The print of the voice in `samples`, if `vosk`, which prints voices, heard
/// words in them.
pub fn print(vosk: &mut Vosk, samples: &[i16]) -> Option<Vec<f32>> {
    let print = vosk.decide(samples).print;
    print.or_else(|| vosk.print_repeated(samples))
}

/// `v` of length 1, unless null.
fn unit(v: &[f32]) -> Vec<f32> {
    let length = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if length == 0.0 {
        return v.to_vec();
    }
    v.iter().map(|x| x / length).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_voice_near_enough_is_obeyed() {
        assert!(Voice::Unchecked.obeyed());
        assert!(!Voice::Unknown.obeyed());
        assert!(Voice::Near(1.0).obeyed());
        assert!(Voice::Near(MIN_SIMILARITY).obeyed());
        assert!(!Voice::Near(MIN_SIMILARITY - 0.01).obeyed());
    }

    /// Learning again takes the user minutes: a new version must not ask for it.
    #[test]
    fn voices_learnt_by_older_versions_still_load() {
        for json in [
            r#"[{"microphone": "a", "print": [1.0, 0.0]}]"#,
            r#"[{"microphone": "a", "description": "A", "print": [1.0, 0.0]}]"#,
        ] {
            let voices: Voices = serde_json::from_str(json).unwrap();
            assert_eq!(voices.len(), 1);
        }
    }

    #[test]
    fn any_voice_is_obeyed_if_the_config_says_so() {
        let mut config = crate::replay::recordings_config();
        config.listen.only_my_voice = false;
        assert!(Voices::to_obey(&config).unwrap().is_empty());
    }

    #[test]
    fn the_nearest_voice_counts_on_any_microphone() {
        let voices = Voices(vec![
            Learnt {
                microphone: "a".into(),
                print: vec![1.0, 0.0],
            },
            Learnt {
                microphone: "b".into(),
                print: vec![0.0, 1.0],
            },
        ]);
        let microphone = |name: &str| Source {
            name: name.into(),
            description: String::new(),
        };
        assert!(voices.on(&microphone("b")));
        assert!(!voices.on(&microphone("c")));
        assert!((voices.similarity(&[0.0, 3.0]) - 1.0).abs() < 1e-6);
        assert!((voices.similarity(&[-1.0, 0.0]) - 0.0).abs() < 1e-6);
        assert!((voices.similarity(&[1.0, 1.0]) - 0.5_f32.sqrt()).abs() < 1e-6);
    }
}
