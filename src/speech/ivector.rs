//! Kaldi's i-vector: how the voice and the microphone sound, for the acoustic
//! network to hear past it. Made from the last commands.

use std::path::Path;

use super::acoustic::{FEATURES, Features};
use super::kaldi::{Read, Reader, numbers};
use crate::math::{add, dot};
use crate::sys::files;

const N: usize = FEATURES;
/// Frames on each side of one that say what it sounds like.
const AROUND: usize = 3;
/// How many of the sounds nearest to a frame count, and how much at least.
const NEAREST: usize = 5;
const MIN_SHARE: f32 = 0.025;
/// Frames in a row say nearly the same: each counts for less.
const SCALE: f32 = 0.1;
/// Past this count of frames, the average voice counts as much as at it.
const MOST: f32 = 100.0;
/// What is left of the speeches before, after each one.
const KEPT: f32 = 0.9;
/// How many frames of any speech the mean of a speech's features counts.
const USUAL_FRAMES: f32 = 200.0;

pub struct Extractor {
    /// From the frames around one to what it sounds like: rows of weights, then
    /// a bias.
    projection: Vec<f32>,
    /// The mean of any speech's features.
    usual: Features,
    sounds: Vec<Sound>,
    /// The first value of an average voice's i-vector.
    average: f32,
}

/// A Gaussian: one of the sounds there are.
struct Sound {
    constant: f32,
    /// Its mean by its precision, and its precision.
    means: Vec<f32>,
    precisions: Vec<f32>,
    /// How a frame of it changes the equations of the i-vector.
    linear: Vec<f32>,
    quadratic: Triangle,
}

/// The lower half of a symmetric matrix, row after row: the other says the same.
type Triangle = Vec<f32>;

/// Where a row of a [`Triangle`] starts.
const fn row(i: usize) -> usize {
    i * (i + 1) / 2
}

/// The equations whose solution is the i-vector, given the speeches so far.
#[derive(Clone)]
pub struct Adaptation {
    linear: [f32; N],
    quadratic: Triangle,
    count: f32,
    /// The i-vector itself.
    pub voice: Features,
}

impl Extractor {
    /// From the model's `ivector` directory.
    pub fn read(dir: &Path) -> Read<Self> {
        let projection = Reader::of_value(&files::read_bytes(&dir.join("final.mat"))?).table()?;
        let stats = numbers(&dir.join("global_cmvn.stats"))?;
        if projection.cols != (2 * AROUND + 1) * N + 1 || stats.len() <= N {
            return Err("the model's i-vectors are of another size".into());
        }
        let gaussians = files::read_bytes(&dir.join("final.dubm"))?;
        let gaussians = &mut Reader::new(&gaussians);
        let constants = gaussians.table_at("<GCONSTS>")?;
        let means = gaussians.table_at("<MEANS_INVVARS>")?;
        let precisions = gaussians.table_at("<INV_VARS>")?;
        let extractor = files::read_bytes(&dir.join("final.ie"))?;
        let extractor = &mut Reader::new(&extractor);
        extractor.seek("<M>")?;
        let changes: Vec<_> = (0..extractor.sized()?)
            .map(|_| extractor.table())
            .collect::<Read<_>>()?;
        extractor.seek("<SigmaInv>")?;
        let sounds = changes
            .iter()
            .zip(means.values.chunks(N).zip(precisions.values.chunks(N)))
            .zip(constants.values)
            .map(|((change, (means, precisions)), constant)| {
                let precision = unpacked(&extractor.table()?.values);
                let linear = product(&precision, &change.values);
                Ok(Sound {
                    constant,
                    means: means.to_vec(),
                    precisions: precisions.to_vec(),
                    quadratic: lower_half(&product(&transposed(&change.values), &linear)),
                    linear,
                })
            })
            .collect::<Read<_>>()?;
        extractor.seek("<IvectorOffset>")?;
        let [_width] = extractor.bytes()?;
        Ok(Self {
            projection: projection.values,
            usual: std::array::from_fn(|i| stats[i] / stats[N]),
            sounds,
            average: extractor.double()?,
        })
    }

    /// Before any speech: an average voice.
    pub fn start(&self) -> Adaptation {
        let mut start = Adaptation {
            linear: [0.0; N],
            quadratic: vec![0.0; row(N)],
            count: 0.0,
            voice: [0.0; N],
        };
        start.add_average(1.0, self.average);
        start.voice = self.solved(&start);
        start
    }

