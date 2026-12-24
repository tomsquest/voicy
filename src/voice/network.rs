//! Tells voices apart: `ReDimNet2` B0, by Palabra.ai. The print of a voice is near
//! for the same voice.

use std::f32::consts::PI;
use std::path::Path;

use super::image::{Even, Mix, Near, Rows, Scale, Shrink, TIMES, shares};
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

/// Bands of the sound, lowest first.
const BANDS: usize = 72;
/// Channels in each band, at first. A layer that halves the bands doubles their
/// channels.
const CHANNELS: usize = 12;
const ROWS: usize = BANDS * CHANNELS;
/// Channels of each band at last, and the values that weigh each time.
const LAST_CHANNELS: usize = 64;
const WEIGHING: usize = 128;
const PRINT: usize = 192;

/// Samples in a frame, and from one to the next.
const FRAME: usize = 400;
const SHIFT: usize = 160;
/// Too short to tell: 0.2 s.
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
    stem: Near,
    stem_even: Even,
    stages: Vec<Stage>,
    blend: Blend,
    head: Mix,
    weigh: Mix,
    /// The same, from the averages and spreads.
    weigh_all: Mix,
    weights: Mix,
    pooled: Scale,
    print: Mix,
}

#[expect(clippy::cast_precision_loss, reason = "at most a few seconds")]
impl Network {
    /// Loads it, downloaded on first use.
    pub fn load() -> Read<Self> {
        let dir = &WEIGHTS.fetched()?;
        let model = &mut Weights { dir, next: 0 };
        // From one channel: each of the others sees the same.
        let stem = model.take(CHANNELS * 9)?;
        let stem = Near::new(3, &stem, model.take(CHANNELS)?);
        let stem_even = model.even(CHANNELS)?;
        let mut channels = CHANNELS;
        let stages = (STAGES.iter().enumerate())
            .map(|(i, shape)| {
                let stage = Stage::read(model, i + 1, channels, shape)?;
                channels *= shape.bands;
                Ok(stage)
            })
            .collect::<Read<_>>()?;
        let blend = Blend::read(model, STAGES.len() + 1)?;
        let head = model.mix(channels, LAST_CHANNELS)?;
        // The filter of the high frequencies, and the Fourier transform.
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
            stem_even,
            stages,
            blend,
            head,
            weigh: Mix::new(rows, &part(0..rows), biases),
            weigh_all: Mix::new(2 * rows, &part(rows..3 * rows), vec![0.0; WEIGHING]),
            weights: model.mix(WEIGHING, rows)?,
            pooled: model.norm(2 * rows, 1e-5)?,
            print: model.mix(2 * rows, PRINT)?,
        })
    }

    /// The print of the voice in `samples`, 16 kHz mono. None if too short.
    pub fn print(&self, samples: &[i16]) -> Option<Vec<f32>> {
        let image = self.image(samples)?;
        // The same for each channel.
        let channels: Vec<_> = image.iter().flat_map(|band| [band; CHANNELS]).collect();
        let image = Rows {
            width: image.width,
            values: channels.concat(),
        };
        let mut x = self.stem.apply(&image);
        self.stem_even.apply(&mut x);
        let mut seen = vec![x];
        for stage in &self.stages {
            seen.push(stage.apply(&seen));
        }
        let x = self.head.apply(&self.blend.apply(&seen));
        Some(self.pooled(&by_channel(&x, LAST_CHANNELS)))
    }

    /// The bands of the sound, in decibels or so, and around their averages.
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
        // Louder high frequencies.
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
        let width = frames / TIMES * TIMES;
        let values = image.iter().flat_map(|row| {
            let mean = row.iter().sum::<f32>() / frames as f32;
            row[..width].iter().map(move |x| x - mean)
        });
        Some(Rows {
            width,
            values: values.collect(),
        })
    }

    /// The print, from what was seen at each time: how each row is on average, and
    /// how it varies, over the times that tell the most.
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
                shares(weights);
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

/// The rows of each band, as rows of each channel.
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
            shares(&mut logs);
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

/// Looks at the image in its own shape, then along time.
struct Stage {
    blend: Blend,
    shrink: Shrink,
    blocks: Vec<Block>,
    narrow: Option<Mix>,
    along: Along,
    times: usize,
}

