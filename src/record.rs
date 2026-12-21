//! Diagnostics: records each decoded segment, with the audio around it, so
//! that a command fired by mistake can be replayed.

use std::collections::VecDeque;
use std::fs::{DirBuilder, OpenOptions};
use std::io::BufWriter;
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::segmenter::{FRAME, Frame, LONGEST, SAMPLE_RATE};
use crate::sys;
use crate::vosk::Decision;

/// Audio kept on each side of a segment: about 1 s.
const CONTEXT_FRAMES: usize = 63;

/// Records segments into a directory. The files are written on a thread of
/// their own, once the audio after the segment came: the response to the
/// segment never waits for them.
pub struct Recorder {
    window: Window,
    writer: mpsc::Sender<Recording>,
    thread: Option<JoinHandle<()>>,
}

impl Recorder {
    /// Creates `dir` if needed.
    pub fn new(dir: PathBuf) -> Result<Self, String> {
        create_dir(&dir)?;
        let (writer, recordings) = mpsc::channel::<Recording>();
        let thread = std::thread::spawn(move || {
            for recording in recordings {
                if let Err(message) = write(&dir.join(&recording.name), &recording.samples) {
                    eprintln!("recording the segment: {message}");
                }
            }
        });
        Ok(Self {
            window: Window::new(CONTEXT_FRAMES, CONTEXT_FRAMES),
            writer,
            thread: Some(thread),
        })
    }

    /// Takes the next frame, before the segmenter does.
    pub fn push(&mut self, frame: &Frame) {
        let done = self.window.push(frame);
        self.send(done);
    }

    /// Records `segment`, as it is at the last frame pushed, once the audio
    /// after it came. Returns the file's name.
    pub fn record(&mut self, segment: &[i16], outcome: &str, decision: &Decision) -> String {
        let Decision {
            heard, confidence, ..
        } = decision;
        let name = file_name(&local_time(), outcome, heard, *confidence);
        self.window.start(name.clone(), segment);
        name
    }

    fn send(&self, recordings: Vec<Recording>) {
        for recording in recordings {
            let _ = self.writer.send(recording);
        }
    }
}

impl Drop for Recorder {
    /// Writes the recordings still waiting for audio, as they are, and waits
    /// for the writes: voicy may be quitting.
    fn drop(&mut self) {
        let waiting = self.window.take_waiting();
        self.send(waiting);
        // Closes the channel: the thread ends once it wrote the rest.
        self.writer = mpsc::channel().0;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The audio around segments: the frames before each, kept as they come,
/// and the frames after it, waited for.
struct Window {
    before: usize,
    after: usize,
    /// The last frames: the context and the longest segment.
    recent: VecDeque<Frame>,
    waiting: Vec<Recording>,
}

struct Recording {
    name: String,
    samples: Vec<i16>,
    /// Frames still to come.
    missing: usize,
}

impl Window {
    fn new(before: usize, after: usize) -> Self {
        Self {
            before,
            after,
            recent: VecDeque::with_capacity(before + LONGEST),
            waiting: Vec::new(),
        }
    }

    /// Feeds a frame; returns the recordings it completes.
    fn push(&mut self, frame: &Frame) -> Vec<Recording> {
        if self.recent.len() == self.before + LONGEST {
            self.recent.pop_front();
        }
        self.recent.push_back(*frame);
        for waiting in &mut self.waiting {
            waiting.samples.extend_from_slice(frame);
            waiting.missing -= 1;
        }
        self.waiting
            .extract_if(.., |waiting| waiting.missing == 0)
            .collect()
    }

    /// Starts recording `segment`, the last frames pushed, after the frames
    /// before it, as many as were kept.
    fn start(&mut self, name: String, segment: &[i16]) {
        let end = self.recent.len().saturating_sub(segment.len() / FRAME);
        let start = end.saturating_sub(self.before);
        let samples = self
            .recent
            .range(start..end)
            .flatten()
            .chain(segment)
            .copied()
            .collect();
        self.waiting.push(Recording {
            name,
            samples,
            missing: self.after,
        });
    }

    fn take_waiting(&mut self) -> Vec<Recording> {
        std::mem::take(&mut self.waiting)
    }
}

/// Creates `dir` if needed, for the user alone: it will hold their speech.
pub fn create_dir(dir: &Path) -> Result<(), String> {
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .map_err(sys::at(dir))
}

/// `20261213-163659.042_action_go-firefox_0.98.wav`: when, what voicy did,
/// what it heard, and how sure it was, if it heard any word. Milliseconds keep
/// names apart.
fn file_name(time: &str, outcome: &str, heard: &str, confidence: Option<f64>) -> String {
    let mut words = slug(heard);
    if words.is_empty() {
        words = "nothing".into();
    }
    let confidence = confidence.map_or_default(|c| format!("_{c:.2}"));
    format!("{time}_{outcome}_{words}{confidence}.wav")
}

/// A phrase in a file's name: `go-firefox`.
pub fn slug(phrase: &str) -> String {
    let words: Vec<&str> = phrase
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect();
    let words: String = words.join("-").chars().take(60).collect();
    words.trim_end_matches('-').to_owned()
}

/// Now, local time, `20261213-163659.042`.
pub fn local_time() -> String {
    let since = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let time = libc::time_t::try_from(since.as_secs()).unwrap_or_default();
    // SAFETY: a zeroed tm is valid (its pointer null); localtime_r reads
    // `time` and writes only `tm`, both alive for the call.
    let tm = unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&raw const time, &raw mut tm);
        tm
    };
    format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}.{:03}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec,
        since.subsec_millis()
    )
}

