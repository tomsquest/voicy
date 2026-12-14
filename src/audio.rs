//! 16 kHz mono frames, from the microphone.

use std::fmt::Write as _;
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

/// Opens `microphone`, a `PulseAudio` source name, or the default one, asking
/// for blocks of `buffer`. Returns the stream, which must be kept alive, the
/// device's name, how late its audio comes, and its frames, which end once
/// `stop` says so.
pub fn microphone(
    microphone: Option<&str>,
    stop: impl Fn() -> bool,
    buffer: Duration,
) -> Result<(cpal::Stream, String, Arc<Lag>, impl Iterator<Item = Frame>), String> {
    let device = match microphone {
        // The pulseaudio feature makes PulseAudio the default host: keep ALSA's default.
        None => cpal::host_from_id(cpal::HostId::Alsa)
            .map_err(|e| e.to_string())?
            .default_input_device()
            .ok_or("no input device")?,
        Some(source) => named_soon(source, &stop)?,
    };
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

/// [`named`], tried for a few seconds: at login, a source may show up after voicy.
fn named_soon(source: &str, stop: impl Fn() -> bool) -> Result<cpal::Device, String> {
    let mut tries = 10;
    loop {
        match named(source) {
            Err(_) if tries > 0 && !stop() => {
                tries -= 1;
                std::thread::sleep(Duration::from_secs(1));
            }
            found => return found,
        }
    }
}

/// The `PulseAudio` source called `source`; the error lists the others.
fn named(source: &str) -> Result<cpal::Device, String> {
    let mut devices: Vec<_> = cpal::host_from_id(cpal::HostId::PulseAudio)
        .and_then(|host| host.input_devices().map(Iterator::collect))
        .map_err(|e| format!("microphone {source}: {e}"))?;
    let id = |device: &cpal::Device| device.id().map(|id| id.id().to_string());
    if let Some(i) = devices
        .iter()
        .position(|d| id(d).is_ok_and(|id| id == source))
    {
        return Ok(devices.swap_remove(i));
    }
    let mut others = String::new();
    for device in &devices {
        let Ok(id) = id(device) else { continue };
        // A sink's monitor is a source too, but hears no one.
        if !id.ends_with(".monitor") {
            let name = device.description().map(|d| d.name().to_string());
            let _ = write!(others, "\n  {id} ({})", name.unwrap_or_default());
        }
    }
    if others.is_empty() {
        others = " none".into();
    }
    Err(format!("no microphone {source}; there are:{others}"))
}

/// Samples in `duration`, at least one.
fn samples_in(duration: Duration) -> u32 {
    let samples = duration.as_micros() * u128::from(SAMPLE_RATE) / 1_000_000;
    u32::try_from(samples).unwrap_or(u32::MAX).max(1)
}
