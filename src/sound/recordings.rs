//! Recordings of what was said: WAV files, whose names say what is in them.
//!
//! voicy writes `<time>_action_kit-claude_0.98.wav` for what it heard, named
//! after what it did, and `<time>_said_kit-claude.wav` for what it asked the user
//! to say. Both hold that command; any other name means that none was said.

use std::fs::{DirBuilder, OpenOptions};
use std::io::BufWriter;
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::Path;

use crate::sound::{FRAME, Frame, SAMPLE_RATE};
use crate::sys::{files, time};

/// What the names say of a recording that holds a command: one that voicy obeyed...
pub const OBEYED: &str = "action";
/// ...or that it asked the user to say.
const SAID: &str = "said";

/// Names a recording of what voicy heard: when, what it did, what it heard, and how
/// sure it was, if it heard any word. Milliseconds keep names apart.
pub fn name_heard(outcome: &str, heard: &str, confidence: Option<f64>) -> String {
    let mut words = slug(heard);
    if words.is_empty() {
        words = "nothing".into();
    }
    let confidence = confidence.map_or_default(|c| format!("_{c:.2}"));
    named(&format!("{outcome}_{words}{confidence}"))
}

/// Names a recording of the user saying `phrase`, as asked.
pub fn name_said(phrase: &str) -> String {
    named(&format!("{SAID}_{}", slug(phrase)))
}

/// Names a recording of the user talking, without any command.
pub fn name_talk() -> String {
    named("talk")
}

fn named(what: &str) -> String {
    format!("{}_{what}.wav", time::local_time())
}

/// The phrase a recording holds, by its name, as [`slug`] spells it.
pub fn said(name: &str) -> Option<&str> {
    let mut parts = name.trim_end_matches(".wav").split('_').skip(1);
    matches!(parts.next(), Some(OBEYED | SAID))
        .then(|| parts.next())
        .flatten()
}

/// A phrase in a file's name: `go-firefox`.
pub fn slug(phrase: &str) -> String {
    let words: Vec<&str> = phrase
        // The tilde of a nasal vowel, in a phrase written as it sounds, is one more.
        .split(|c: char| !c.is_alphanumeric() && c != '\u{303}')
        .filter(|word| !word.is_empty())
        .collect();
    let words: String = words.join("-").chars().take(60).collect();
    words.trim_end_matches('-').to_owned()
}

/// Creates `dir` if needed, for the user alone: it will hold their speech.
pub fn create_dir(dir: &Path) -> Result<(), String> {
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .map_err(files::at(dir))
}

/// Writes 16 kHz mono 16-bit, as [`read`] takes it, for the user alone. Never over
/// another file: that would lose a recording.
pub fn write(path: &Path, samples: &[i16]) -> Result<(), String> {
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map_err(files::at(path))?;
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: SAMPLE_RATE,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut wav = hound::WavWriter::new(BufWriter::new(file), spec).map_err(files::at(path))?;
    for &sample in samples {
        wav.write_sample(sample).map_err(files::at(path))?;
    }
    wav.finalize().map_err(files::at(path))
}

/// The samples of a WAV file. 16 kHz mono 16-bit only.
pub fn read(path: &Path) -> Result<Vec<i16>, String> {
    let reader = hound::WavReader::open(path).map_err(files::at(path))?;
    let spec = reader.spec();
    if (spec.channels, spec.sample_rate, spec.bits_per_sample) != (1, SAMPLE_RATE, 16) {
        return Err(format!("{}: not 16 kHz mono 16-bit", path.display()));
    }
    reader
        .into_samples()
        .collect::<Result<_, _>>()
        .map_err(files::at(path))
}

/// Samples of silence that [`between_silences`] adds on each side: a second.
pub const SILENCE: usize = SAMPLE_RATE as usize;

/// The frames of `samples`, as a microphone would give them: with silence on each
/// side, for their speech to start and end.
pub fn between_silences(samples: &[i16]) -> Vec<Frame> {
    let silence = vec![0; SILENCE];
    let samples = [&silence, samples, &silence].concat();
    samples.as_chunks::<FRAME>().0.to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::TempDir;

    #[test]
    fn names_say_what_voicy_did() {
        assert_eq!(slug("kit /bɔ\u{303}/"), "kit-bɔ\u{303}");
        let name = |outcome, heard, confidence| {
            let name = name_heard(outcome, heard, confidence);
            name.split_once('_').unwrap().1.to_owned()
        };
        assert_eq!(
            name("action", "go firefox", Some(0.98)),
            "action_go-firefox_0.98.wav"
        );
        assert_eq!(name("none", "[unk]", Some(0.421)), "none_unk_0.42.wav");
        assert_eq!(
            name("unsure", "go [unk] ../x", Some(0.5)),
            "unsure_go-unk-x_0.50.wav"
        );
        assert_eq!(name("none", "", None), "none_nothing.wav");
        assert_eq!(
            name("none", "passé l'été", Some(0.7)),
            "none_passé-l-été_0.70.wav"
        );
        // Cut at 60 characters, without a dangling dash.
        let long = name("none", &"a ".repeat(100), Some(0.7));
        assert_eq!(long, format!("none_{}a_0.70.wav", "a-".repeat(29)));
    }

    #[test]
    fn a_name_tells_the_phrase_it_was_made_from() {
        let phrase = "kit l'été";
        for name in [
            name_said(phrase),
            name_heard("action", phrase, Some(0.98)),
            name_heard("action", phrase, None),
        ] {
            assert_eq!(said(&name), Some(&*slug(phrase)), "{name}");
        }
        for name in [
            name_heard("none", "go", Some(0.9)),
            name_heard("unsure", "go code", Some(0.5)),
            name_talk(),
            "a.wav".into(),
        ] {
            assert_eq!(said(&name), None, "{name}");
        }
    }

    #[test]
    fn what_is_written_reads_the_same_and_is_never_lost() {
        let dir = TempDir::new();
        let file = dir.join("a.wav");
        let samples = [0, 1, -1, i16::MAX, i16::MIN];
        write(&file, &samples).unwrap();
        assert_eq!(read(&file).unwrap(), samples);
        assert!(write(&file, &[]).is_err(), "there already");
        assert_eq!(read(&file).unwrap(), samples);
    }
}
