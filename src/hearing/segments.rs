//! Cuts the sound into speeches. Everything about when one starts, pauses and ends,
//! and which are as long as a command, is decided here.

use std::collections::VecDeque;
use std::ops::Range;
use std::time::Duration;

use crate::sound::{FRAME, FRAME_DURATION, Frame};

/// A segment starts on a frame at least this likely to be speech, and pauses on
/// frames below it...
const START: f32 = 0.5;
/// ...and ends after [`END_SILENCE`] below this: speech fades slowly, about 100 ms
/// from one to the other.
const END: f32 = 0.35;
/// Quiet frames that make a pause: 48 ms. From 32 to 96 ms, voicy errs as much.
const EARLY_SILENCE_FRAMES: u32 = 3;
const EARLY_SILENCE: Duration = FRAME_DURATION.saturating_mul(EARLY_SILENCE_FRAMES);
/// Frames of silence that end a segment: 304 ms. Shorter cuts a command in two at
/// a pause in it; longer hears no better.
const END_SILENCE_FRAMES: u32 = 19;
const END_SILENCE: Duration = FRAME_DURATION.saturating_mul(END_SILENCE_FRAMES);
/// Shorter speech is a noise: a click, a cough.
pub const SHORTEST_COMMAND: Duration = Duration::from_millis(200);
/// Longer speech is conversation: 3 s, as a noise may lengthen a command.
pub const LONGEST_COMMAND: Duration = FRAME_DURATION.saturating_mul(LONGEST_COMMAND_FRAMES);
const LONGEST_COMMAND_FRAMES: u32 = 188;
/// Frames kept from before the start: 300 ms, as 200 ms lost the start of "passe sur".
const PREROLL_FRAMES: usize = 19;
/// A segment this long ends even without silence.
const MAX_FRAMES: u32 = 1875; // 30 s
/// Frames in the longest segment that may be a command, with the silence around it.
pub const LONGEST: usize = PREROLL_FRAMES + (LONGEST_COMMAND_FRAMES + END_SILENCE_FRAMES) as usize;

/// What the last frame did to the segment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Moment {
    Speech,
    Quiet,
    /// Quiet for [`EARLY_SILENCE`], once per silence: a command may be over.
    Pause,
    End,
}

impl Moment {
    /// How long ago the speech stopped.
    pub fn silence(self) -> Duration {
        match self {
            Self::Speech | Self::Quiet => Duration::ZERO,
            Self::Pause => EARLY_SILENCE,
            Self::End => END_SILENCE,
        }
    }
}

/// What a speech may be, from how long it lasts alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Length {
    Noise,
    Command,
    Conversation,
}

/// The speech so far, or whole at its [`Moment::End`].
#[derive(Clone)]
pub struct Segment {
    /// 16 kHz mono, with pre-roll and trailing silence.
    pub samples: Vec<i16>,
    /// The samples before the first speech frame.
    pub preroll: usize,
    /// From the first to the last speech frame.
    pub speech: Duration,
}

impl Segment {
    /// The samples from the first to the last speech frame.
    pub fn spoken(&self) -> Range<usize> {
        // Whole frames: they fit.
        let samples = self.speech.as_millis() / FRAME_DURATION.as_millis() * FRAME as u128;
        self.preroll..self.preroll + usize::try_from(samples).unwrap_or(0)
    }

    pub fn length(&self) -> Length {
        if self.speech < SHORTEST_COMMAND {
            Length::Noise
        } else if self.speech > LONGEST_COMMAND {
            Length::Conversation
        } else {
            Length::Command
        }
    }

    /// The start of a conversation: as much of it as may hold a command.
    pub fn start(&self) -> &[i16] {
        self.first(LONGEST_COMMAND_FRAMES)
    }

    /// The samples up to at least `frames` of speech, pre-roll included, or all of
    /// them.
    fn first(&self, frames: u32) -> &[i16] {
        // The longest pre-roll: it may have been shorter.
        let samples = (PREROLL_FRAMES + frames as usize) * FRAME;
        &self.samples[..self.samples.len().min(samples)]
    }
}

