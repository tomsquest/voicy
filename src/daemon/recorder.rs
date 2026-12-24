//! Diagnostics: records each decoded segment, with the audio around it, so
//! that a command fired by mistake can be replayed.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::mpsc;
use std::thread::JoinHandle;

use crate::hearing::segments::LONGEST;
use crate::hearing::{Heard, Outcome};
use crate::sound::{FRAME, Frame, recordings};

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
        recordings::create_dir(&dir)?;
        let (writer, done) = mpsc::channel::<Recording>();
        let thread = std::thread::spawn(move || {
            for Recording { name, samples, .. } in done {
                if let Err(message) = recordings::write(&dir.join(name), &samples) {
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

    /// Takes the next frame, before the ears do.
    pub fn push(&mut self, frame: &Frame) {
        let done = self.window.push(frame);
        self.send(done);
    }

    /// Records what was `heard` at the last frame pushed, once the audio after it
    /// came. Returns the file's name; None for conversation, never recorded.
    pub fn record(&mut self, heard: &Heard) -> Option<String> {
        let outcome = match heard.outcome {
            Outcome::Obeyed(_) => recordings::OBEYED,
            Outcome::Unsure(_) => "unsure",
            Outcome::OtherVoice(_) => "other-voice",
            Outcome::NoMatch => "none",
            Outcome::Dropped(_) | Outcome::TooLong => return None,
        };
        let decision = &heard.decision;
        let name = recordings::name_heard(outcome, &decision.heard, decision.confidence);
        self.window.start(name.clone(), &heard.segment.samples);
        Some(name)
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
    /// The last frames: the context, and the longest segment recorded.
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

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::time::Duration;

    use super::*;
    use crate::fixtures::TempDir;
    use crate::hearing::Noises;
    use crate::hearing::segments::Segment;
    use crate::speech::Decision;
    use crate::sys::time::Steps;
    use crate::voice::Voice;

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

    fn heard(outcome: Outcome, samples: Vec<i16>) -> Heard {
        Heard {
            outcome,
            decision: Decision {
                heard: "go code".into(),
                confidence: Some(0.9),
                ..Decision::default()
            },
            voice: Voice::Unchecked,
            segment: Segment {
                samples,
                preroll: 0,
                speech: Duration::from_millis(160),
            },
            steps: Steps::default(),
            noises: Noises::default(),
        }
    }

    #[test]
    fn a_speech_is_written_with_what_surrounds_it_for_the_user_alone() {
        let temp = TempDir::new();
        let dir = temp.join("recordings");
        let mut recorder = Recorder::new(dir.clone()).unwrap();
        for i in 0..100 {
            recorder.push(&frame(i));
        }
        let name = recorder.record(&heard(Outcome::Obeyed(0), segment(90..100)));
        let name = name.unwrap();
        assert!(name.ends_with("_action_go-code_0.90.wav"), "{name}");
        for i in 100..110 {
            recorder.push(&frame(i));
        }
        let talk = heard(Outcome::TooLong, segment(100..110));
        assert_eq!(recorder.record(&talk), None);
        drop(recorder); // waits for the write
        let mode = |path: &Path| {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::metadata(path).unwrap().permissions().mode() & 0o777
        };
        assert_eq!((mode(&dir), mode(&dir.join(&name))), (0o700, 0o600));
        // 63 frames before the segment, its 10, and the 10 after it so far.
        assert_eq!(
            frames(&recordings::read(&dir.join(&name)).unwrap()),
            (27..110)
                .map(|i| i16::try_from(i).unwrap())
                .collect::<Vec<_>>()
        );
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    }
}
