//! Whose voice: once voicy has learnt the user's, it obeys no other one.
//!
//! A network makes a print of each voice, near for the same one. Prints never leave
//! this module, which alone says whether one is near enough.

mod image;
mod network;

use std::path::PathBuf;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::math::{add, dot};
use crate::sound::microphone::Source;
use crate::sys::files;
use network::Network;

/// The least similarity, from -1 to 1, to a voice learnt, of a voice obeyed.
pub const MIN_SIMILARITY: f32 = 0.43;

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

/// The voice learnt on one microphone: it differs from one to the other.
#[derive(Clone, Serialize, Deserialize)]
struct Learnt {
    /// Its `PipeWire` source's name.
    microphone: String,
    /// Of length 1.
    print: Vec<f32>,
}

impl Learnt {
    /// The voice of all these prints. None without any.
    fn of(microphone: &str, prints: &[Vec<f32>]) -> Option<Self> {
        let (first, others) = prints.split_first()?;
        let mut sum = first.clone();
        for print in others {
            add(&mut sum, 1.0, print);
        }
        Some(Self {
            microphone: microphone.into(),
            print: unit(&sum),
        })
    }
}

/// The voices obeyed: any one, by default.
#[derive(Clone, Default)]
pub struct Voices {
    learnt: Vec<Learnt>,
    /// The one learnt on the microphone in use, the only one that counts: with those
    /// of the others, twice as many strangers are near one.
    here: Option<usize>,
    /// Loaded once there is a voice to tell.
    network: Option<Arc<Network>>,
}

/// Which voices are obeyed on a microphone.
#[derive(Debug, PartialEq)]
pub enum Obeyed {
    Any,
    /// The one learnt there.
    Here,
    /// Those learnt on other microphones.
    Elsewhere,
}

impl Voices {
    /// Another name than before 1.11, whose prints can't be compared: they were made
    /// by another network, which older versions still use.
    fn file() -> PathBuf {
        Self::dir().join("voiceprints.json")
    }

    fn older_file() -> PathBuf {
        Self::dir().join("voices.json")
    }

    fn dir() -> PathBuf {
        files::xdg_dir("XDG_DATA_HOME", ".local/share").join("voicy")
    }

    /// Those the user had voicy learn; any if none. An error if they can't be told
    /// from others: only an older version learnt some, say.
    pub fn load() -> Result<Self, String> {
        let learnt = Self::saved()?;
        if learnt.is_empty() {
            if Self::older_file().exists() {
                return Err(
                    "your voice was learnt by an older version. Run `voicy learn` again".into(),
                );
            }
            return Ok(Self::default());
        }
        Self::telling(learnt)
    }

    /// The same, ready to [`Self::learn`] one more, whatever older versions learnt.
    pub fn to_learn() -> Result<Self, String> {
        Self::telling(Self::saved()?)
    }

    fn telling(learnt: Vec<Learnt>) -> Result<Self, String> {
        Ok(Self {
            learnt,
            here: None,
            network: Some(Arc::new(Network::load()?)),
        })
    }

    fn saved() -> Result<Vec<Learnt>, String> {
        let path = Self::file();
        match std::fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text).map_err(|e| {
                files::at(&path)(format!("{e}: delete it, then run `voicy learn` again"))
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(vec![]),
            Err(e) => Err(files::at(&path)(e)),
        }
    }

    /// Obeys only the voice learnt on `microphone` from now on, if one is.
    pub fn hear_through(&mut self, microphone: &Source) -> Obeyed {
        let here = |learnt: &Learnt| learnt.microphone == microphone.name;
        self.here = self.learnt.iter().position(here);
        if self.learnt.is_empty() {
            Obeyed::Any
        } else if self.here.is_some() {
            Obeyed::Here
        } else {
            Obeyed::Elsewhere
        }
    }

    /// The voice in `speeches`, heard on `microphone`, replaces the one learnt there
    /// before; saved. Returns how near each speech is to it, but those too short.
    pub fn learn(
        &mut self,
        microphone: &Source,
        speeches: &[Vec<i16>],
    ) -> Result<Vec<f32>, String> {
        let prints: Vec<_> = speeches.iter().filter_map(|s| self.print(s)).collect();
        let learnt = Learnt::of(&microphone.name, &prints).ok_or("no voice heard")?;
        self.learnt
            .retain(|learnt| learnt.microphone != microphone.name);
        self.learnt.push(learnt);
        let text = serde_json::to_string(&self.learnt).map_err(|e| e.to_string())?;
        files::write(&Self::file(), &text)?;
        let _ = std::fs::remove_file(Self::older_file());
        Ok(prints.iter().map(|print| self.similarity(print)).collect())
    }

