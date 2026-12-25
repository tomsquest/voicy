pub mod fourier;

pub fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(a, b)| a * b).sum()
}

pub fn add(sum: &mut [f32], times: f32, values: &[f32]) {
    for (sum, x) in sum.iter_mut().zip(values) {
        *sum += times * x;
    }
}
