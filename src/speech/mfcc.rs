//! What the network sees of a sound: Kaldi's MFCC, the shape of its spectrum
//! every 10 ms.

use std::f32::consts::PI;

use super::acoustic::{FEATURES, Features};
use crate::math::dot;
use crate::math::fourier::{Band, Fourier};

const RATE: f32 = 16_000.0;
/// Samples in a frame, and from one to the next: 25 and 10 ms.
const FRAME: usize = 400;
pub const SHIFT: usize = 160;
/// For the Fourier transform.
const SIZE: usize = FRAME.next_power_of_two();
/// The bands are between these, in Hz.
const LOWEST: f32 = 40.0;
const HIGHEST: f32 = 7800.0;

pub struct Mfcc {
    window: Vec<f32>,
    bands: Vec<Band>,
    /// From the bands' energies to the features.
    cosines: Vec<f32>,
    fourier: Fourier,
}

#[expect(clippy::cast_precision_loss, reason = "small integers")]
impl Mfcc {
    pub fn new() -> Self {
        let turn = |i: usize| 2.0 * PI * i as f32 / (FRAME - 1) as f32;
        let window = (0..FRAME)
            .map(|i| (0.5 - 0.5 * turn(i).cos()).powf(0.85))
            .collect();
        let mel = |hz: f32| 1127.0 * (1.0 + hz / 700.0).ln();
        let (low, high) = (mel(LOWEST), mel(HIGHEST));
        let step = (high - low) / (FEATURES + 1) as f32;
        let bands = (0..FEATURES)
            .map(|band| {
                let start = low + band as f32 * step;
                Band::new((0..SIZE / 2).map(|bin| {
                    let steps = (mel(bin as f32 * RATE / SIZE as f32) - start) / step;
                    steps.min(2.0 - steps)
                }))
            })
            .collect();
        let cosines = (0..FEATURES)
            .flat_map(|k| {
                let lifter = 1.0 + 11.0 * (PI * k as f32 / 22.0).sin();
                let norm = (if k == 0 { 1.0 } else { 2.0 } / FEATURES as f32).sqrt();
                (0..FEATURES).map(move |band| {
                    lifter * norm * (PI / FEATURES as f32 * (band as f32 + 0.5) * k as f32).cos()
                })
            })
            .collect();
        Self {
            window,
            bands,
            cosines,
            fourier: Fourier::new(SIZE),
        }
    }

    /// The features of each frame of `samples`.
    pub fn frames<'a>(&'a self, samples: &'a [f32]) -> impl Iterator<Item = Features> + 'a {
        (samples.windows(FRAME).step_by(SHIFT)).map(|frame| self.frame(frame))
    }

    fn frame(&self, samples: &[f32]) -> Features {
        let mean = samples.iter().sum::<f32>() / samples.len() as f32;
        let mut before = samples[0] - mean;
        let windowed = samples.iter().zip(&self.window).map(|(sample, window)| {
            let sample = sample - mean;
            // Louder high frequencies.
            let louder = (sample - 0.97 * before) * window;
            before = sample;
            louder
        });
        let spectrum = self.fourier.bins(windowed);
        let bands: Features = std::array::from_fn(|band| {
            self.bands[band]
                .power(&spectrum, 0.0)
                .max(f32::EPSILON)
                .ln()
        });
        std::array::from_fn(|k| dot(&self.cosines[k * FEATURES..][..FEATURES], &bands))
    }
}
