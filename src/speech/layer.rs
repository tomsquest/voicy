//! The layers the acoustic network is made of.

use super::kaldi::{Read, Reader};
use super::matrix::Matrix;
use crate::math::add;

/// Has each of its values average 0, and vary by 1.
pub struct Norm {
    means: Vec<f32>,
    scales: Vec<f32>,
}

impl Norm {
    pub fn read(model: &mut Reader, name: &str) -> Read<Self> {
        component(model, name)?;
        let means = model.table_at("<StatsMean>")?.values;
        let variances = model.table_at("<StatsVar>")?.values;
        let scales = variances.iter().map(|v| (v + 1e-3).powf(-0.5)).collect();
        Ok(Self { means, scales })
    }

    pub fn apply(&self, x: &mut [f32]) {
        for ((x, mean), scale) in x.iter_mut().zip(&self.means).zip(&self.scales) {
            *x = (*x - mean) * scale;
        }
    }
}

/// `weights * x + biases`
pub struct Affine {
    weights: Matrix,
    biases: Vec<f32>,
}

impl Affine {
    pub fn read(model: &mut Reader, name: &str) -> Read<Self> {
        Ok(Self {
            weights: linear(model, name, "<LinearParams>")?,
            biases: model.table_at("<BiasParams>")?.values,
        })
    }

    pub fn times(&self, x: &[f32]) -> Vec<f32> {
        let mut y = self.weights.times(x);
        add(&mut y, 1.0, &self.biases);
        y
    }
}

/// An affine layer, whose negative results count as 0, normalized.
pub struct Relu {
    affine: Affine,
    norm: Norm,
}

impl Relu {
    pub fn read(model: &mut Reader, affine: &str, norm: &str) -> Read<Self> {
        Ok(Self {
            affine: Affine::read(model, affine)?,
            norm: Norm::read(model, norm)?,
        })
    }

    pub fn times(&self, x: &[f32]) -> Vec<f32> {
        let mut y = self.affine.times(x);
        for y in &mut y {
            *y = y.max(0.0);
        }
        self.norm.apply(&mut y);
        y
    }
}

/// The `weights` of a layer without biases.
pub fn linear(model: &mut Reader, name: &str, weights: &str) -> Read<Matrix> {
    component(model, name)?;
    Ok(model.table_at(weights)?.into())
}

fn component(model: &mut Reader, name: &str) -> Read<()> {
    model.seek(&format!("<ComponentName> {name}"))
}
