//! 16 kHz mono frames, from the microphone.

use std::fmt::Write as _;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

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

/// How long no audio may follow an error: cpal retries most of them, for ever.
const GIVE_UP: Duration = Duration::from_secs(2);

/// The stream's last error, unless audio came since.
#[derive(Default)]
pub struct Failure(Mutex<Option<String>>);

impl Failure {
    /// Logs only the first: cpal may retry in a tight loop.
    fn set(&self, error: String) {
        let mut last = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if last.is_none() {
            eprintln!("audio: {error}");
        }
        *last = Some(error);
    }

    fn clear(&self) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }

    pub fn get(&self) -> Option<String> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// An open microphone.
pub struct Microphone<F> {
    /// Must be kept alive.
    pub stream: cpal::Stream,
    /// The device's.
    pub name: String,
    /// How late its audio comes.
    pub lag: Arc<Lag>,
    pub frames: F,
    /// Its error, before `frames` gives up on it.
    pub failure: Arc<Failure>,
}

/// Opens `microphone`, a `PulseAudio` source name, or the default one, asking
/// for blocks of `buffer`. Its frames end once `stop` says so, or with an error
/// if the microphone stops.
pub fn microphone(
    microphone: Option<&str>,
    stop: impl Fn() -> bool,
    buffer: Duration,
) -> Result<Microphone<impl Iterator<Item = Result<Frame, String>>>, String> {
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
    let failure = Arc::new(Failure::default());
    let open = |buffer_size| {
        let config = cpal::StreamConfig {
            channels: 1,
            sample_rate: SAMPLE_RATE,
            buffer_size,
        };
        let (lag, tx) = (Arc::clone(&lag), tx.clone());
        let (passed, failed) = (Arc::clone(&failure), Arc::clone(&failure));
        let mut pending: Vec<i16> = Vec::with_capacity(2 * FRAME);
        device.build_input_stream::<i16, _, _>(
            config,
            move |data: &[i16], info: &cpal::InputCallbackInfo| {
                passed.clear();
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
            move |e| failed.set(e.to_string()),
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

    Ok(Microphone {
        stream,
        name,
        lag,
        frames: frames(rx, Arc::clone(&failure), stop, GIVE_UP),
        failure,
    })
}

/// The frames received, until `stop` says so, or an error once the stream is
/// gone, or has failed and sent nothing for `give_up`.
fn frames(
    rx: Receiver<Frame>,
    failure: Arc<Failure>,
    stop: impl Fn() -> bool,
    give_up: Duration,
) -> impl Iterator<Item = Result<Frame, String>> {
    let stopped = |why: Option<String>| {
        let why = why.map_or_default(|why| format!(": {why}"));
        Some(Err(format!("the microphone stopped{why}")))
    };
    std::iter::from_fn(move || {
        let asked = Instant::now();
        loop {
            if stop() {
                return None;
            }
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(frame) => return Some(Ok(frame)),
                Err(RecvTimeoutError::Disconnected) => return stopped(failure.get()),
                Err(RecvTimeoutError::Timeout) => {
                    let why = failure.get();
                    if why.is_some() && asked.elapsed() >= give_up {
                        return stopped(why);
                    }
                }
            }
        }
    })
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lasting_failure_ends_the_frames() {
        let (tx, rx) = mpsc::sync_channel(1);
        let failure = Arc::new(Failure::default());
        let mut frames = frames(rx, Arc::clone(&failure), || false, Duration::ZERO);
        failure.set("I/O error".into());
        // Audio comes again: the error was passing.
        failure.clear();
        tx.send([0; FRAME]).unwrap();
        assert!(frames.next().unwrap().is_ok());
        failure.set("I/O error".into());
        assert_eq!(
            frames.next().unwrap().unwrap_err(),
            "the microphone stopped: I/O error"
        );
        failure.clear();
        drop(tx);
        assert_eq!(
            frames.next().unwrap().unwrap_err(),
            "the microphone stopped"
        );
    }
}
