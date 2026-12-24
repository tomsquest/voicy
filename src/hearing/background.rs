//! The noise that is there all along, as a fan's: tells how loud it is, and takes
//! it off a speech.

use std::collections::VecDeque;
use std::f32::consts::PI;

use crate::math::fourier::{Bins, Fourier, power};
use crate::sound::{FRAME, Frame};

/// Samples in a window: two frames, each window half over the next.
const SIZE: usize = 2 * FRAME;
const BINS: usize = FRAME + 1;
/// Under it, 300 Hz, the hum of a room says nothing of how well speech is heard.
const HUM: usize = 10;
/// The noise is what never stopped in the last 4 blocks of 400 ms: speech has
/// gaps that long, a fan has none.
const BLOCKS: usize = 4;
const BLOCK_FRAMES: usize = 25;
/// The least power of a noise is under its mean.
const MEAN_OVER_LEAST: f32 = 1.5;
/// What is left of the noise, in amplitude: -15 dB. With none, speech sounds odd.
const LEFT: f32 = 0.18;
/// How much of a window's speech is guessed from the one before.
const STEADY: f32 = 0.92;
/// Speech less than this many times as loud as the noise, 13 dB, is hard to hear.
const LOUD: f32 = 21.0;

type Powers = [f32; BINS];

pub struct Background {
    fourier: Fourier,
    window: Vec<f32>,
    before: Frame,
    /// Of the last windows, smoothed.
    power: Powers,
    /// The least of it in each of the last blocks.
    least: VecDeque<Powers>,
    /// Frames in the last block.
    frames: usize,
}

impl Default for Background {
    #[expect(clippy::cast_precision_loss, reason = "small integers")]
    fn default() -> Self {
        // Applied before and after: their squares add up to 1.
        let window = (0..SIZE)
            .map(|i| (PI * i as f32 / SIZE as f32).sin())
            .collect();
        Self {
            fourier: Fourier::new(SIZE),
            window,
            before: [0; FRAME],
            power: [0.0; BINS],
            least: VecDeque::new(),
            frames: 0,
        }
    }
}

impl Background {
    /// Takes the next frame, speech or not.
    pub fn hear(&mut self, frame: &Frame) {
        let window = [self.before, *frame].concat();
        self.before = *frame;
        // A muted microphone says nothing of the room.
        if frame.iter().all(|&sample| sample == 0) {
            return;
        }
        let power = powers(&self.bins(&window));
        if self.least.is_empty() {
            self.power = power;
        }
        for (smooth, power) in self.power.iter_mut().zip(power) {
            *smooth += 0.15 * (power - *smooth);
        }
        if self.least.is_empty() || self.frames == BLOCK_FRAMES {
            self.frames = 0;
            self.least.push_back(self.power);
            if self.least.len() > BLOCKS {
                self.least.pop_front();
            }
        }
        self.frames += 1;
        if let Some(least) = self.least.back_mut() {
            for (least, power) in least.iter_mut().zip(self.power) {
                *least = least.min(power);
            }
        }
    }

    /// Whether it is loud next to `speech`.
    pub fn is_loud_behind(&self, speech: &[i16]) -> bool {
        let above_hum = |powers: Powers| powers[HUM..].iter().sum::<f32>();
        let windows = speech.as_chunks::<SIZE>().0;
        #[expect(clippy::cast_precision_loss, reason = "a few hundreds")]
        let count = windows.len() as f32;
        let speech: f32 = windows
            .iter()
            .map(|w| above_hum(powers(&self.bins(w))))
            .sum();
        speech < LOUD * count * above_hum(self.noise())
    }

