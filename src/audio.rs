//! 16 kHz mono frames, from the microphone or from WAV files.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

use crate::segmenter::{FRAME, SAMPLE_RATE};

pub type Frame = [i16; FRAME];

/// Microphone frames until `stop` is set. Keep the stream alive while reading.
pub fn microphone(
    stop: Arc<AtomicBool>,
) -> Result<(cpal::Stream, String, impl Iterator<Item = Frame>), String> {
    let device = cpal::default_host()
        .default_input_device()
        .ok_or("no input device")?;
    let name = device
        .description()
        .map(|d| d.name().to_string())
        .unwrap_or_else(|_| "default".into());
    let config = cpal::StreamConfig {
        channels: 1,
        sample_rate: SAMPLE_RATE,
        buffer_size: cpal::BufferSize::Default,
    };
    let (tx, rx) = mpsc::sync_channel::<Frame>(256);
    let mut pending: Vec<i16> = Vec::with_capacity(2 * FRAME);
    let stream = device
        .build_input_stream::<i16, _, _>(
            config,
            move |data, _| {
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
        .map_err(|e| format!("opening {name} at 16 kHz mono: {e}"))?;
    stream.play().map_err(|e| e.to_string())?;
    let frames = std::iter::from_fn(move || {
        while !stop.load(Ordering::Relaxed) {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(frame) => return Some(frame),
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => return None,
            }
        }
        None
    });
    Ok((stream, name, frames))
}

/// One file's frames, with a second of silence on each side so its speech
/// starts and ends as a segment. 16 kHz mono 16-bit WAV only.
pub fn file(path: &str) -> Result<impl Iterator<Item = Frame>, String> {
    let mut reader = hound::WavReader::open(path).map_err(|e| format!("{path}: {e}"))?;
    let spec = reader.spec();
    if spec.sample_rate != SAMPLE_RATE || spec.channels != 1 || spec.bits_per_sample != 16 {
        return Err(format!("{path}: need 16 kHz mono 16-bit, got {spec:?}"));
    }
    let silence = vec![0i16; SAMPLE_RATE as usize];
    let mut samples = silence.clone();
    for s in reader.samples::<i16>() {
        samples.push(s.map_err(|e| e.to_string())?);
    }
    samples.extend(silence);
    let frames: Vec<Frame> = samples.as_chunks::<FRAME>().0.to_vec();
    Ok(frames.into_iter())
}

pub fn save(dir: &str, samples: &[i16]) -> Result<String, String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis();
    let path = std::path::Path::new(dir).join(format!("{millis}.wav"));
    let path = path.to_string_lossy().into_owned();
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: SAMPLE_RATE,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut writer = hound::WavWriter::create(&path, spec).map_err(|e| e.to_string())?;
    for &s in samples {
        writer.write_sample(s).map_err(|e| e.to_string())?;
    }
    writer.finalize().map_err(|e| e.to_string())?;
    Ok(path)
}
