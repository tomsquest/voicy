use std::collections::VecDeque;
use std::ops::Range;
use std::time::Duration;

use crate::sound::{FRAME, FRAME_DURATION, Frame, SAMPLE_RATE};

/// 48 ms. From 32 to 96 ms, voicy errs as much.
const EARLY_SILENCE_FRAMES: u32 = 3;
const EARLY_SILENCE: Duration = FRAME_DURATION.saturating_mul(EARLY_SILENCE_FRAMES);
/// 112 ms, to ask about an unsure command. On the author's recordings, another command
/// was then obeyed after 2 questions of 129; at 48 ms, after 12 of 141: "kit c", of
/// "kit claude", passes for "kit code".
const LONG_PAUSE_FRAMES: u32 = 7;
/// 304 ms. Shorter cuts a command in two at a pause in it; longer hears no better.
const END_SILENCE_FRAMES: u32 = 19;
const END_SILENCE: Duration = FRAME_DURATION.saturating_mul(END_SILENCE_FRAMES);
/// Shorter speech is a noise: a click, a cough.
pub const SHORTEST_COMMAND: Duration = Duration::from_millis(200);
/// 3 s, as a noise may lengthen a command. Longer speech is conversation.
pub const LONGEST_COMMAND: Duration = FRAME_DURATION.saturating_mul(LONGEST_COMMAND_FRAMES);
const LONGEST_COMMAND_FRAMES: u32 = 188;
/// 750 ms, between two sounds of the author's: "kit close" right after a noise, 552 ms into
/// the speech; the "quitte" of "ne me quitte pas", which passes for "kit code", after 972.
const LATEST_COMMAND_START: usize = SAMPLE_RATE as usize * 3 / 4;
/// 300 ms, as 200 ms lost the start of "passe sur".
const PREROLL_FRAMES: usize = 19;
const MAX_SEGMENT_FRAMES: u32 = 1875; // 30 s
pub const LONGEST_COMMAND_SEGMENT_FRAMES: usize =
    PREROLL_FRAMES + (LONGEST_COMMAND_FRAMES + END_SILENCE_FRAMES) as usize;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Moment {
    Speech,
    Quiet,
    /// Once per silence: a command may be over.
    Pause,
    LongPause,
    End,
}