    /// `speech` without it.
    pub fn taken_off(&self, speech: &[i16]) -> Vec<i16> {
        let noise = self.noise();
        // Each sample is in two windows, the first and the last ones too.
        let around = [0; FRAME];
        let padded = [&around, speech, &around, &around].concat();
        let mut cleaned = vec![0.0; padded.len()];
        // The speech over the noise, in the window before.
        let mut before = [0.0; BINS];
        for (start, window) in padded.windows(SIZE).step_by(FRAME).enumerate() {
            let mut bins = self.bins(window);
            let powers = powers(&bins);
            for (k, bin) in bins.iter_mut().enumerate().take(BINS) {
                let ratio = powers[k] / noise[k].max(1.0);
                let speech = STEADY * before[k] + (1.0 - STEADY) * (ratio - 1.0).max(0.0);
                let gain = (speech / (1.0 + speech)).max(LEFT);
                before[k] = gain * gain * ratio;
                *bin = (bin.0 * gain, bin.1 * gain);
            }
            let samples = self.fourier.samples(bins);
            let cleaned = &mut cleaned[start * FRAME..];
            for ((cleaned, sample), weight) in cleaned.iter_mut().zip(samples).zip(&self.window) {
                *cleaned += sample * weight;
            }
        }
        #[expect(clippy::cast_possible_truncation, reason = "clipped by the cast")]
        cleaned[FRAME..][..speech.len()]
            .iter()
            .map(|sample| sample.round() as i16)
            .collect()
    }

    fn noise(&self) -> Powers {
        std::array::from_fn(|k| {
            let least = self.least.iter().map(|powers| powers[k]);
            least.reduce(f32::min).unwrap_or(0.0) * MEAN_OVER_LEAST
        })
    }

    fn bins(&self, window: &[i16]) -> Bins {
        let samples = window.iter().map(|&sample| f32::from(sample));
        self.fourier.bins(
            samples
                .zip(&self.window)
                .map(|(sample, weight)| sample * weight),
        )
    }
}

fn powers(bins: &Bins) -> Powers {
    std::array::from_fn(|k| power(bins[k]))
}

#[cfg(test)]
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    reason = "small numbers"
)]
mod tests {
    use super::*;

    /// A second of hiss, as loud as asked: the same one each time.
    fn hiss(loudness: f32) -> Vec<Frame> {
        let mut seed = 1_u32;
        let mut sample = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            f32::from(i16::from_ne_bytes([(seed >> 16) as u8, (seed >> 24) as u8])) / 32768.0
        };
        (0..62)
            .map(|_| std::array::from_fn(|_| (sample() * loudness) as i16))
            .collect()
    }

    /// A second of a note, in the hiss.
    fn note(hiss: &[Frame]) -> Vec<i16> {
        (hiss.iter().flatten().enumerate())
            .map(|(i, sample)| sample + (3000.0 * (i as f32 * 0.4).sin()) as i16)
            .collect()
    }

    fn power(samples: &[i16]) -> f32 {
        let squares = samples.iter().map(|&s| f32::from(s) * f32::from(s));
        squares.sum::<f32>() / samples.len() as f32
    }

    fn after(noise: &[Frame]) -> Background {
        let mut background = Background::default();
        for frame in noise {
            background.hear(frame);
        }
        background
    }

    #[test]
    fn a_constant_noise_is_taken_off_and_speech_is_left() {
        let noise = hiss(1500.0);
        let background = after(&noise);
        let left = background.taken_off(&noise.concat());
        assert_eq!(left.len(), noise.len() * FRAME);
        let ratio = power(&left) / power(&noise.concat());
        assert!(ratio < 0.25, "{ratio}");
        let speech = note(&noise);
        let ratio = power(&background.taken_off(&speech)) / power(&note(&hiss(0.0)));
        assert!((0.8..1.2).contains(&ratio), "{ratio}");
    }

    #[test]
    fn a_noise_is_loud_or_not_next_to_speech() {
        assert!(after(&hiss(3000.0)).is_loud_behind(&note(&hiss(3000.0))));
        assert!(!after(&hiss(300.0)).is_loud_behind(&note(&hiss(300.0))));
        // Before anything was heard, and with the microphone muted.
        assert!(!after(&[]).is_loud_behind(&note(&hiss(0.0))));
        assert!(!after(&hiss(0.0)).is_loud_behind(&note(&hiss(0.0))));
    }

    #[test]
    fn speech_is_not_the_noise() {
        let mut background = after(&hiss(300.0));
        for frame in note(&hiss(300.0)).as_chunks::<FRAME>().0 {
            background.hear(frame);
        }
        assert!(!background.is_loud_behind(&note(&hiss(300.0))));
    }
}
