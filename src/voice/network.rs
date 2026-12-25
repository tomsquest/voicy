//! `ReDimNet2` B0, by Palabra.ai.

use std::f32::consts::PI;
use std::path::Path;

use super::image::{
    DepthwiseConv, LayerNorm, Linear, MAX_STRIDE, Rows, Scale, StridedConv, softmax,
};
use crate::download::Download;
use crate::math::fourier::{Band, Fourier};
use crate::math::{add, dot};
use crate::sys::files;

type Read<T> = Result<T, String>;

/// `PyTorch` saves its networks in zips.
const WEIGHTS: Download = Download {
    name: "b0-vox2-lm",
    extension: "pt",
    site: "https://github.com/PalabraAI/redimnet2/releases/download/v1.0.0",
    sha256: "4b5a8c00f813ab0d92fc81ea7c504475d8201bed608fb2c6aaba65be723e9c61",
};

const BANDS: usize = 72;
/// At first: a layer that halves the bands doubles their channels.
const CHANNELS: usize = 12;
const ROWS: usize = BANDS * CHANNELS;
const LAST_CHANNELS: usize = 64;
const WEIGHING: usize = 128;
const PRINT: usize = 192;

/// 25 ms, every 10 ms.
const FRAME: usize = 400;
const SHIFT: usize = 160;
/// 0.2 s: less is too short to tell.
const LEAST_FRAMES: usize = 20;

/// What a stage makes of the image: bands made into one, times made into one,
/// blocks, channels while in the blocks, and fewer rows to look along time.
struct Shape {
    bands: usize,
    times: usize,
    blocks: usize,
    wider: usize,
    thinner: usize,
}

const STAGES: [Shape; 6] = [
    shape(1, 1, 2, 2, 36),
    shape(2, 1, 3, 1, 36),
    shape(1, 2, 4, 1, 36),
    shape(2, 2, 5, 1, 36),
    shape(1, 4, 4, 1, 18),
    shape(2, 4, 3, 1, 18),
];
const fn shape(bands: usize, times: usize, blocks: usize, wider: usize, thinner: usize) -> Shape {
    Shape {
        bands,
        times,
        blocks,
        wider,
        thinner,
    }
}

pub struct Network {
    window: Vec<f32>,
    fourier: Fourier,
    bands: Vec<Band>,
    stem: DepthwiseConv,
    stem_norm: LayerNorm,
    stages: Vec<Stage>,
    blend: Blend,
    head: Linear,
    weigh: Linear,
    /// The same, from the averages and spreads.
    weigh_all: Linear,
    weights: Linear,
    pooled: Scale,
    print: Linear,
}

#[expect(clippy::cast_precision_loss, reason = "at most a few seconds")]
impl Network {
    pub fn load() -> Read<Self> {
        let dir = &WEIGHTS.fetched()?;
        let model = &mut Weights { dir, next: 0 };
        // From one channel: each of the others sees the same.
        let stem = model.take(CHANNELS * 9)?;
        let stem = DepthwiseConv::new(3, &stem, model.take(CHANNELS)?);
        let stem_norm = model.layer_norm(CHANNELS)?;
        let mut channels = CHANNELS;
        let stages = (STAGES.iter().enumerate())
            .map(|(i, shape)| {
                let stage = Stage::read(model, i + 1, channels, shape)?;
                channels *= shape.bands;
                Ok(stage)
            })
            .collect::<Read<_>>()?;
        let blend = Blend::read(model, STAGES.len() + 1)?;
        let head = model.linear(channels, LAST_CHANNELS)?;
        // Skips the filter of the high frequencies, and the Fourier transform.
        model.next += 3;
        let bins = 256;
        // Bin by bin, unlike the others.
        let bins_weights = model.take(bins * BANDS)?;
        let bands = (0..BANDS)
            .map(|band| Band::new(bins_weights[band..].iter().step_by(BANDS).copied()))
            .collect();
        let rows = ROWS / channels * LAST_CHANNELS;
        let weigh = model.take(WEIGHING * 3 * rows)?;
        let part = |columns: std::ops::Range<usize>| -> Vec<f32> {
            (weigh.chunks_exact(3 * rows))
                .flat_map(|row| &row[columns.clone()])
                .copied()
                .collect()
        };
        let biases = model.take(WEIGHING)?;
        Ok(Self {
            window: (0..FRAME)
                .map(|i| 0.54 - 0.46 * (2.0 * PI * i as f32 / (FRAME - 1) as f32).cos())
                .collect(),
            fourier: Fourier::new(2 * bins),
            bands,
            stem,
            stem_norm,
            stages,
            blend,
            head,
            weigh: Linear::new(rows, &part(0..rows), biases),
            weigh_all: Linear::new(2 * rows, &part(rows..3 * rows), vec![0.0; WEIGHING]),
            weights: model.linear(WEIGHING, rows)?,
            pooled: model.batch_norm(2 * rows, 1e-5)?,
            print: model.linear(2 * rows, PRINT)?,
        })
    }

