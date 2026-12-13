//! 16 kHz mono frames, from the microphone.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

use crate::segmenter::{FRAME, Frame, SAMPLE_RATE};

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
/// comes, and its frames, which end once `stop` says so.
pub fn microphone(
    stop: impl Fn() -> bool,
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
            if stop() {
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
