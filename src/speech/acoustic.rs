//! Vosk's small French network: from the features of a sound to how likely each
//! part of each phone is, every 30 ms. Its layers look ahead: 140 ms in all.

use std::collections::VecDeque;

use super::kaldi::{Read, Reader};
use super::layer::{Affine, Norm, Relu, linear};
use super::matrix::Matrix;
use crate::math::add;

/// Features in a frame, and values in an i-vector.
pub const FEATURES: usize = 40;
pub type Features = [f32; FEATURES];

/// Frames of 10 ms for one output.
pub const STEP: usize = 3;
/// Frames it needs after the one an output is about.
pub const AHEAD: usize = 14;
/// Frames that an output depends on, before its own.
const BEFORE: usize = 27;

/// Whether each layer also looks at the frame before its own, and the one after.
const LOOKS: [(bool, bool); 11] = [
    (true, true),
    (true, true),
    (true, true),
    (false, false),
    (true, true),
    (true, true),
    (true, true),
    (true, false),
    (true, false),
    (true, false),
    (true, false),
];
/// The first layers run on each frame, the others on one in [`STEP`].
const ON_EACH: usize = 3;
/// How much of its input each layer adds to its result.
const BYPASS: f32 = 0.75;

pub struct Acoustic {
    deltas: Norm,
    first: Relu,
    layers: Vec<(Matrix, Relu)>,
    narrow: Matrix,
    wide: Relu,
    narrow_again: (Matrix, Norm),
    output: Affine,
}

/// What the network remembers of the sound so far.
#[derive(Clone, Default)]
pub struct Memory {
    features: VecDeque<Features>,
    /// Each layer's last input, and its narrow form.
    layers: [(Vec<f32>, Vec<f32>); LOOKS.len()],
    /// Frames taken, those made up before the first included.
    frames: usize,
}

impl Acoustic {
    pub fn read(model: &[u8]) -> Read<Self> {
        let model = &mut Reader::new(model);
        // The names come first in the layers' wiring.
        model.seek("<NumComponents>")?;
        Ok(Self {
            deltas: Norm::read(model, "delta")?,
            first: Relu::read(model, "tdnn1.affine", "tdnn1.batchnorm")?,
            layers: (2..=12)
                .map(|i| {
                    let name = |part| format!("tdnnf{i}.{part}");
                    let narrow = linear(model, &name("linear"), "<LinearParams>")?;
                    let wide = Relu::read(model, &name("affine"), &name("batchnorm"))?;
                    Ok((narrow, wide))
                })
                .collect::<Read<_>>()?,
            narrow: linear(model, "prefinal-l", "<Params>")?,
            wide: Relu::read(model, "prefinal-chain.affine", "prefinal-chain.batchnorm1")?,
            narrow_again: (
                linear(model, "prefinal-chain.linear", "<Params>")?,
                Norm::read(model, "prefinal-chain.batchnorm2")?,
            ),
            output: Affine::read(model, "output.affine")?,
        })
    }

    /// Takes the next 10 ms, in this `voice`. Returns the scores of the frame
    /// [`AHEAD`] frames earlier, for one in [`STEP`].
    pub fn hear(
        &self,
        memory: &mut Memory,
        features: &Features,
        voice: &Features,
    ) -> Option<Vec<f32>> {
        if memory.frames == 0 {
            // As if the first frame had lasted.
            for _ in 0..BEFORE {
                self.next(memory, features, voice);
            }
        }
        self.next(memory, features, voice)
    }

    fn next(&self, memory: &mut Memory, features: &Features, voice: &Features) -> Option<Vec<f32>> {
        memory.frames += 1;
        memory.features.push_back(*features);
        if memory.features.len() < 5 {
            return None;
        }
        let near = |i: usize, k: usize| memory.features[i][k];
        let mut x = [0.0; 3 * FEATURES];
        for k in 0..FEATURES {
            x[k] = near(2, k);
            x[FEATURES + k] = near(3, k) - near(1, k);
            x[2 * FEATURES + k] = near(0, k) + near(4, k) - 2.0 * near(2, k);
        }
        memory.features.pop_front();
        self.deltas.apply(&mut x);
        let mut x = self.first.times(&[&x[..], voice].concat());
        for i in 0..LOOKS.len() {
            // The frame to score is then the first, or a multiple of STEP later:
            // BEFORE + AHEAD + 1 is one too.
            if i == ON_EACH && !memory.frames.is_multiple_of(STEP) {
                return None;
            }
            x = self.layer(i, x, &mut memory.layers[i]);
        }
        // About a frame made up. What follows remembers nothing.
        if memory.frames <= BEFORE + AHEAD {
            return None;
        }
        let x = self.wide.times(&self.narrow.times(&x));
        let mut x = self.narrow_again.0.times(&x);
        self.narrow_again.1.apply(&mut x);
        Some(self.output.times(&x))
    }

    /// A layer that looks after its frame is one frame late.
    fn layer(&self, i: usize, x: Vec<f32>, past: &mut (Vec<f32>, Vec<f32>)) -> Vec<f32> {
        let ((narrow, wide), (before, after)) = (&self.layers[i], LOOKS[i]);
        if past.0.is_empty() {
            past.0 = vec![0.0; x.len()];
        }
        let low = if before {
            narrow.times(&[&past.0[..], &x].concat())
        } else {
            narrow.times(&x)
        };
        if past.1.is_empty() {
            past.1 = vec![0.0; low.len()];
        }
        let mut y = if after {
            wide.times(&[&past.1[..], &low].concat())
        } else {
            wide.times(&low)
        };
        add(&mut y, BYPASS, if after { &past.0 } else { &x });
        *past = (x, low);
        y
    }
}