    pub fn print(&self, samples: &[i16]) -> Option<Vec<f32>> {
        let image = self.image(samples)?;
        let channels: Vec<_> = image.iter().flat_map(|band| [band; CHANNELS]).collect();
        let image = Rows {
            width: image.width,
            values: channels.concat(),
        };
        let mut x = self.stem.apply(&image);
        self.stem_norm.apply(&mut x);
        let mut seen = vec![x];
        for stage in &self.stages {
            seen.push(stage.apply(&seen));
        }
        let x = self.head.apply(&self.blend.apply(&seen));
        Some(self.pooled(&by_channel(&x, LAST_CHANNELS)))
    }

    /// In log power, around each band's average.
    fn image(&self, samples: &[i16]) -> Option<Rows> {
        const AROUND: usize = SHIFT / 2;
        let frames = (samples.len() + 2 * AROUND).checked_sub(FRAME)? / SHIFT + 1;
        if frames < LEAST_FRAMES {
            return None;
        }
        let samples: Vec<f32> = samples.iter().map(|&x| f32::from(x)).collect();
        let count = samples.len() as f32;
        let mean = samples.iter().sum::<f32>() / count;
        let square = samples.iter().map(|x| (x - mean).powi(2)).sum::<f32>() / count;
        let spread = square.sqrt().max(1e-3);
        let samples: Vec<f32> = samples.iter().map(|x| (x - mean) / spread).collect();
        // Pre-emphasis.
        let before = std::iter::once(&samples[1]).chain(&samples);
        let louder = samples
            .iter()
            .zip(before)
            .map(|(x, before)| x - 0.97 * before);
        let mut padded = vec![0.0; AROUND];
        padded.extend(louder);
        padded.resize(samples.len() + 2 * AROUND, 0.0);
        let mut image = Rows::zeros(BANDS, frames);
        for (time, frame) in padded.windows(FRAME).step_by(SHIFT).enumerate() {
            let frame = frame.iter().zip(&self.window).map(|(x, window)| x * window);
            let bins = self.fourier.bins(frame);
            for (row, band) in image.iter_mut().zip(&self.bands) {
                row[time] = (band.power(&bins, 1e-8).max(1e-8) + 1e-8).ln();
            }
        }
        let width = frames / MAX_STRIDE * MAX_STRIDE;
        let values = image.iter().flat_map(|row| {
            let mean = row.iter().sum::<f32>() / frames as f32;
            row[..width].iter().map(move |x| x - mean)
        });
        Some(Rows {
            width,
            values: values.collect(),
        })
    }

    /// Attentive statistics pooling: how each row is on average, and how it varies,
    /// over the times that tell the most.
    fn pooled(&self, x: &Rows) -> Vec<f32> {
        let count = x.width as f32;
        let means: Vec<f32> = x
            .iter()
            .map(|row| row.iter().sum::<f32>() / count)
            .collect();
        let spreads = x.iter().zip(&means).map(|(row, mean)| {
            let square: f32 = row.iter().map(|x| (x - mean).powi(2)).sum();
            (square / (count - 1.0) + 1e-7).sqrt()
        });
        let all = Rows {
            width: 1,
            values: means.iter().copied().chain(spreads).collect(),
        };
        let all = self.weigh_all.apply(&all);
        let mut weighed = self.weigh.apply(x);
        for (row, all) in weighed.iter_mut().zip(&all.values) {
            for x in row {
                *x = (*x + all).tanh();
            }
        }
        let mut weights = self.weights.apply(&weighed);
        let (means, spreads): (Vec<f32>, Vec<f32>) = (weights.iter_mut().zip(x.iter()))
            .map(|(weights, row)| {
                softmax(weights);
                let mean = dot(weights, row);
                let square: f32 = weights.iter().zip(row).map(|(w, x)| w * x * x).sum();
                (mean, (square - mean * mean).max(1e-7).sqrt())
            })
            .unzip();
        let mut pooled = Rows {
            width: 1,
            values: [means, spreads].concat(),
        };
        self.pooled.apply(&mut pooled);
        self.print.apply(&pooled).values
    }
}

