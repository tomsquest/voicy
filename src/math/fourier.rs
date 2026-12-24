//! The Fourier transform, of a power of two samples.

use std::f32::consts::PI;

/// Real and imaginary parts.
pub type Bins = Vec<(f32, f32)>;

/// How loud a bin is.
pub fn power((re, im): (f32, f32)) -> f32 {
    re * re + im * im
}

/// Bins heard as one, each by its weight.
pub struct Band {
    first: usize,
    /// From the first bin with any.
    weights: Vec<f32>,
}

impl Band {
    /// From the weight of each bin.
    pub fn new(weights: impl Iterator<Item = f32>) -> Self {
        let mut weights = weights
            .enumerate()
            .filter(|weight| weight.1 > 0.0)
            .peekable();
        Self {
            first: weights.peek().map_or(0, |weight| weight.0),
            weights: weights.map(|weight| weight.1).collect(),
        }
    }

    /// Its power in a spectrum, where that of each bin is at least `least`.
    pub fn power(&self, bins: &Bins, least: f32) -> f32 {
        (self.weights.iter().zip(&bins[self.first..]))
            .map(|(weight, &bin)| weight * power(bin).max(least))
            .sum()
    }
}

pub struct Fourier {
    size: usize,
    /// The first half turn, clockwise.
    twiddles: Bins,
}

impl Fourier {
    #[expect(clippy::cast_precision_loss, reason = "small integers")]
    pub fn new(size: usize) -> Self {
        let turn = |i: usize| 2.0 * PI * i as f32 / size as f32;
        let twiddles = (0..size / 2)
            .map(|i| (turn(i).cos(), -turn(i).sin()))
            .collect();
        Self { size, twiddles }
    }

    /// The bins of `samples`, zeros after them.
    pub fn bins(&self, samples: impl Iterator<Item = f32>) -> Bins {
        let mut bins: Bins = samples.map(|sample| (sample, 0.0)).collect();
        bins.resize(self.size, (0.0, 0.0));
        self.transform(&mut bins);
        bins
    }

    /// The samples that have the first half of `bins`, and the one in the middle.
    #[expect(clippy::cast_precision_loss, reason = "small integers")]
    pub fn samples(&self, mut bins: Bins) -> impl Iterator<Item = f32> {
        // Backwards is forwards, of the conjugate.
        for k in 1..self.size / 2 {
            bins[self.size - k] = bins[k];
            bins[k].1 = -bins[k].1;
        }
        self.transform(&mut bins);
        let size = self.size as f32;
        bins.into_iter().map(move |bin| bin.0 / size)
    }

    fn transform(&self, x: &mut [(f32, f32)]) {
        let bits = self.size.trailing_zeros();
        for i in 0..self.size {
            let j = i.reverse_bits() >> (usize::BITS - bits);
            if i < j {
                x.swap(i, j);
            }
        }
        let mut half = 1;
        while half < self.size {
            let stride = self.twiddles.len() / half;
            for block in x.chunks_exact_mut(2 * half) {
                let (a, b) = block.split_at_mut(half);
                let twiddles = self.twiddles.iter().step_by(stride);
                for ((a, b), (cos, sin)) in a.iter_mut().zip(b).zip(twiddles) {
                    let (re, im) = (b.0 * cos - b.1 * sin, b.0 * sin + b.1 * cos);
                    *b = (a.0 - re, a.1 - im);
                    *a = (a.0 + re, a.1 + im);
                }
            }
            half *= 2;
        }
    }
}