impl Stage {
    fn read(model: &mut Weights, seen: usize, from: usize, shape: &Shape) -> Read<Self> {
        let blend = Blend::read(model, seen)?;
        let channels = from * shape.bands;
        let wide = channels * shape.wider;
        let shrink = Shrink {
            weights: model.take(wide * shape.bands * shape.times)?,
            biases: model.take(wide)?,
            from,
            bands: shape.bands,
        };
        let blocks = (0..shape.blocks)
            .map(|_| Block::read(model, wide))
            .collect::<Read<_>>()?;
        let narrow = (shape.wider > 1)
            .then(|| model.normed_mix(wide, channels, 1e-6))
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

/// Looks around each point of the image, twice.
struct Block {
    first: (Near, Mix),
    scale: Scale,
    second: (Near, Mix),
}

impl Block {
    fn read(model: &mut Weights, channels: usize) -> Read<Self> {
        let near = |model: &mut Weights| -> Read<_> {
            Ok(Near::new(
                3,
                &model.take(channels * 9)?,
                vec![0.0; channels],
            ))
        };
        Ok(Self {
            first: (near(model)?, model.mix(channels, channels)?),
            scale: model.norm(channels, 1e-5)?,
            second: (near(model)?, model.normed_mix(channels, channels, 1e-5)?),
        })
    }

    fn apply(&self, mut x: Rows) -> Rows {
        let look = |(near, mix): &(Near, Mix), x: &Rows| mix.apply(&near.apply(x));
        let mut y = look(&self.first, &x);
        self.scale.apply_to_positives(&mut y);
        x.add(&look(&self.second, &y));
        x.values.iter_mut().for_each(|x| *x = x.max(0.0));
        x
    }
}

/// Looks along time, at a few rows made from all.
struct Along {
    reduce: Mix,
    even: Even,
    looks: Vec<(Near, Mix)>,
    attention: Attention,
    expand: Mix,
}

impl Along {
    fn read(model: &mut Weights, rows: usize) -> Read<Self> {
        Ok(Self {
            reduce: model.mix(ROWS, rows)?,
            even: model.even(rows)?,
            looks: [7, 19, 31, 59]
                .into_iter()
                .map(|times| {
                    let mut weights = model.take(rows * times)?;
                    let mut biases = model.take(rows)?;
                    model.norm(rows, 1e-5)?.fold(&mut weights, &mut biases);
                    Ok((Near::new(1, &weights, biases), model.mix(rows, rows)?))
                })
                .collect::<Read<_>>()?,
            attention: Attention::read(model, rows)?,
            expand: model.mix(rows, ROWS)?,
        })
    }

    fn apply(&self, mut x: Rows) -> Rows {
        let mut y = self.reduce.apply(&x);
        self.even.apply(&mut y);
        for (near, mix) in &self.looks {
            let mut z = near.apply(&y);
            z.values.iter_mut().for_each(|x| *x = gelu(*x));
            y.add(&mix.apply(&z));
        }
        x.add(&self.expand.apply(&self.attention.apply(y)));
        x
    }
}

/// Each time, from those that matter to it.
struct Attention {
    keys: Mix,
    values: Mix,
    queries: Mix,
    out: Mix,
    even: Even,
    dense: [Mix; 2],
    last_even: Even,
}

impl Attention {
    fn read(model: &mut Weights, rows: usize) -> Read<Self> {
        Ok(Self {
            keys: model.mix(rows, rows)?,
            values: model.mix(rows, rows)?,
            queries: model.mix(rows, rows)?,
            out: model.mix(rows, rows)?,
            even: model.even(rows)?,
            dense: [model.mix(rows, rows)?, model.mix(rows, rows)?],
            last_even: model.even(rows)?,
        })
    }

    fn apply(&self, mut x: Rows) -> Rows {
        const HEADS: usize = 4;
        let [queries, keys, values] =
            [&self.queries, &self.keys, &self.values].map(|mix| mix.apply(&x));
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
                shares(&mut weights);
                for (y, values) in y.chunks_exact_mut(width).zip(values.chunks_exact(width)) {
                    y[time] = dot(&weights, values);
                }
            }
        }
        x.add(&self.out.apply(&y));
        self.even.apply(&mut x);
        let mut y = self.dense[0].apply(&x);
        y.values.iter_mut().for_each(|x| *x = nearly_gelu(*x));
        x.add(&self.dense[1].apply(&y));
        self.last_even.apply(&mut x);
        x
    }
}

/// `x`, times the odds that a normal number is under it.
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
fn nearly_gelu(x: f32) -> f32 {
    0.5 * x * (1.0 + ((2.0 / PI).sqrt() * (x + 0.044_715 * x.powi(3))).tanh())
}

/// The weights, as `PyTorch` saved them: a file for each table, numbered in the
/// order the network uses them.
struct Weights<'a> {
    dir: &'a Path,
    next: usize,
}

impl Weights<'_> {
    /// The next table, of `size` values.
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

    fn mix(&mut self, from: usize, to: usize) -> Read<Mix> {
        let weights = self.take(from * to)?;
        Ok(Mix::new(from, &weights, self.take(to)?))
    }

    /// A mix, then a norm.
    fn normed_mix(&mut self, from: usize, to: usize, least: f32) -> Read<Mix> {
        let mut weights = self.take(from * to)?;
        let mut biases = self.take(to)?;
        self.norm(to, least)?.fold(&mut weights, &mut biases);
        Ok(Mix::new(from, &weights, biases))
    }

    /// What has each row average 0 and vary by 1 in what the network learnt from,
    /// then scales it.
    fn norm(&mut self, rows: usize, least: f32) -> Read<Scale> {
        let mut scale = self.scale(rows)?;
        let means = self.take(rows)?;
        let variances = self.take(rows)?;
        // How many batches it learnt from.
        self.next += 1;
        let scales = scale.scales.iter_mut().zip(&mut scale.shifts);
        for ((scale, shift), (mean, variance)) in scales.zip(means.iter().zip(&variances)) {
            *scale /= (variance + least).sqrt();
            *shift -= mean * *scale;
        }
        Ok(scale)
    }

    fn even(&mut self, rows: usize) -> Read<Even> {
        self.scale(rows).map(Even)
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
        for (value, theirs) in print
            .iter()
            .zip([0.669_71, 1.192_67, -0.027_41, 4.373_59, 5.810_53, 5.232_71])
        {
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
            assert!((nearly_gelu(x) - y).abs() < 1e-3, "{x}: {}", nearly_gelu(x));
        }
    }
}