fn by_channel(x: &Rows, channels: usize) -> Rows {
    let bands = x.values.len() / x.width / channels;
    let row = |channel, band| &x.values[(band * channels + channel) * x.width..][..x.width];
    let rows: Vec<_> = (0..channels)
        .flat_map(|channel| (0..bands).map(move |band| row(channel, band)))
        .collect();
    Rows {
        width: x.width,
        values: rows.concat(),
    }
}

/// Of all that was seen before, a part of each, by row.
struct Blend(Vec<Vec<f32>>);

impl Blend {
    fn read(model: &mut Weights, seen: usize) -> Read<Self> {
        let mut parts = model.take(seen * ROWS)?;
        for row in 0..ROWS {
            let mut logs: Vec<f32> = parts[row..].iter().step_by(ROWS).copied().collect();
            softmax(&mut logs);
            for (part, share) in parts[row..].iter_mut().step_by(ROWS).zip(logs) {
                *part = share;
            }
        }
        let parts = parts.as_chunks::<ROWS>().0.iter();
        Ok(Self(parts.map(|part| part.to_vec()).collect()))
    }

    fn apply(&self, seen: &[Rows]) -> Rows {
        let mut y = Rows::zeros(ROWS, seen[0].width);
        for (x, parts) in seen.iter().zip(&self.0) {
            for ((y, x), part) in y.iter_mut().zip(x.iter()).zip(parts) {
                add(y, *part, x);
            }
        }
        y
    }
}

struct Stage {
    blend: Blend,
    shrink: StridedConv,
    blocks: Vec<Block>,
    narrow: Option<Linear>,
    along: Along,
    times: usize,
}

impl Stage {
    fn read(model: &mut Weights, seen: usize, from: usize, shape: &Shape) -> Read<Self> {
        let blend = Blend::read(model, seen)?;
        let channels = from * shape.bands;
        let wide = channels * shape.wider;
        let shrink = StridedConv {
            weights: model.take(wide * shape.bands * shape.times)?,
            biases: model.take(wide)?,
            from,
            bands: shape.bands,
        };
        let blocks = (0..shape.blocks)
            .map(|_| Block::read(model, wide))
            .collect::<Read<_>>()?;
        let narrow = (shape.wider > 1)
            .then(|| model.linear_batch_norm(wide, channels, 1e-6))
            .transpose()?;
        Ok(Self {
            blend,
            shrink,
            blocks,
            narrow,
            along: Along::read(model, ROWS / shape.thinner)?,
            times: shape.times,
        })
    }

    fn apply(&self, seen: &[Rows]) -> Rows {
        let mut x = self.shrink.apply(&self.blend.apply(seen));
        for block in &self.blocks {
            x = block.apply(x);
        }
        if let Some(narrow) = &self.narrow {
            x = narrow.apply(&x);
        }
        self.along.apply(x).repeated(self.times)
    }
}

struct Block {
    first: (DepthwiseConv, Linear),
    scale: Scale,
    second: (DepthwiseConv, Linear),
}

impl Block {
    fn read(model: &mut Weights, channels: usize) -> Read<Self> {
        let near = |model: &mut Weights| -> Read<_> {
            Ok(DepthwiseConv::new(
                3,
                &model.take(channels * 9)?,
                vec![0.0; channels],
            ))
        };
        Ok(Self {
            first: (near(model)?, model.linear(channels, channels)?),
            scale: model.batch_norm(channels, 1e-5)?,
            second: (
                near(model)?,
                model.linear_batch_norm(channels, channels, 1e-5)?,
            ),
        })
    }