/// Tells speech from silence, frame by frame.
#[derive(Default)]
pub struct Segmenter {
    detector: earshot::Detector,
    /// The last frames without speech.
    preroll: VecDeque<Frame>,
    current: Option<Current>,
    /// Index of the next frame.
    frame: u32,
}

struct Current {
    segment: Segment,
    start: u32,
    /// Quiet frames in a row.
    quiet: u32,
    last_speech: u32,
    ended: bool,
}

impl Segmenter {
    /// Takes the next frame; returns the segment it is in, if any.
    pub fn push(&mut self, frame: &Frame) -> Option<(Moment, &Segment)> {
        let speech_prob = self.detector.predict(&frame[..]).as_f32();
        self.push_heard(frame, speech_prob)
    }

    /// [`Self::push`], once the frame is known to be speech or not.
    fn push_heard(&mut self, frame: &Frame, speech_prob: f32) -> Option<(Moment, &Segment)> {
        let now = self.frame;
        self.frame += 1;

        if self.preroll.len() == PREROLL_FRAMES {
            self.preroll.pop_front();
        }
        self.preroll.push_back(*frame);
        self.current.take_if(|current| current.ended);
        if let Some(current) = &mut self.current {
            current.segment.samples.extend_from_slice(frame);
        } else {
            if speech_prob < START {
                return None;
            }
            self.current = Some(Current {
                segment: Segment {
                    samples: self.preroll.iter().flatten().copied().collect(),
                    preroll: (self.preroll.len() - 1) * FRAME,
                    speech: Duration::ZERO,
                },
                start: now,
                quiet: 0,
                last_speech: now,
                ended: false,
            });
        }

        let current = self.current.as_mut()?;
        if speech_prob >= END {
            current.last_speech = now;
            self.preroll.clear();
        }
        current.quiet = if speech_prob < START {
            current.quiet + 1
        } else {
            0
        };
        let end = current.last_speech + 1;
        current.segment.speech = FRAME_DURATION * (end - current.start);
        current.ended = now - current.last_speech >= END_SILENCE_FRAMES
            || now + 1 - current.start >= MAX_FRAMES;
        let moment = if current.ended {
            Moment::End
        } else if current.quiet == 0 {
            Moment::Speech
        } else if current.quiet == EARLY_SILENCE_FRAMES {
            Moment::Pause
        } else {
            Moment::Quiet
        };
        Some((moment, &current.segment))
    }
}

