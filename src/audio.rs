//! 16 kHz mono frames, from the microphone or from WAV files.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

use crate::segmenter::{FRAME, Frame, SAMPLE_RATE};

/// The only WAV format read and written: 16 kHz mono 16-bit.
const WAV: hound::WavSpec = hound::WavSpec {
    channels: 1,
    sample_rate: SAMPLE_RATE,
    bits_per_sample: 16,
    sample_format: hound::SampleFormat::Int,
};

/// At most how long a sample waits before voicy gets it, as the microphone's
/// last block said: the block's length (its first sample waits for the last),
/// plus the delay from its capture to its callback. In µs.
#[derive(Default)]
pub struct Lag(AtomicU32);

impl Lag {
    pub fn get(&self) -> Duration {
        Duration::from_micros(self.0.load(Ordering::Relaxed).into())
    }

    fn set(&self, lag: Duration) {
        let us = u32::try_from(lag.as_micros()).unwrap_or(u32::MAX);
        self.0.store(us, Ordering::Relaxed);
    }
}

/// Opens the default microphone, asking for blocks of `buffer`. Returns the
/// stream, which must be kept alive, the device's name, how late its audio
/// comes, and its frames, which stop once `stop` is set.
pub fn microphone(
    stop: Arc<AtomicBool>,
    buffer: Duration,
) -> Result<(cpal::Stream, String, Arc<Lag>, impl Iterator<Item = Frame>), String> {
    let device = cpal::default_host()
        .default_input_device()
        .ok_or("no input device")?;
    let name = device
        .description()
        .map_or_else(|_| "default".into(), |d| d.name().to_string());
    let lag = Arc::new(Lag::default());
    let (tx, rx) = mpsc::sync_channel::<Frame>(256);
    let open = |buffer_size| {
        let config = cpal::StreamConfig {
            channels: 1,
            sample_rate: SAMPLE_RATE,
            buffer_size,
        };
        let (lag, tx) = (Arc::clone(&lag), tx.clone());
        let mut pending: Vec<i16> = Vec::with_capacity(2 * FRAME);
        device.build_input_stream::<i16, _, _>(
            config,
            move |data: &[i16], info: &cpal::InputCallbackInfo| {
                let at = info.timestamp();
                let block = data.len() as u64 * 1_000_000 / u64::from(SAMPLE_RATE);
                lag.set(Duration::from_micros(block) + at.callback.duration_since(at.capture));
                pending.extend_from_slice(data);
                let whole = pending.len() / FRAME * FRAME;
                for frame in pending[..whole].as_chunks::<FRAME>().0 {
                    let _ = tx.try_send(*frame); // drop frames if the reader stalls
                }
                pending.drain(..whole);
            },
            |e| eprintln!("audio: {e}"),
            None,
        )
    };
    // A device may refuse the block size asked for: its own will do.
    let stream = open(cpal::BufferSize::Fixed(samples_in(buffer)))
        .or_else(|e| {
            eprintln!("warning: {name} refuses blocks of {buffer:?} ({e}): using its own");
            open(cpal::BufferSize::Default)
        })
        .map_err(|e| format!("opening {name} at 16 kHz mono: {e}"))?;
    drop(tx); // the stream holds its own: frames end if it goes
    stream.play().map_err(|e| e.to_string())?;

    let frames = std::iter::from_fn(move || {
        loop {
            if stop.load(Ordering::Relaxed) {
                return None;
            }
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(frame) => return Some(frame),
                Err(RecvTimeoutError::Disconnected) => return None,
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
    });
    Ok((stream, name, lag, frames))
}

/// Samples in `duration`, at least one.
fn samples_in(duration: Duration) -> u32 {
    let samples = duration.as_micros() * u128::from(SAMPLE_RATE) / 1_000_000;
    u32::try_from(samples).unwrap_or(u32::MAX).max(1)
}

/// A WAV file's frames, with a second of silence on each side so that its
/// speech starts and ends as a segment. 16 kHz mono 16-bit only.
pub fn file(path: &str) -> Result<impl Iterator<Item = Frame> + use<>, String> {
    let mut reader = hound::WavReader::open(path).map_err(|e| format!("{path}: {e}"))?;
    if reader.spec() != WAV {
        return Err(format!(
            "{path}: need 16 kHz mono 16-bit, got {:?}",
            reader.spec()
        ));
    }
    let silence = vec![0; SAMPLE_RATE as usize];
    let mut samples = silence.clone();
    for sample in reader.samples::<i16>() {
        samples.push(sample.map_err(|e| format!("{path}: {e}"))?);
    }
    samples.extend(silence);
    Ok(samples.as_chunks::<FRAME>().0.to_vec().into_iter())
}

/// Saves samples as a 16 kHz mono WAV in `dir`; returns its path.
pub fn save(dir: &str, samples: &[i16]) -> Result<String, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{dir}: {e}"))?;
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let path = Path::new(dir).join(format!("{millis}.wav"));
    let write = || -> Result<(), hound::Error> {
        let mut writer = hound::WavWriter::create(&path, WAV)?;
        for &sample in samples {
            writer.write_sample(sample)?;
        }
        writer.finalize()
    };
    write().map_err(crate::sys::at(&path))?;
    Ok(path.display().to_string())
}