    /// The voice heard in `speeches`, all said by the same one, without silences: they
    /// sound alike, whoever speaks. The next is only heard if the last ones didn't
    /// make it near enough.
    pub fn whose<'s>(&self, speeches: impl IntoIterator<Item = &'s [i16]>) -> Voice {
        if self.learnt.is_empty() {
            return Voice::Unchecked;
        }
        let mut voice = Voice::Unknown;
        for speech in speeches {
            if let Some(print) = self.print(speech) {
                let near = self.similarity(&print);
                voice = Voice::Near(match voice {
                    Voice::Near(before) => before.max(near),
                    _ => near,
                });
            }
            if voice.obeyed() {
                break;
            }
        }
        voice
    }

    /// The print of the voice in a speech, of length 1. None if it is too short.
    fn print(&self, speech: &[i16]) -> Option<Vec<f32>> {
        Some(unit(&self.network.as_ref()?.print(speech)?))
    }

    /// How near `print` is to the nearest voice that counts.
    fn similarity(&self, print: &[f32]) -> f32 {
        let counts = match self.here {
            Some(here) => &self.learnt[here..=here],
            None => &self.learnt,
        };
        counts
            .iter()
            .map(|learnt| dot(&learnt.print, print))
            .fold(-1.0, f32::max)
    }

    /// The voice of each of `speeches`, unsaved.
    #[cfg(test)]
    pub fn of(speeches: &[Vec<i16>]) -> Self {
        let mut voices = Self::telling(vec![]).unwrap();
        voices.learnt = (speeches.iter())
            .map(|speech| Learnt {
                microphone: String::new(),
                print: voices.print(speech).unwrap(),
            })
            .collect();
        voices
    }
}

/// `v` of length 1, unless null.
fn unit(v: &[f32]) -> Vec<f32> {
    let length = dot(v, v).sqrt();
    if length == 0.0 {
        return v.to_vec();
    }
    v.iter().map(|x| x / length).collect()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::hearing::segments::speeches;
    use crate::sound::recordings;

    #[test]
    fn only_a_voice_near_enough_is_obeyed() {
        assert!(Voice::Unchecked.obeyed());
        assert!(!Voice::Unknown.obeyed());
        assert!(Voice::Near(1.0).obeyed());
        assert!(Voice::Near(MIN_SIMILARITY).obeyed());
        assert!(!Voice::Near(MIN_SIMILARITY - 0.01).obeyed());
    }

    /// Learning again takes the user minutes: only another network may ask for it.
    #[test]
    fn voices_learnt_by_older_versions_still_load() {
        for json in [
            r#"[{"microphone": "a", "print": [1.0, 0.0]}]"#,
            r#"[{"microphone": "a", "description": "A", "print": [1.0, 0.0]}]"#,
        ] {
            let learnt: Vec<Learnt> = serde_json::from_str(json).unwrap();
            assert_eq!(learnt.len(), 1);
        }
    }

    /// Not a test: learns the voice that the end-to-end tests obey, into their folder.
    #[test]
    #[ignore = "for tests/voice.py"]
    fn learns_the_voice_of_the_tests() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut paths: Vec<_> = (std::fs::read_dir(root.join("target/voice/to_learn")).unwrap())
            .map(|entry| entry.unwrap().path())
            .collect();
        paths.sort();
        let speeches: Vec<_> = (paths.iter())
            .map(|path| recordings::read(path).unwrap())
            .flat_map(|samples| speeches(&recordings::between_silences(&samples)))
            .collect();
        let voices = Voices::telling(vec![]).unwrap();
        let prints: Vec<_> = speeches.iter().filter_map(|s| voices.print(s)).collect();
        let learnt = [Learnt::of("microphone", &prints).unwrap()];
        let text = serde_json::to_string(&learnt).unwrap();
        std::fs::write(root.join("tests/e2e/voiceprints.json"), text + "\n").unwrap();
    }

    fn microphone(name: &str) -> Source {
        Source {
            name: name.into(),
            description: String::new(),
        }
    }

    #[test]
    fn the_nearest_voice_counts_or_the_microphones() {
        let learnt = |name: &str, print: [f32; 2]| Learnt {
            microphone: name.into(),
            print: print.into(),
        };
        let mut voices = Voices {
            learnt: vec![learnt("a", [1.0, 0.0]), learnt("b", [0.0, 1.0])],
            ..Voices::default()
        };
        let near = |voices: &Voices, print: [f32; 2], similarity: f32| {
            (voices.similarity(&unit(&print)) - similarity).abs() < 1e-6
        };
        assert!(near(&voices, [0.0, 3.0], 1.0));
        assert!(near(&voices, [-1.0, 0.0], 0.0));
        assert!(near(&voices, [1.0, 1.0], 0.5_f32.sqrt()));
        assert_eq!(voices.hear_through(&microphone("b")), Obeyed::Here);
        assert!(near(&voices, [3.0, 0.0], 0.0));
        assert_eq!(voices.hear_through(&microphone("c")), Obeyed::Elsewhere);
        assert!(near(&voices, [3.0, 0.0], 1.0));
    }

    #[test]
    fn any_voice_is_obeyed_until_one_is_learnt() {
        let mut voices = Voices::default();
        assert_eq!(voices.hear_through(&microphone("a")), Obeyed::Any);
        assert_eq!(voices.whose([&[0; 160][..]]), Voice::Unchecked);
    }
}