/// Each speech as long as a command, without the silences around it.
pub fn speeches(frames: &[Frame]) -> Vec<Vec<i16>> {
    let mut segmenter = Segmenter::default();
    let mut speeches = vec![];
    for frame in frames {
        if let Some((Moment::End, segment)) = segmenter.push(frame)
            && segment.length() == Length::Command
        {
            speeches.push(segment.samples[segment.spoken()].to_vec());
        }
    }
    speeches
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPEECH: f32 = 0.9;
    const FADING: f32 = 0.4;
    const SILENCE: f32 = 0.0;

    /// Feeds `n` frames of probability `prob`; returns the segments that ended.
    fn feed(segmenter: &mut Segmenter, prob: f32, n: u32) -> Vec<Segment> {
        (0..n)
            .filter_map(|_| match segmenter.push_heard(&[0; FRAME], prob)? {
                (Moment::End, segment) => Some(segment.clone()),
                _ => None,
            })
            .collect()
    }

    /// Feeds `n` frames of probability `prob`; returns how many were pauses.
    fn pauses(segmenter: &mut Segmenter, prob: f32, n: u32) -> usize {
        (0..n)
            .filter(|_| {
                matches!(
                    segmenter.push_heard(&[0; FRAME], prob),
                    Some((Moment::Pause, _))
                )
            })
            .count()
    }

    #[test]
    fn silence_makes_no_segment() {
        let mut s = Segmenter::default();
        assert!(feed(&mut s, SILENCE, 500).is_empty());
    }

    #[test]
    fn speech_then_silence_makes_one_segment() {
        let mut s = Segmenter::default();
        assert!(feed(&mut s, SILENCE, 100).is_empty());
        assert!(feed(&mut s, SPEECH, 50).is_empty());
        let segments = feed(&mut s, SILENCE, END_SILENCE_FRAMES);
        assert_eq!(segments.len(), 1);
        let segment = &segments[0];
        assert_eq!(segment.speech, FRAME_DURATION * 50);
        // pre-roll, the start frame included, then speech and silence
        let frames = PREROLL_FRAMES + 49 + usize::try_from(END_SILENCE_FRAMES).unwrap();
        assert_eq!(segment.samples.len(), frames * FRAME);
    }

    #[test]
    fn the_start_of_a_segment_has_its_preroll_and_the_speech_asked_for() {
        let mut s = Segmenter::default();
        feed(&mut s, SILENCE, 100);
        for _ in 0..50 {
            s.push_heard(&[1; FRAME], SPEECH);
        }
        let segment = feed(&mut s, SILENCE, END_SILENCE_FRAMES).remove(0);
        let start = segment.first(30);
        let speech = start.iter().filter(|&&sample| sample == 1).count();
        assert!(speech >= 30 * FRAME, "{} frames", speech / FRAME);
        assert!(start.len() < segment.samples.len());
        assert_eq!(segment.first(1000), segment.samples);
    }

    #[test]
    fn a_short_pause_doesnt_split_a_segment() {
        let mut s = Segmenter::default();
        feed(&mut s, SPEECH, 20);
        assert!(feed(&mut s, SILENCE, END_SILENCE_FRAMES - 1).is_empty());
        feed(&mut s, SPEECH, 20);
        let segments = feed(&mut s, SILENCE, END_SILENCE_FRAMES);
        assert_eq!(segments.len(), 1);
        assert_eq!(
            segments[0].speech,
            FRAME_DURATION * (20 + END_SILENCE_FRAMES - 1 + 20)
        );
    }

    #[test]
    fn each_silence_makes_one_pause() {
        let mut s = Segmenter::default();
        assert_eq!(pauses(&mut s, SPEECH, 20), 0);
        assert_eq!(pauses(&mut s, SILENCE, EARLY_SILENCE_FRAMES - 1), 0);
        assert_eq!(pauses(&mut s, SPEECH, 5), 0);
        assert_eq!(pauses(&mut s, SILENCE, 10), 1);
        assert_eq!(pauses(&mut s, SPEECH, 5), 0);
        assert_eq!(pauses(&mut s, SILENCE, 10), 1);
    }

    #[test]
    fn fading_speech_pauses_a_segment_but_doesnt_end_it() {
        let mut s = Segmenter::default();
        feed(&mut s, SPEECH, 20);
        assert_eq!(pauses(&mut s, FADING, EARLY_SILENCE_FRAMES), 1);
        assert!(feed(&mut s, FADING, END_SILENCE_FRAMES).is_empty());
    }

    #[test]
    fn a_segment_right_after_another_has_the_silence_between_them() {
        let mut s = Segmenter::default();
        feed(&mut s, SPEECH, 10);
        feed(&mut s, SILENCE, END_SILENCE_FRAMES);
        let (_, segment) = s.push_heard(&[0; FRAME], SPEECH).unwrap();
        assert_eq!(segment.samples.len(), PREROLL_FRAMES * FRAME);
    }

    #[test]
    fn endless_speech_is_cut() {
        let mut s = Segmenter::default();
        let segments = feed(&mut s, SPEECH, MAX_FRAMES + 10);
        assert_eq!(segments.len(), 1);
        assert_eq!(segments[0].speech, FRAME_DURATION * MAX_FRAMES);
    }

    #[test]
    fn a_command_is_neither_a_noise_nor_a_conversation() {
        let length = |ms| {
            Segment {
                samples: vec![],
                preroll: 0,
                speech: Duration::from_millis(ms),
            }
            .length()
        };
        assert_eq!(length(100), Length::Noise);
        assert_eq!(length(800), Length::Command);
        assert_eq!(length(3500), Length::Conversation);
    }
}
