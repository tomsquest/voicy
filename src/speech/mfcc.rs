//! Kaldi's MFCC: the shape of a sound's spectrum, every 10 ms.

use std::f32::consts::PI;
use std::path::Path;

use super::acoustic::{FEATURES, Features};
use super::kaldi::Read;
use crate::math::dot;
use crate::math::fourier::{Band, Fourier};
use crate::sys::files;

const RATE: f32 = 16_000.0;
/// 25 ms, every 10 ms.
const FRAME: usize = 400;
pub const SHIFT: usize = 160;
const SIZE: usize = FRAME.next_power_of_two();

pub struct Mfcc {
    window: Vec<f32>,
    bands: Vec<Band>,
    cosines: Vec<f32>,
    fourier: Fourier,
}

#[expect(clippy::cast_precision_loss, reason = "small integers")]
impl Mfcc {
    pub fn read(config: &Path) -> Read<Self> {
        let text = files::read(config)?;
        let hz = |option: &str| {
            (text.lines())
                .find_map(|line| line.trim().strip_prefix(option)?.parse::<f32>().ok())
                .ok_or_else(|| files::at(config)(format!("no {option}")))
        };
        let (lowest, highest) = (hz("--low-freq=")?, hz("--high-freq=")?);
        // Kaldi counts it down from half the rate.
        let highest = if highest > 0.0 {
            highest
        } else {
            RATE / 2.0 + highest
        };
        Ok(Self::new(lowest, highest))
    }

    fn new(lowest_hz: f32, highest_hz: f32) -> Self {
        let turn = |i: usize| 2.0 * PI * i as f32 / (FRAME - 1) as f32;
        let window = (0..FRAME)
            .map(|i| (0.5 - 0.5 * turn(i).cos()).powf(0.85))
            .collect();
        let mel = |hz: f32| 1127.0 * (1.0 + hz / 700.0).ln();
        let (low, high) = (mel(lowest_hz), mel(highest_hz));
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

    pub fn frames<'a>(&'a self, samples: &'a [f32]) -> impl Iterator<Item = Features> + 'a {
        (samples.windows(FRAME).step_by(SHIFT)).map(|frame| self.frame(frame))
    }

    fn frame(&self, samples: &[f32]) -> Features {
        let mean = samples.iter().sum::<f32>() / samples.len() as f32;
        let mut before = samples[0] - mean;
        let windowed = samples.iter().zip(&self.window).map(|(sample, window)| {
            let sample = sample - mean;
            // Pre-emphasis.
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