    fn apply(&self, mut x: Rows) -> Rows {
        let look =
            |(near, linear): &(DepthwiseConv, Linear), x: &Rows| linear.apply(&near.apply(x));
        let mut y = look(&self.first, &x);
        self.scale.apply_after_relu(&mut y);
        x.add(&look(&self.second, &y));
        x.values.iter_mut().for_each(|x| *x = x.max(0.0));
        x
    }
}

struct Along {
    reduce: Linear,
    layer_norm: LayerNorm,
    looks: Vec<(DepthwiseConv, Linear)>,
    attention: Attention,
    expand: Linear,
}

impl Along {
    fn read(model: &mut Weights, rows: usize) -> Read<Self> {
        Ok(Self {
            reduce: model.linear(ROWS, rows)?,
            layer_norm: model.layer_norm(rows)?,
            looks: [7, 19, 31, 59]
                .into_iter()
                .map(|times| {
                    let mut weights = model.take(rows * times)?;
                    let mut biases = model.take(rows)?;
                    model
                        .batch_norm(rows, 1e-5)?
                        .fold(&mut weights, &mut biases);
                    Ok((
                        DepthwiseConv::new(1, &weights, biases),
                        model.linear(rows, rows)?,
                    ))
                })
                .collect::<Read<_>>()?,
            attention: Attention::read(model, rows)?,
            expand: model.linear(rows, ROWS)?,
        })
    }

    fn apply(&self, mut x: Rows) -> Rows {
        let mut y = self.reduce.apply(&x);
        self.layer_norm.apply(&mut y);
        for (near, linear) in &self.looks {
            let mut z = near.apply(&y);
            z.values.iter_mut().for_each(|x| *x = gelu(*x));
            y.add(&linear.apply(&z));
        }
        x.add(&self.expand.apply(&self.attention.apply(y)));
        x
    }
}

struct Attention {
    keys: Linear,
    values: Linear,
    queries: Linear,
    out: Linear,
    layer_norm: LayerNorm,
    dense: [Linear; 2],
    last_norm: LayerNorm,
}

impl Attention {
    fn read(model: &mut Weights, rows: usize) -> Read<Self> {
        Ok(Self {
            keys: model.linear(rows, rows)?,
            values: model.linear(rows, rows)?,
            queries: model.linear(rows, rows)?,
            out: model.linear(rows, rows)?,
            layer_norm: model.layer_norm(rows)?,
            dense: [model.linear(rows, rows)?, model.linear(rows, rows)?],
            last_norm: model.layer_norm(rows)?,
        })
    }

    fn apply(&self, mut x: Rows) -> Rows {
        const HEADS: usize = 4;
        let [queries, keys, values] =
            [&self.queries, &self.keys, &self.values].map(|linear| linear.apply(&x));
        let width = x.width;
        let rows = x.values.len() / width / HEADS;
        #[expect(clippy::cast_precision_loss, reason = "6 or 12")]
        let scale = (rows as f32).sqrt().recip();
        let mut y = Rows::zeros(rows * HEADS, width);
        let heads = (queries.values.chunks_exact(rows * width))
            .zip(keys.values.chunks_exact(rows * width))
            .zip(values.values.chunks_exact(rows * width));
        for (((queries, keys), values), y) in heads.zip(y.values.chunks_exact_mut(rows * width)) {
            for time in 0..width {
                let mut weights = vec![0.0; width];
                for (query, keys) in queries.chunks_exact(width).zip(keys.chunks_exact(width)) {
                    add(&mut weights, query[time] * scale, keys);
                }
                softmax(&mut weights);
                for (y, values) in y.chunks_exact_mut(width).zip(values.chunks_exact(width)) {
                    y[time] = dot(&weights, values);
                }
            }
        }
        x.add(&self.out.apply(&y));
        self.layer_norm.apply(&mut x);
        let mut y = self.dense[0].apply(&x);
        y.values.iter_mut().for_each(|x| *x = gelu_tanh(*x));
        x.add(&self.dense[1].apply(&y));
        self.last_norm.apply(&mut x);
        x
    }
}