impl Moment {
    pub fn silence(self) -> Duration {
        match self {
            Self::Speech | Self::Quiet => Duration::ZERO,
            Self::Pause => EARLY_SILENCE,
            Self::LongPause => FRAME_DURATION * LONG_PAUSE_FRAMES,
            Self::End => END_SILENCE,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Length {
    Noise,
    Command,
    Conversation,
}

#[derive(Clone)]
pub struct Segment {
    /// With pre-roll and trailing silence.
    pub samples: Vec<i16>,
    pub preroll: usize,
    pub speech: Duration,
}

impl Segment {
    pub fn spoken(&self) -> Range<usize> {
        // Whole frames: they fit.
        let samples = self.speech.as_millis() / FRAME_DURATION.as_millis() * FRAME as u128;
        self.preroll..self.preroll + usize::try_from(samples).unwrap_or(0)
    }

    pub fn opens_with(&self, said: &Range<usize>) -> bool {
        said.start <= self.preroll + LATEST_COMMAND_START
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

    pub fn start(&self) -> &[i16] {
        self.first(LONGEST_COMMAND_FRAMES)
    }

    fn first(&self, frames: u32) -> &[i16] {
        // The longest pre-roll: it may have been shorter.
        let samples = (PREROLL_FRAMES + frames as usize) * FRAME;
        &self.samples[..self.samples.len().min(samples)]
    }
}

#[derive(Default)]
pub struct Segmenter {
    detector: earshot::Detector,
    preroll: VecDeque<Frame>,
    current: Option<Current>,
    frame: u32,
}

struct Current {
    segment: Segment,
    start: u32,
    last_speech: u32,
    ended: bool,
}

impl Segmenter {
    pub fn push(&mut self, frame: &Frame) -> Option<(Moment, &Segment)> {
        let voice = self.detector.predict(&frame[..]).is_voice();
        self.push_heard(frame, voice)
    }

    fn push_heard(&mut self, frame: &Frame, voice: bool) -> Option<(Moment, &Segment)> {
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
            if !voice {
                return None;
            }
            self.current = Some(Current {
                segment: Segment {
                    samples: self.preroll.iter().flatten().copied().collect(),
                    preroll: (self.preroll.len() - 1) * FRAME,
                    speech: Duration::ZERO,
                },
                start: now,
                last_speech: now,
                ended: false,
            });
        }

        let current = self.current.as_mut()?;
        if voice {
            current.last_speech = now;
            self.preroll.clear();
        }
        let end = current.last_speech + 1;
        current.segment.speech = FRAME_DURATION * (end - current.start);
        let quiet = now - current.last_speech;
        current.ended =
            quiet >= END_SILENCE_FRAMES || now + 1 - current.start >= MAX_SEGMENT_FRAMES;
        let moment = if current.ended {
            Moment::End
        } else if quiet == 0 {
            Moment::Speech
        } else if quiet == EARLY_SILENCE_FRAMES {
            Moment::Pause
        } else if quiet == LONG_PAUSE_FRAMES {
            Moment::LongPause
        } else {
            Moment::Quiet
        };
        Some((moment, &current.segment))
    }
}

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

    const VOICE: bool = true;
    const SILENCE: bool = false;

    fn feed(segmenter: &mut Segmenter, voice: bool, n: u32) -> Vec<Segment> {
        (0..n)
            .filter_map(|_| match segmenter.push_heard(&[0; FRAME], voice)? {
                (Moment::End, segment) => Some(segment.clone()),
                _ => None,
            })
            .collect()
    }

    fn count(segmenter: &mut Segmenter, moment: Moment, voice: bool, n: u32) -> usize {
        (0..n)
            .filter_map(|_| Some(segmenter.push_heard(&[0; FRAME], voice)?.0))
            .filter(|&other| other == moment)
            .count()
    }

    fn pauses(segmenter: &mut Segmenter, voice: bool, n: u32) -> usize {
        count(segmenter, Moment::Pause, voice, n)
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
        assert!(feed(&mut s, VOICE, 50).is_empty());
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
            s.push_heard(&[1; FRAME], VOICE);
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
        feed(&mut s, VOICE, 20);
        assert!(feed(&mut s, SILENCE, END_SILENCE_FRAMES - 1).is_empty());
        feed(&mut s, VOICE, 20);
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
        assert_eq!(pauses(&mut s, VOICE, 20), 0);
        assert_eq!(pauses(&mut s, SILENCE, EARLY_SILENCE_FRAMES - 1), 0);
        assert_eq!(pauses(&mut s, VOICE, 5), 0);
        assert_eq!(pauses(&mut s, SILENCE, 10), 1);
        assert_eq!(pauses(&mut s, VOICE, 5), 0);
        assert_eq!(pauses(&mut s, SILENCE, 10), 1);
    }

    #[test]
    fn a_pause_that_lasts_makes_one_long_pause() {
        let mut s = Segmenter::default();
        let long_pauses = |s: &mut _, voice, n| count(s, Moment::LongPause, voice, n);
        for _ in 0..2 {
            assert_eq!(long_pauses(&mut s, VOICE, 20), 0);
            assert_eq!(long_pauses(&mut s, SILENCE, LONG_PAUSE_FRAMES - 1), 0);
            assert_eq!(long_pauses(&mut s, SILENCE, 5), 1);
        }
    }

    #[test]
    fn a_segment_right_after_another_has_the_silence_between_them() {
        let mut s = Segmenter::default();
        feed(&mut s, VOICE, 10);
        feed(&mut s, SILENCE, END_SILENCE_FRAMES);
        let (_, segment) = s.push_heard(&[0; FRAME], VOICE).unwrap();
        assert_eq!(segment.samples.len(), PREROLL_FRAMES * FRAME);
    }

    #[test]
    fn endless_speech_is_cut() {
        let mut s = Segmenter::default();
        let segments = feed(&mut s, VOICE, MAX_SEGMENT_FRAMES + 10);
        assert_eq!(segments.len(), 1);
        assert_eq!(segments[0].speech, FRAME_DURATION * MAX_SEGMENT_FRAMES);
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