/// Writes 16 kHz mono 16-bit, as the test recordings are, for the user
/// alone. Never over another file: that would lose a recording.
pub fn write(path: &Path, samples: &[i16]) -> Result<(), String> {
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map_err(sys::at(path))?;
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: SAMPLE_RATE,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut wav = hound::WavWriter::new(BufWriter::new(file), spec).map_err(sys::at(path))?;
    for &sample in samples {
        wav.write_sample(sample).map_err(sys::at(path))?;
    }
    wav.finalize().map_err(sys::at(path))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Frame `i` holds `i` in each sample: a recording says which frames it has.
    fn frame(i: usize) -> Frame {
        [i16::try_from(i).unwrap(); FRAME]
    }

    /// The frames in `samples`, by number.
    fn frames(samples: &[i16]) -> Vec<i16> {
        samples
            .as_chunks::<FRAME>()
            .0
            .iter()
            .map(|f| f[0])
            .collect()
    }

    /// These frames, as a segment.
    fn segment(frames: std::ops::Range<usize>) -> Vec<i16> {
        frames.flat_map(frame).collect()
    }

    /// Pushes frame `i`; returns the recordings it completes, with their frames.
    fn push(window: &mut Window, i: usize) -> Vec<(String, Vec<i16>)> {
        let done = window.push(&frame(i));
        done.into_iter()
            .map(|recording| (recording.name, frames(&recording.samples)))
            .collect()
    }

    fn pushes(window: &mut Window, frames: std::ops::Range<usize>) {
        for i in frames {
            assert_eq!(push(window, i), vec![], "frame {i}");
        }
    }

    #[test]
    fn a_recording_has_the_frames_around_its_segment() {
        let mut window = Window::new(3, 2);
        pushes(&mut window, 0..10);
        // The segment: frames 6 to 9, the last pushed.
        window.start("a".into(), &segment(6..10));
        pushes(&mut window, 10..11);
        let a = ("a".into(), vec![3, 4, 5, 6, 7, 8, 9, 10, 11]);
        assert_eq!(push(&mut window, 11), [a]);
        pushes(&mut window, 12..13);
    }

    #[test]
    fn a_segment_at_the_start_has_what_came_before_it() {
        let mut window = Window::new(3, 1);
        pushes(&mut window, 0..2);
        window.start("a".into(), &segment(1..2));
        assert_eq!(push(&mut window, 2), [("a".into(), vec![0, 1, 2])]);
    }

    #[test]
    fn recordings_may_overlap() {
        let mut window = Window::new(1, 3);
        pushes(&mut window, 0..5);
        window.start("a".into(), &segment(3..5));
        pushes(&mut window, 5..6);
        window.start("b".into(), &segment(5..6));
        pushes(&mut window, 6..7);
        let a = ("a".into(), vec![2, 3, 4, 5, 6, 7]);
        assert_eq!(push(&mut window, 7), [a]);
        let b = ("b".into(), vec![4, 5, 6, 7, 8]);
        assert_eq!(push(&mut window, 8), [b]);
    }

    #[test]
    fn a_recording_cut_short_keeps_what_came() {
        let mut window = Window::new(1, 5);
        pushes(&mut window, 0..3);
        window.start("a".into(), &segment(2..3));
        pushes(&mut window, 3..4);
        let waiting = window.take_waiting();
        assert_eq!(frames(&waiting[0].samples), [1, 2, 3]);
        pushes(&mut window, 4..10);
    }

    #[test]
    fn the_window_keeps_only_what_it_needs() {
        let mut window = Window::new(2, 1);
        for i in 0..2 * (2 + LONGEST) {
            window.push(&frame(i % 1000));
        }
        assert_eq!(window.recent.len(), 2 + LONGEST);
    }

    #[test]
    fn file_names_say_what_voicy_did() {
        let name = |outcome, heard, confidence| file_name("T", outcome, heard, confidence);
        assert_eq!(
            name("action", "go firefox", Some(0.98)),
            "T_action_go-firefox_0.98.wav"
        );
        assert_eq!(name("none", "[unk]", Some(0.421)), "T_none_unk_0.42.wav");
        assert_eq!(
            name("unsure", "go [unk] ../x", Some(0.5)),
            "T_unsure_go-unk-x_0.50.wav"
        );
        assert_eq!(name("none", "", None), "T_none_nothing.wav");
        assert_eq!(
            name("none", "passé l'été", Some(0.7)),
            "T_none_passé-l-été_0.70.wav"
        );
        // Cut at 60 characters, without a dangling dash.
        let long = name("none", &"a ".repeat(100), Some(0.7));
        assert_eq!(long, format!("T_none_{}a_0.70.wav", "a-".repeat(29)));
    }

    #[test]
    fn local_time_is_a_timestamp() {
        let time = local_time();
        assert_eq!(time.len(), 19, "{time}");
        assert!(time.starts_with("20"), "{time}");
        assert_eq!(
            (time.as_bytes()[8], time.as_bytes()[15]),
            (b'-', b'.'),
            "{time}"
        );
    }

    #[test]
    fn recordings_are_written_as_the_test_ones_are_read() {
        let dir = std::env::temp_dir().join(format!("voicy-record-{}", std::process::id()));
        let mut recorder = Recorder::new(dir.clone()).unwrap();
        for i in 0..100 {
            recorder.push(&frame(i));
        }
        let decision = Decision {
            heard: "go code".into(),
            confidence: Some(0.9),
            ..Decision::default()
        };
        let name = recorder.record(&segment(90..100), "action", &decision);
        for i in 100..110 {
            recorder.push(&frame(i));
        }
        drop(recorder); // waits for the write
        let mode = |path: &Path| {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::metadata(path).unwrap().permissions().mode() & 0o777
        };
        assert_eq!((mode(&dir), mode(&dir.join(&name))), (0o700, 0o600));
        let reader = hound::WavReader::open(dir.join(&name)).unwrap();
        let spec = reader.spec();
        assert_eq!(
            (spec.channels, spec.sample_rate, spec.bits_per_sample),
            (1, SAMPLE_RATE, 16)
        );
        let samples: Vec<i16> = reader.into_samples().map(Result::unwrap).collect();
        // 63 frames before the segment, its 10, and the 10 after it so far.
        assert_eq!(
            frames(&samples),
            (27..110)
                .map(|i| i16::try_from(i).unwrap())
                .collect::<Vec<_>>()
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}
