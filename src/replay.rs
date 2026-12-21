//! Replays recordings through voicy, every action off, and counts its mistakes.
//!
//! A recording's name says what voicy should do: `<time>_action_go-claude_...`
//! or `<time>_said_go-claude` holds that command; any other holds none.

use std::path::{Path, PathBuf};

use crate::config::Config;
use crate::record::slug;
use crate::segmenter::{FRAME, FRAME_DURATION, Frame, SAMPLE_RATE};
use crate::voice::Voices;
use crate::{Ears, Heard, Respond, sys, warn};

/// Samples of silence added on each side of a recording: a second.
const SILENCE: usize = SAMPLE_RATE as usize;

pub struct Recording {
    pub name: String,
    /// The phrase it holds, and its command's index in the config.
    pub expected: Option<(String, usize)>,
    frames: Vec<Frame>,
}

impl Recording {
    /// Its sound, the silences added included.
    pub fn samples(&self) -> Vec<i16> {
        self.frames.concat()
    }

    /// Of command `command`'s `phrase`, just said.
    pub fn said(phrase: &str, command: usize, samples: &[i16]) -> Self {
        Self {
            name: phrase.into(),
            expected: Some((phrase.into(), command)),
            frames: between_silences(samples),
        }
    }
}

/// What voicy got wrong in some recordings.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Mistakes {
    pub missed: usize,
    /// Another command than the one said.
    pub wrong: usize,
    /// Commands that nobody said.
    pub false_alarms: usize,
}

impl Mistakes {
    pub fn total(self) -> usize {
        self.missed + self.wrong + self.false_alarms
    }

    /// The mistakes in one recording, given the commands voicy obeyed.
    fn new(expected: Option<usize>, obeyed: &[usize]) -> Self {
        let others = obeyed.iter().filter(|&&i| Some(i) != expected).count();
        match expected {
            None => Self {
                false_alarms: others,
                ..Self::default()
            },
            Some(command) => Self {
                missed: usize::from(obeyed.is_empty()),
                wrong: usize::from(!obeyed.is_empty() && !obeyed.contains(&command)),
                false_alarms: if obeyed.contains(&command) { others } else { 0 },
            },
        }
    }
}

impl std::ops::AddAssign for Mistakes {
    fn add_assign(&mut self, other: Self) {
        self.missed += other.missed;
        self.wrong += other.wrong;
        self.false_alarms += other.false_alarms;
    }
}

impl std::fmt::Display for Mistakes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self {
            missed,
            wrong,
            false_alarms,
        } = self;
        write!(
            f,
            "{missed} missed, {wrong} wrong, {false_alarms} by mistake"
        )
    }
}

/// `voicy replay <dir>`: prints the recordings voicy gets wrong, and the count.
pub fn run(config: &Path, dir: &Path) -> Result<(), String> {
    let config = Config::load(config)?;
    let recordings = load(dir, &config)?;
    let (mut ears, left_out) = Ears::new(Respond::nothing(&config))?;
    warn(&left_out);
    ears.obey_only(Voices::to_obey(&config)?)?;
    let mistakes = replay(ears, &recordings, |recording, mistakes, heard| {
        if mistakes.total() > 0 {
            println!("{}: {mistakes}", recording.name);
            for heard in heard {
                println!("    {}", heard.line);
            }
        }
    });
    println!("{}: {mistakes}", describe(&recordings));
    Ok(())
}

/// How many commands, and how much speech without any.
pub fn describe(recordings: &[Recording]) -> String {
    let commands = recordings.iter().filter(|r| r.expected.is_some()).count();
    let samples: usize = recordings
        .iter()
        .filter(|r| r.expected.is_none())
        .map(|r| (r.frames.len() * FRAME).saturating_sub(2 * SILENCE))
        .sum();
    let seconds = samples / SAMPLE_RATE as usize;
    format!("{commands} commands, and {seconds} s without any")
}

