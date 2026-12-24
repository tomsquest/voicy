//! Replays recordings through voicy, every action off, and counts its mistakes.
//!
//! `voicy learn` and `voicy command add` try their settings and phrases this way too.

use std::path::{Path, PathBuf};

use super::terminal;
use crate::config::Config;
use crate::daemon::journal;
use crate::hearing::{Ears, Heard, Noises};
use crate::sound::recordings::{self, SILENCE, between_silences};
use crate::sound::{FRAME, Frame, SAMPLE_RATE};
use crate::speech::Model;
use crate::sys::{files, warn};
use crate::voice::Voices;

pub struct Recording {
    pub name: String,
    /// The phrase it holds, and its command's index in the config.
    pub expected: Option<(String, usize)>,
    /// Its sound, the silences added included.
    pub frames: Vec<Frame>,
}

impl Recording {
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
    let (mut ears, problems) = Ears::new(&Model::load()?, &config)?;
    problems.iter().for_each(warn);
    ears.obey_only(Voices::load()?);
    let mistakes = replay(ears, &recordings, |recording, mistakes, heard, noises| {
        if mistakes.total() > 0 {
            let first = format!("{}: {mistakes}\n", recording.name);
            let lines = (heard.iter())
                .map(|heard| journal::line(heard, &config, None))
                .chain(noises.map(journal::noises))
                .map(|line| format!("    {line}\n"));
            let text: String = std::iter::once(first).chain(lines).collect();
            let _ = terminal::print(&text);
        }
    });
    terminal::print(&format!("{}: {mistakes}\n", describe(&recordings)))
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

/// Plays `recordings` to `ears`; `each` gets what they heard, and the noises after it.
pub fn replay<'r>(
    mut ears: Ears,
    recordings: &'r [Recording],
    mut each: impl FnMut(&'r Recording, Mistakes, &[Heard], Option<Noises>),
) -> Mistakes {
    let mut all = Mistakes::default();
    for recording in recordings {
        ears.forget();
        let heard: Vec<Heard> = (recording.frames.iter())
            .filter_map(|frame| ears.hear(frame))
            .collect();
        let obeyed: Vec<usize> = heard.iter().filter_map(Heard::obeyed).collect();
        let mistakes = Mistakes::new(recording.expected.as_ref().map(|e| e.1), &obeyed);
        each(recording, mistakes, &heard, ears.noises_left());
        all += mistakes;
    }
    all
}

/// The recordings in `dir`, by name. Those of a phrase the config doesn't have
/// are left out, with a warning.
pub fn load(dir: &Path, config: &Config) -> Result<Vec<Recording>, String> {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(files::at(dir))?
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|path| path.extension().is_some_and(|extension| extension == "wav"))
        .collect();
    paths.sort();
    let phrases = config.phrases();
    let mut found = vec![];
    for path in paths {
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let expected = match recordings::said(&name) {
            None => None,
            Some(said) => {
                let Some(phrase) =
                    (phrases.iter()).find(|(phrase, _)| recordings::slug(phrase) == said)
                else {
                    warn(format_args!("{name} left out: no command says \"{said}\""));
                    continue;
                };
                Some(phrase.clone())
            }
        };
        found.push(Recording {
            name,
            expected,
            frames: between_silences(&recordings::read(&path)?),
        });
    }
    if found.is_empty() {
        return Err(format!("no recording to replay in {}", dir.display()));
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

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
