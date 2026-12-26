//! The layers of a network that sees a sound as an image: bands of channels, each a row
//! of values over time.

use crate::math::{add, dot};

/// Values computed at once, on 3 registers of 8.
const WIDE: usize = 24;
/// Rows computed at once.
const TALL: usize = 4;

pub const MAX_STRIDE: usize = 4;

pub struct Rows {
    pub width: usize,
    pub values: Vec<f32>,
}

impl Rows {
    pub fn zeros(rows: usize, width: usize) -> Self {
        Self {
            width,
            values: vec![0.0; rows * width],
        }
    }

    pub fn iter(&self) -> std::slice::ChunksExact<'_, f32> {
        self.values.chunks_exact(self.width)
    }

    pub fn iter_mut(&mut self) -> std::slice::ChunksExactMut<'_, f32> {
        self.values.chunks_exact_mut(self.width)
    }

    pub fn add(&mut self, other: &Self) {
        add(&mut self.values, 1.0, &other.values);
    }

    pub fn repeated(self, times: usize) -> Self {
        if times == 1 {
            return self;
        }
        let mut values = vec![0.0; self.values.len() * times];
        for (values, x) in values.chunks_exact_mut(times).zip(self.values) {
            values.fill(x);
        }
        Self {
            width: self.width * times,
            values,
        }
    }
}

pub struct Scale {
    pub scales: Vec<f32>,
    pub shifts: Vec<f32>,
}

impl Scale {
    pub fn apply(&self, x: &mut Rows) {
        self.apply_to(x, |x| x);
    }

    pub fn relu_then_apply(&self, x: &mut Rows) {
        self.apply_to(x, |x| x.max(0.0));
    }

    fn apply_to(&self, x: &mut Rows, first: impl Fn(f32) -> f32) {
        let scales = self.scales.iter().zip(&self.shifts).cycle();
        for (row, (scale, shift)) in x.iter_mut().zip(scales) {
            for x in row {
                *x = first(*x) * scale + shift;
            }
        }
    }

    /// Into the layer before, to compute both at once.
    pub fn fold(&self, weights: &mut [f32], biases: &mut [f32]) {
        let from = weights.len() / biases.len();
        let scales = self.scales.iter().zip(&self.shifts);
        for ((weights, bias), (scale, shift)) in
            weights.chunks_exact_mut(from).zip(biases).zip(scales)
        {
            for weight in weights {
                *weight *= scale;
            }
            *bias = *bias * scale + shift;
        }
    }
}

pub struct Linear {
    /// For each `TALL` rows made, and each row of the band.
    weights: Vec<[f32; TALL]>,
    biases: Vec<f32>,
    from: usize,
}

impl Linear {
    pub fn new(from: usize, weights: &[f32], biases: Vec<f32>) -> Self {
        let weights = weights
            .chunks_exact(TALL * from)
            .flat_map(|rows| {
                (0..from).map(move |i| std::array::from_fn(|row| rows[row * from + i]))
            })
            .collect();
        Self {
            weights,
            biases,
            from,
        }
    }

    pub fn apply(&self, x: &Rows) -> Rows {
        #[cfg(target_arch = "x86_64")]
        if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
            // SAFETY: the CPU has both.
            return unsafe { self.apply_avx2(x) };
        }
        self.apply_any::<false>(x)
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2,fma")]
    fn apply_avx2(&self, x: &Rows) -> Rows {
        self.apply_any::<true>(x)
    }

    #[inline(always)]
    #[expect(clippy::inline_always, reason = "for apply_avx2 to compile it anew")]
    fn apply_any<const FMA: bool>(&self, x: &Rows) -> Rows {
        let width = x.width;
        let made = self.biases.len();
        let mut y = Rows::zeros(x.values.len() / width / self.from * made, width);
        let bands = x.values.chunks_exact(self.from * width);
        let mut part = vec![[0.0; WIDE]; self.from];
        for (band, y) in bands.zip(y.values.chunks_exact_mut(made * width)) {
            for start in (0..width).step_by(WIDE) {
                let end = width.min(start + WIDE);
                for (part, row) in part.iter_mut().zip(band.chunks_exact(width)) {
                    part[..end - start].copy_from_slice(&row[start..end]);
                }
                let rows = self.weights.chunks_exact(self.from);
                let rows = rows.zip(self.biases.as_chunks::<TALL>().0);
                for ((weights, biases), y) in rows.zip(y.chunks_exact_mut(TALL * width)) {
                    let sums = sums::<FMA>(biases, weights, &part);
                    for (sums, y) in sums.iter().zip(y.chunks_exact_mut(width)) {
                        y[start..end].copy_from_slice(&sums[..end - start]);
                    }
                }
            }
        }
        y
    }
}