    /// Takes one more speech into account.
    pub fn adapt(&self, to: &mut Adaptation, speech: &[Features]) {
        if speech.is_empty() {
            return;
        }
        to.count *= KEPT;
        for x in to.linear.iter_mut().chain(&mut to.quadratic) {
            *x *= KEPT;
        }
        to.add_average(1.0 - KEPT, self.average);

        #[expect(clippy::cast_precision_loss, reason = "at most 30 s")]
        let frames = speech.len() as f32;
        let mean: Features = std::array::from_fn(|i| {
            let sum: f32 = speech.iter().map(|frame| frame[i]).sum();
            (sum + USUAL_FRAMES * self.usual[i]) / (frames + USUAL_FRAMES)
        });
        for i in 0..speech.len() {
            let sound = self.projected(speech, i, &mean);
            let raw = self.projected(speech, i, &[0.0; N]);
            for (share, sound) in self.nearest(&sound) {
                let share = share * SCALE;
                for (x, row) in raw.iter().zip(sound.linear.chunks(N)) {
                    add(&mut to.linear, x * share, row);
                }
                add(&mut to.quadratic, share, &sound.quadratic);
                let before = to.count.max(MOST);
                to.count += share;
                to.add_average((to.count.max(MOST) - before) / MOST, self.average);
            }
        }
        to.voice = self.solved(to);
    }

    fn projected(&self, speech: &[Features], at: usize, mean: &Features) -> Features {
        let mut around = [0.0; (2 * AROUND + 1) * N + 1];
        around[(2 * AROUND + 1) * N] = 1.0;
        for (i, values) in around.as_chunks_mut::<N>().0.iter_mut().enumerate() {
            let frame = &speech[(at + i).saturating_sub(AROUND).min(speech.len() - 1)];
            for ((value, x), mean) in values.iter_mut().zip(frame).zip(mean) {
                *value = x - mean;
            }
        }
        let mut rows = self.projection.chunks_exact(around.len());
        std::array::from_fn(|_| rows.next().map_or(0.0, |row| dot(row, &around)))
    }

    /// The sounds a frame may be, and how likely each is.
    fn nearest(&self, frame: &Features) -> Vec<(f32, &Sound)> {
        let squares = frame.map(|x| x * x);
        let mut nearest: Vec<_> = (self.sounds.iter())
            .map(|sound| {
                let near = dot(frame, &sound.means) - 0.5 * dot(&squares, &sound.precisions);
                (sound.constant + near, sound)
            })
            .collect();
        nearest.sort_unstable_by(|a, b| b.0.total_cmp(&a.0));
        nearest.truncate(NEAREST);
        let best = nearest[0].0;
        for (near, _) in &mut nearest {
            *near = (*near - best).exp();
        }
        for min in [0.0, MIN_SHARE] {
            let sum: f32 = nearest.iter().map(|sound| sound.0).sum();
            nearest.retain_mut(|(share, _)| {
                *share /= sum;
                *share >= min
            });
        }
        let sum: f32 = nearest.iter().map(|sound| sound.0).sum();
        nearest
            .iter()
            .map(|(share, sound)| (share / sum, *sound))
            .collect()
    }

    /// The solution of the equations.
    fn solved(&self, adaptation: &Adaptation) -> Features {
        // Cholesky's decomposition, then a triangle at a time.
        let mut l = adaptation.quadratic.clone();
        for i in 0..N {
            for j in 0..=i {
                let sum = l[row(i) + j] - dot(&l[row(i)..][..j], &l[row(j)..][..j]);
                l[row(i) + j] = if i == j {
                    sum.sqrt()
                } else {
                    sum / l[row(j) + j]
                };
            }
        }
        let mut x = adaptation.linear;
        for i in 0..N {
            x[i] = (x[i] - dot(&l[row(i)..][..i], &x[..i])) / l[row(i) + i];
        }
        for i in (0..N).rev() {
            let sum: f32 = (i + 1..N).map(|k| l[row(k) + i] * x[k]).sum();
            x[i] = (x[i] - sum) / l[row(i) + i];
        }
        x[0] -= self.average;
        x
    }
}

impl Adaptation {
    fn add_average(&mut self, count: f32, average: f32) {
        self.linear[0] += count * average;
        for i in 0..N {
            self.quadratic[row(i) + i] += count;
        }
    }
}

/// `a * b`, both square.
fn product(a: &[f32], b: &[f32]) -> Vec<f32> {
    let mut product = vec![0.0; N * N];
    for (row, a) in product.chunks_mut(N).zip(a.chunks(N)) {
        for (&a, b) in a.iter().zip(b.chunks(N)) {
            add(row, a, b);
        }
    }
    product
}

fn transposed(a: &[f32]) -> Vec<f32> {
    (0..N * N).map(|i| a[i % N * N + i / N]).collect()
}

fn lower_half(a: &[f32]) -> Triangle {
    let rows: Vec<_> = (0..N).map(|i| &a[i * N..][..=i]).collect();
    rows.concat()
}

/// The whole symmetric matrix.
fn unpacked(triangle: &Triangle) -> Vec<f32> {
    let at = |i: usize, j: usize| triangle[row(i.max(j)) + i.min(j)];
    (0..N * N).map(|i| at(i / N, i % N)).collect()
}
