//! Matrices of 8-bit weights: reading them from memory is what takes the time,
//! and they are 4 times smaller than floats, for the same result.

use super::kaldi::Table;

pub struct Matrix {
    cols: usize,
    weights: Vec<i8>,
    /// What a weight of each row is worth.
    scales: Vec<f32>,
}

impl From<Table> for Matrix {
    #[expect(clippy::cast_possible_truncation, reason = "within -127..=127")]
    fn from(Table { cols, values }: Table) -> Self {
        let mut weights = Vec::with_capacity(values.len());
        let scales = values
            .chunks(cols)
            .map(|row| {
                let scale = largest(row).max(f32::MIN_POSITIVE) / 127.0;
                weights.extend(row.iter().map(|x| (x / scale).round() as i8));
                scale
            })
            .collect();
        Self {
            cols,
            weights,
            scales,
        }
    }
}

impl Matrix {
    /// `self * x`
    pub fn times(&self, x: &[f32]) -> Vec<f32> {
        #[cfg(target_arch = "x86_64")]
        if is_x86_feature_detected!("avx2") {
            // SAFETY: the CPU has AVX2.
            return unsafe { self.times_avx2(x) };
        }
        self.times_by(weighed, x)
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    fn times_avx2(&self, x: &[f32]) -> Vec<f32> {
        self.times_by(|row, x| weighed_avx2(row, x), x)
    }

    #[inline(always)]
    #[expect(clippy::inline_always, reason = "for times_avx2 to compile it anew")]
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_precision_loss,
        reason = "x is scaled to fit"
    )]
    fn times_by(&self, weighed: impl Fn(&[i8], &[i16]) -> i32, x: &[f32]) -> Vec<f32> {
        assert_eq!(x.len(), self.cols);
        // On 16 bits, or less for the sum of a row to fit in 32.
        let most = (i32::MAX as f32 / 128.0 / x.len() as f32).min(32767.0);
        let scale = largest(x).max(f32::MIN_POSITIVE) / most;
        // By 32 bits, faster.
        let x: Vec<i16> = x.iter().map(|x| (x / scale) as i32 as i16).collect();
        let rows = self.weights.chunks_exact(self.cols).zip(&self.scales);
        rows.map(|(row, row_scale)| weighed(row, &x) as f32 * row_scale * scale)
            .collect()
    }
}

/// The sum of `x`, weighed by `row`.
fn weighed(row: &[i8], x: &[i16]) -> i32 {
    (row.iter().zip(x))
        .map(|(&w, &x)| i32::from(w) * i32::from(x))
        .sum()
}

/// The same, 16 at once: the compiler does 8. Nearly all of voicy's time is here.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
fn weighed_avx2(row: &[i8], x: &[i16]) -> i32 {
    use std::arch::x86_64::{
        _mm_loadu_si128, _mm256_add_epi32, _mm256_cvtepi8_epi16, _mm256_loadu_si256,
        _mm256_madd_epi16, _mm256_setzero_si256, _mm256_storeu_si256,
    };
    let ((rows, row), (xs, x)) = (row.as_chunks::<16>(), x.as_chunks::<16>());
    let mut sums = _mm256_setzero_si256();
    for (row, x) in rows.iter().zip(xs) {
        // SAFETY: each is an array of 16, as long as what is read.
        let (row, x) = unsafe {
            (
                _mm_loadu_si128(row.as_ptr().cast()),
                _mm256_loadu_si256(x.as_ptr().cast()),
            )
        };
        sums = _mm256_add_epi32(sums, _mm256_madd_epi16(_mm256_cvtepi8_epi16(row), x));
    }
    let mut each = [0; 8];
    // SAFETY: it is as long as what is written.
    unsafe { _mm256_storeu_si256(each.as_mut_ptr().cast(), sums) };
    each.iter().sum::<i32>() + weighed(row, x)
}

#[inline(always)]
#[expect(clippy::inline_always, reason = "for times_avx2 to compile it anew")]
fn largest(values: &[f32]) -> f32 {
    values.iter().fold(0.0, |most, x| most.max(x.abs()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::dot;

    #[test]
    #[expect(clippy::cast_precision_loss, reason = "small integers")]
    fn eight_bits_are_nearly_as_good_as_floats() {
        let (rows, cols) = (5, 1000);
        let wave = |i: usize| (i as f32 * 0.7).sin() * (1.0 + (i % 13) as f32);
        let values: Vec<f32> = (0..rows * cols).map(wave).collect();
        let x: Vec<f32> = (0..cols).map(|i| wave(i * 3 + 1)).collect();
        let exact = values.chunks(cols).map(|row| dot(row, &x));
        let exact: Vec<f32> = exact.collect();
        let matrix = Matrix::from(Table { cols, values });
        let y = matrix.times(&x);
        assert_eq!(y, matrix.times_by(weighed, &x), "whatever the CPU");
        // The error, against the largest result possible.
        let most: f32 = x.iter().map(|x| x.abs() * 14.0).sum();
        for (y, exact) in y.iter().zip(exact) {
            assert!((y - exact).abs() < 0.002 * most, "{y}, not {exact}");
        }
    }

    #[test]
    fn nothing_times_nothing() {
        let zeros = Table {
            cols: 2,
            values: vec![0.0; 4],
        };
        let y = Matrix::from(zeros).times(&[0.0; 2]);
        assert!(y.iter().all(|y| y.abs() < f32::MIN_POSITIVE));
    }
}