/// Each row has its own variable, for the compiler to keep the sums in registers.
#[inline(always)]
#[expect(clippy::inline_always, reason = "for the callers' instructions")]
fn sums<const FMA: bool>(
    biases: &[f32; TALL],
    weights: &[[f32; TALL]],
    x: &[[f32; WIDE]],
) -> [[f32; WIDE]; TALL] {
    let [mut row1, mut row2, mut row3, mut row4] = biases.map(|bias| [bias; WIDE]);
    for (weights, x) in weights.iter().zip(x) {
        for i in 0..WIDE {
            row1[i] = plus::<FMA>(row1[i], weights[0], x[i]);
        }
        for i in 0..WIDE {
            row2[i] = plus::<FMA>(row2[i], weights[1], x[i]);
        }
        for i in 0..WIDE {
            row3[i] = plus::<FMA>(row3[i], weights[2], x[i]);
        }
        for i in 0..WIDE {
            row4[i] = plus::<FMA>(row4[i], weights[3], x[i]);
        }
    }
    [row1, row2, row3, row4]
}

#[inline(always)]
#[expect(clippy::inline_always, reason = "for the callers' instructions")]
fn plus<const FMA: bool>(sum: f32, a: f32, b: f32) -> f32 {
    if FMA { a.mul_add(b, sum) } else { sum + a * b }
}

/// Times looked at together: the network looks at a multiple of these, less one.
const TAPS: usize = 4;

pub struct DepthwiseConv {
    /// For each channel, band, and `TAPS` times.
    weights: Vec<[f32; TAPS]>,
    biases: Vec<f32>,
    bands: usize,
    times: usize,
}

impl DepthwiseConv {
    pub fn new(bands: usize, weights: &[f32], biases: Vec<f32>) -> Self {
        let times = weights.len() / biases.len() / bands;
        let weights = weights
            .chunks_exact(times)
            .flat_map(|times| times.chunks(TAPS))
            .map(|some| std::array::from_fn(|i| some.get(i).copied().unwrap_or(0.0)))
            .collect();
        Self {
            weights,
            biases,
            bands,
            times,
        }
    }

    pub fn apply(&self, x: &Rows) -> Rows {
        #[cfg(target_arch = "x86_64")]
        if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
            // SAFETY: the CPU has both.
            return unsafe { self.apply_avx2(x) };
        }
        self.apply_any::<false>(x)
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2,fma")]
    fn apply_avx2(&self, x: &Rows) -> Rows {
        self.apply_any::<true>(x)
    }

    #[inline(always)]
    #[expect(clippy::inline_always, reason = "for apply_avx2 to compile it anew")]
    fn apply_any<const FMA: bool>(&self, x: &Rows) -> Rows {
        let width = x.width;
        let channels = self.biases.len();
        let bands = x.values.len() / width / channels;
        let mut y = Rows::zeros(bands * channels, width);
        let padded = width + self.times.next_multiple_of(TAPS);
        let mut channel = vec![0.0; (bands + self.bands - 1) * padded];
        let each = self.times.div_ceil(TAPS);
        let weights = self.weights.chunks_exact(self.bands * each);
        for (i, (weights, bias)) in weights.zip(&self.biases).enumerate() {
            for band in 0..bands {
                let row = &x.values[(band * channels + i) * width..][..width];
                let start = (self.bands / 2 + band) * padded + self.times / 2;
                channel[start..][..width].copy_from_slice(row);
            }
            for band in 0..bands {
                let y = &mut y.values[(band * channels + i) * width..][..width];
                y.fill(*bias);
                for (near, weights) in weights.chunks_exact(each).enumerate() {
                    let row = &channel[(band + near) * padded..][..padded];
                    for (row, [a, b, c, d]) in
                        row.windows(width + TAPS - 1).step_by(TAPS).zip(weights)
                    {
                        for (y, x) in y.iter_mut().zip(row.windows(TAPS)) {
                            let y1 = plus::<FMA>(*y, *a, x[0]);
                            let y2 = plus::<FMA>(y1, *b, x[1]);
                            let y3 = plus::<FMA>(y2, *c, x[2]);
                            *y = plus::<FMA>(y3, *d, x[3]);
                        }
                    }
                }
            }
        }
        y
    }
}

/// Depthwise too: each channel is made from a single one.
pub struct StridedConv {
    /// For each channel made, band and time.
    pub weights: Vec<f32>,
    pub biases: Vec<f32>,
    pub from: usize,
    pub bands: usize,
}

