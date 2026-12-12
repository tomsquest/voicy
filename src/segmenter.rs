//! Cut a stream of frames into speech segments, from per-frame speech probabilities.

use std::collections::VecDeque;

pub const SAMPLE_RATE: u32 = 16_000;
pub const FRAME: usize = 256; // what earshot expects: 16 ms at 16 kHz
pub const FRAME_SECS: f32 = FRAME as f32 / SAMPLE_RATE as f32;

pub struct Segment {
    /// 16 kHz mono, with pre-roll and trailing silence.
    pub samples: Vec<i16>,
    /// First to last speech frame.
    pub speech_secs: f32,
    /// Silence since the previous segment ended (infinite for the first one).
    pub gap_before: f32,
}

/// Hysteresis on the speech probability: a segment starts when it reaches
/// `START` and ends after `END_SILENCE` seconds below `END`.
pub struct Segmenter {
    preroll: VecDeque<[i16; FRAME]>,
    current: Option<Current>,
    frame_index: usize,
    last_end: f32,
}

struct Current {
    samples: Vec<i16>,
    start: f32,
    last_speech: f32,
    silent_frames: usize,
}

const START: f32 = 0.5;
const END: f32 = 0.35;
const END_SILENCE: f32 = 0.4;
const PREROLL: f32 = 0.3; // 0.2 s lost the start of "passe sur ..."
const MAX_SECS: f32 = 30.0;

fn frames(secs: f32) -> usize {
    (secs / FRAME_SECS).round() as usize
}

impl Segmenter {
    pub fn new() -> Self {
        Self {
            preroll: VecDeque::with_capacity(frames(PREROLL)),
            current: None,
            frame_index: 0,
            last_end: f32::NEG_INFINITY,
        }
    }

    /// Feed one frame; returns a segment when one just ended.
    pub fn push(&mut self, frame: &[i16; FRAME], speech_prob: f32) -> Option<Segment> {
        let now = self.frame_index as f32 * FRAME_SECS;
        self.frame_index += 1;

        let Some(current) = &mut self.current else {
            if self.preroll.len() == frames(PREROLL) {
                self.preroll.pop_front();
            }
            self.preroll.push_back(*frame);
            if speech_prob >= START {
                let samples = self.preroll.drain(..).flatten().collect();
                self.current = Some(Current {
                    samples,
                    start: now,
                    last_speech: now,
                    silent_frames: 0,
                });
            }
            return None;
        };

        current.samples.extend_from_slice(frame);
        if speech_prob >= END {
            current.silent_frames = 0;
            current.last_speech = now;
        } else {
            current.silent_frames += 1;
        }
        if current.silent_frames < frames(END_SILENCE)
            && current.samples.len() < frames(MAX_SECS) * FRAME
        {
            return None;
        }
        let current = self.current.take()?;
        let end = current.last_speech + FRAME_SECS;
        let gap_before = current.start - self.last_end;
        self.last_end = end;
        Some(Segment {
            samples: current.samples,
            speech_secs: end - current.start,
            gap_before,
        })
    }
}