fn gelu(x: f32) -> f32 {
    // Abramowitz and Stegun's 7.1.26, for |x| / √2.
    let z = x.abs() * std::f32::consts::FRAC_1_SQRT_2;
    let t = 1.0 / (1.0 + 0.327_591_1 * z);
    let series = [
        1.061_405_4,
        -1.453_152,
        1.421_413_7,
        -0.284_496_74,
        0.254_829_6,
    ]
    .into_iter()
    .fold(0.0, |sum, factor| sum * t + factor);
    let above = 0.5 * series * t * (-z * z).exp();
    if x > 0.0 {
        x * (1.0 - above)
    } else {
        x * above
    }
}

/// The approximation part of the network learnt with.
fn gelu_tanh(x: f32) -> f32 {
    0.5 * x * (1.0 + ((2.0 / PI).sqrt() * (x + 0.044_715 * x.powi(3))).tanh())
}

/// A file for each table, numbered in the order the network uses them: read them in
/// this order.
struct Weights<'a> {
    dir: &'a Path,
    next: usize,
}

impl Weights<'_> {
    fn take(&mut self, size: usize) -> Read<Vec<f32>> {
        let path = self.dir.join("data").join(self.next.to_string());
        self.next += 1;
        let bytes = files::read_bytes(&path)?;
        let (values, rest) = bytes.as_chunks();
        if values.len() != size || !rest.is_empty() {
            return Err(format!(
                "{}: {} bytes, not {size} numbers",
                path.display(),
                bytes.len()
            ));
        }
        Ok(values
            .iter()
            .map(|&bytes| f32::from_le_bytes(bytes))
            .collect())
    }

    fn linear(&mut self, from: usize, to: usize) -> Read<Linear> {
        let weights = self.take(from * to)?;
        Ok(Linear::new(from, &weights, self.take(to)?))
    }

    fn linear_batch_norm(&mut self, from: usize, to: usize, least: f32) -> Read<Linear> {
        let mut weights = self.take(from * to)?;
        let mut biases = self.take(to)?;
        self.batch_norm(to, least)?.fold(&mut weights, &mut biases);
        Ok(Linear::new(from, &weights, biases))
    }

    fn batch_norm(&mut self, rows: usize, least: f32) -> Read<Scale> {
        let mut scale = self.scale(rows)?;
        let means = self.take(rows)?;
        let variances = self.take(rows)?;
        // Skips how many batches it learnt from.
        self.next += 1;
        let scales = scale.scales.iter_mut().zip(&mut scale.shifts);
        for ((scale, shift), (mean, variance)) in scales.zip(means.iter().zip(&variances)) {
            *scale /= (variance + least).sqrt();
            *shift -= mean * *scale;
        }
        Ok(scale)
    }

    fn layer_norm(&mut self, rows: usize) -> Read<LayerNorm> {
        self.scale(rows).map(LayerNorm)
    }

    fn scale(&mut self, rows: usize) -> Read<Scale> {
        Ok(Scale {
            scales: self.take(rows)?,
            shifts: self.take(rows)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures;

    /// Its own code gives these, from the same recording.
    #[test]
    fn prints_as_palabra_ai_does() {
        let network = Network::load().unwrap();
        let samples = fixtures::samples("go-terminal");
        let print = network.print(&samples).unwrap();
        assert_eq!(print.len(), PRINT);
        for (value, theirs) in print.iter().zip([
            4.312_46, -2.620_35, 0.746_93, -0.527_07, -0.379_01, -1.081_83,
        ]) {
            assert!((value - theirs).abs() < 1e-3, "{value}, not {theirs}");
        }
        assert!(network.print(&samples[..3000]).is_none(), "too short");
    }

    #[test]
    fn gelu_is_as_defined() {
        for (x, y) in [
            (-1.0, -0.158_655),
            (0.0, 0.0),
            (0.5, 0.345_731),
            (3.0, 2.995_95),
        ] {
            assert!((gelu(x) - y).abs() < 1e-5, "{x}: {}", gelu(x));
            assert!((gelu_tanh(x) - y).abs() < 1e-3, "{x}: {}", gelu_tanh(x));
        }
    }
}