impl StridedConv {
    pub fn apply(&self, x: &Rows) -> Rows {
        // A loop for each, far faster.
        match self.weights.len() / self.biases.len() / self.bands {
            1 => self.over::<1>(x),
            2 => self.over::<2>(x),
            _ => self.over::<MAX_STRIDE>(x),
        }
    }

    fn over<const T: usize>(&self, x: &Rows) -> Rows {
        let made = self.biases.len();
        let each = made / self.from;
        let bands = x.values.len() / x.width / self.from / self.bands;
        let mut y = Rows::zeros(bands * made, x.width / T);
        for (i, y) in y.iter_mut().enumerate() {
            let (band, channel) = (i / made, i % made);
            y.fill(self.biases[channel]);
            let weights = &self.weights[channel * self.bands * T..];
            let weights = weights.as_chunks::<T>().0.iter().take(self.bands);
            for (near, weights) in weights.enumerate() {
                let row = (band * self.bands + near) * self.from + channel / each;
                let row = &x.values[row * x.width..][..x.width];
                for (y, x) in y.iter_mut().zip(row.as_chunks::<T>().0) {
                    *y += dot(x, weights);
                }
            }
        }
        y
    }
}

pub struct LayerNorm(pub Scale);

impl LayerNorm {
    pub fn apply(&self, x: &mut Rows) {
        let channels = self.0.scales.len();
        #[expect(clippy::cast_precision_loss, reason = "at most 48")]
        let count = channels as f32;
        let width = x.width;
        for band in x.values.chunks_exact_mut(channels * width) {
            let mut means = vec![0.0; width];
            for row in band.chunks_exact(width) {
                for (mean, x) in means.iter_mut().zip(row) {
                    *mean += x / count;
                }
            }
            let mut variances = vec![0.0; width];
            for row in band.chunks_exact(width) {
                for ((variance, x), mean) in variances.iter_mut().zip(row).zip(&means) {
                    *variance += (x - mean).powi(2) / count;
                }
            }
            let scales = self.0.scales.iter().zip(&self.0.shifts);
            for (row, (scale, shift)) in band.chunks_exact_mut(width).zip(scales) {
                for ((x, mean), variance) in row.iter_mut().zip(&means).zip(&variances) {
                    *x = (*x - mean) / (variance + 1e-6).sqrt() * scale + shift;
                }
            }
        }
    }
}

pub fn softmax(logs: &mut [f32]) {
    let most = logs.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    for x in &mut *logs {
        *x = (*x - most).exp();
    }
    let sum: f32 = logs.iter().sum();
    for x in logs {
        *x /= sum;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[expect(clippy::cast_precision_loss, reason = "small integers")]
    fn waves(count: usize) -> Vec<f32> {
        (0..count).map(|i| (i as f32 * 0.7).sin()).collect()
    }

    fn assert_near(a: &Rows, b: impl Fn(usize, usize) -> f32) {
        for (i, row) in a.iter().enumerate() {
            for (time, value) in row.iter().enumerate() {
                assert!((value - b(i, time)).abs() < 1e-3, "row {i}, time {time}");
            }
        }
    }

    const WIDTH: usize = WIDE + 7;
    fn image() -> Rows {
        Rows {
            width: WIDTH,
            values: waves(8 * WIDTH),
        }
    }

    #[test]
    fn linear_weighs_the_channels_of_each_band() {
        let (x, weights) = (image(), waves(4 * 8));
        let linear = Linear::new(4, &weights, waves(8));
        let expected = |row: usize, time: usize| {
            let (band, made) = (row / 8, row % 8);
            let from =
                (0..4).map(|i| weights[made * 4 + i] * x.values[(band * 4 + i) * WIDTH + time]);
            from.sum::<f32>() + waves(8)[made]
        };
        assert_near(&linear.apply(&x), expected);
        assert_near(&linear.apply_any::<false>(&x), expected);
    }

    #[test]
    fn depthwise_conv_weighs_the_bands_and_times_around() {
        let (x, weights) = (image(), waves(4 * 3 * 7));
        let conv = DepthwiseConv::new(3, &weights, waves(4));
        let expected = |row: usize, time: usize| {
            let (band, channel) = (row / 4, row % 4);
            let mut sum = waves(4)[channel];
            for (i, weight) in weights[channel * 21..][..21].iter().enumerate() {
                let (band, time) = (band + i / 7, time + i % 7);
                if (1..3).contains(&band) && (3..WIDTH + 3).contains(&time) {
                    sum += weight * x.values[((band - 1) * 4 + channel) * WIDTH + time - 3];
                }
            }
            sum
        };
        assert_near(&conv.apply(&x), expected);
        assert_near(&conv.apply_any::<false>(&x), expected);
    }
}
