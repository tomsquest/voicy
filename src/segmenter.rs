//! Cut a stream of frames into speech segments, from per-frame speech probabilities.

use std::collections::VecDeque;
use std::time::Duration;

pub const SAMPLE_RATE: u32 = 16_000;
/// Samples in a frame: what earshot expects, 16 ms at 16 kHz.
pub const FRAME: usize = 256;
pub const FRAME_DURATION: Duration = Duration::from_millis(16);

pub type Frame = [i16; FRAME];

/// A segment starts on a frame at least this likely to be speech...
const START: f32 = 0.5;
/// ...and ends after `end_silence` frames below this.
const END: f32 = 0.35;
/// Frames kept from before the start: 300 ms, as 200 ms lost the start of "passe sur".
const PREROLL_FRAMES: usize = 19;
/// A segment this long ends even without silence.
const MAX_FRAMES: u32 = 1875; // 30 s
/// Frames in the longest segment, pre-roll included.
pub const LONGEST: usize = PREROLL_FRAMES + MAX_FRAMES as usize;

pub struct Segment {
    /// 16 kHz mono, with pre-roll and trailing silence.
    pub samples: Vec<i16>,
    /// From the first to the last speech frame.
    pub speech: Duration,
    /// Silence since the previous segment ended; `None` for the first one.
    pub gap_before: Option<Duration>,
}

/// Hysteresis on the speech probability, frame by frame.
pub struct Segmenter {
    /// Frames of silence that end a segment.
    end_silence: u32,
    preroll: VecDeque<Frame>,
    current: Option<Current>,
    /// Index of the next frame.
    frame: u32,
    /// Frame after the previous segment's last speech frame.
    last_end: Option<u32>,
}

struct Current {
    samples: Vec<i16>,
    start: u32,
    last_speech: u32,
}

impl Segmenter {
    /// Segments end after `end_silence`, rounded up to whole frames.
    pub fn new(end_silence: Duration) -> Self {
        let frames = end_silence.as_micros().div_ceil(FRAME_DURATION.as_micros());
        Self {
            end_silence: u32::try_from(frames).unwrap_or(u32::MAX).max(1),
            preroll: VecDeque::with_capacity(PREROLL_FRAMES),
            current: None,
            frame: 0,
            last_end: None,
        }
    }

    /// The silence that ends a segment, in whole frames.
    pub fn end_silence(&self) -> Duration {
        FRAME_DURATION * self.end_silence
    }

    /// Feeds one frame; returns a segment when one just ended.
    pub fn push(&mut self, frame: &Frame, speech_prob: f32) -> Option<Segment> {
        let now = self.frame;
        self.frame += 1;

        let Some(current) = &mut self.current else {
            if self.preroll.len() == PREROLL_FRAMES {
                self.preroll.pop_front();
            }
            self.preroll.push_back(*frame);
            if speech_prob >= START {
                self.current = Some(Current {
                    samples: self.preroll.drain(..).flatten().collect(),
                    start: now,
                    last_speech: now,
                });
            }
            return None;
        };

        current.samples.extend_from_slice(frame);
        if speech_prob >= END {
            current.last_speech = now;
        }
        let (silent_frames, frames) = (now - current.last_speech, now + 1 - current.start);
        if silent_frames < self.end_silence && frames < MAX_FRAMES {
            return None;
        }

        let current = self.current.take()?;
        let end = current.last_speech + 1;
        let gap_before = self
            .last_end
            .map(|last| FRAME_DURATION * (current.start - last));
        self.last_end = Some(end);
        Some(Segment {
            samples: current.samples,
            speech: FRAME_DURATION * (end - current.start),
            gap_before,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const END_SILENCE_FRAMES: u32 = 25;
    const SPEECH: f32 = 0.9;
    const SILENCE: f32 = 0.0;

    fn segmenter() -> Segmenter {
        Segmenter::new(FRAME_DURATION * END_SILENCE_FRAMES)
    }

    /// Feeds `n` frames of probability `prob`; returns the segments that ended.
    fn feed(segmenter: &mut Segmenter, prob: f32, n: u32) -> Vec<Segment> {
        (0..n)
            .filter_map(|_| segmenter.push(&[0; FRAME], prob))
            .collect()
    }

    #[test]
    fn silence_makes_no_segment() {
        let mut s = segmenter();
        assert!(feed(&mut s, SILENCE, 500).is_empty());
    }

    #[test]
    fn speech_then_silence_makes_one_segment() {
        let mut s = segmenter();
        assert!(feed(&mut s, SILENCE, 100).is_empty());
        assert!(feed(&mut s, SPEECH, 50).is_empty());
        let segments = feed(&mut s, SILENCE, END_SILENCE_FRAMES);
        assert_eq!(segments.len(), 1);
        let segment = &segments[0];
        assert_eq!(segment.speech, FRAME_DURATION * 50);
        assert_eq!(segment.gap_before, None);
        // pre-roll, the start frame included, then speech and silence
        let frames = PREROLL_FRAMES + 49 + usize::try_from(END_SILENCE_FRAMES).unwrap();
        assert_eq!(segment.samples.len(), frames * FRAME);
    }

    #[test]
    fn a_short_pause_doesnt_split_a_segment() {
        let mut s = segmenter();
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
    fn the_second_segment_knows_the_gap_before_it() {
        let mut s = segmenter();
        feed(&mut s, SPEECH, 10);
        feed(&mut s, SILENCE, END_SILENCE_FRAMES);
        feed(&mut s, SILENCE, 30);
        feed(&mut s, SPEECH, 10);
        let segments = feed(&mut s, SILENCE, END_SILENCE_FRAMES);
        assert_eq!(
            segments[0].gap_before,
            Some(FRAME_DURATION * (END_SILENCE_FRAMES + 30))
        );
    }

    #[test]
    fn end_silence_is_rounded_up_to_frames() {
        let s = Segmenter::new(Duration::from_millis(250));
        assert_eq!(s.end_silence(), Duration::from_millis(256));
        assert_eq!(Segmenter::new(Duration::from_millis(1)).end_silence, 1);
    }

    #[test]
    fn endless_speech_is_cut() {
        let mut s = segmenter();
        let segments = feed(&mut s, SPEECH, MAX_FRAMES + 10);
        assert_eq!(segments.len(), 1);
        assert_eq!(segments[0].speech, FRAME_DURATION * MAX_FRAMES);
    }
}