/// Plays `recordings` to `ears`; `each` gets what they heard.
pub fn replay<'r>(
    mut ears: Ears<'_>,
    recordings: &'r [Recording],
    mut each: impl FnMut(&'r Recording, Mistakes, &[Heard]),
) -> Mistakes {
    // Ends the last segment, however long `end_silence` is.
    let silence = ears.segmenter.end_silence().as_millis() / FRAME_DURATION.as_millis();
    let mut all = Mistakes::default();
    for recording in recordings {
        // The same result whatever was played before.
        ears.forget();
        let mut heard: Vec<Heard> = recording
            .frames
            .iter()
            .chain((0..silence).map(|_| &[0; FRAME]))
            .filter_map(|frame| ears.hear(frame))
            .collect();
        heard.extend(ears.noises_left());
        let obeyed: Vec<usize> = heard.iter().filter_map(|heard| heard.obeyed).collect();
        let mistakes = Mistakes::new(recording.expected.as_ref().map(|e| e.1), &obeyed);
        each(recording, mistakes, &heard);
        all += mistakes;
    }
    all
}

/// The recordings in `dir`, by name. Those of a phrase the config doesn't have
/// are left out, with a warning.
pub fn load(dir: &Path, config: &Config) -> Result<Vec<Recording>, String> {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(sys::at(dir))?
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|path| path.extension().is_some_and(|extension| extension == "wav"))
        .collect();
    paths.sort();
    let phrases = config.phrases();
    let mut recordings = vec![];
    for path in paths {
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let expected = match said(&name) {
            None => None,
            Some(said) => {
                let Some(phrase) = phrases.iter().find(|(phrase, _)| slug(phrase) == said) else {
                    eprintln!("warning: {name} left out: no command says \"{said}\"");
                    continue;
                };
                Some(phrase.clone())
            }
        };
        recordings.push(Recording {
            name,
            expected,
            frames: frames(&path)?,
        });
    }
    if recordings.is_empty() {
        return Err(format!("no recording to replay in {}", dir.display()));
    }
    Ok(recordings)
}

/// The phrase a recording holds, as its name spells it.
fn said(name: &str) -> Option<&str> {
    let mut parts = name.trim_end_matches(".wav").split('_').skip(1);
    matches!(parts.next(), Some("action" | "said"))
        .then(|| parts.next())
        .flatten()
}

/// A WAV file's frames, [`between_silences`]. 16 kHz mono 16-bit only.
pub fn frames(path: &Path) -> Result<Vec<Frame>, String> {
    let reader = hound::WavReader::open(path).map_err(sys::at(path))?;
    let spec = reader.spec();
    if (spec.channels, spec.sample_rate, spec.bits_per_sample) != (1, SAMPLE_RATE, 16) {
        return Err(format!("{}: not 16 kHz mono 16-bit", path.display()));
    }
    let samples: Vec<i16> = reader
        .into_samples()
        .collect::<Result<_, _>>()
        .map_err(sys::at(path))?;
    Ok(between_silences(&samples))
}

/// The samples' frames, with a second of silence on each side so that their
/// speech starts and ends as a segment.
fn between_silences(samples: &[i16]) -> Vec<Frame> {
    let silence = vec![0; SILENCE];
    let samples = [&silence, samples, &silence].concat();
    samples.as_chunks::<FRAME>().0.to_vec()
}

/// The config of the phrases said in tests/recordings.
#[cfg(test)]
pub fn recordings_config() -> Config {
    Config::parse(include_str!("../tests/recordings/config.jsonc")).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_say_what_is_in_them() {
        assert_eq!(said("T_action_go-firefox_0.98.wav"), Some("go-firefox"));
        assert_eq!(said("T_said_go-intel-li-j.wav"), Some("go-intel-li-j"));
        for none in [
            "T_none_go_0.90.wav",
            "T_unsure_go-code_0.50.wav",
            "T_talk.wav",
            "a.wav",
        ] {
            assert_eq!(said(none), None, "{none}");
        }
    }

    #[test]
    fn mistakes_by_kind() {
        let counts = |expected, obeyed: &[usize]| {
            let m = Mistakes::new(expected, obeyed);
            (m.missed, m.wrong, m.false_alarms)
        };
        assert_eq!(counts(Some(1), &[1]), (0, 0, 0));
        assert_eq!(counts(Some(1), &[]), (1, 0, 0));
        assert_eq!(counts(Some(1), &[2]), (0, 1, 0));
        assert_eq!(counts(Some(1), &[2, 1]), (0, 0, 1));
        assert_eq!(counts(None, &[]), (0, 0, 0));
        assert_eq!(counts(None, &[1, 2]), (0, 0, 2));
    }
}
