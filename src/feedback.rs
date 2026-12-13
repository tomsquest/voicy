//! What voicy shows and plays when it hears a command, or almost one: Plasma's
//! on-screen display, as for the volume, and a short beep.
//!
//! Neither waits: the OSD's D-Bus call expects no reply, and the beep plays on
//! a thread of its own, which opens the speakers only for it.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use zbus::Connection;

use crate::audio::frames_in;
use crate::config::{Config, NotificationKind};
use crate::switch;

/// Rising: a command.
const DONE: &[Note] = &[(880.0, 35), (1320.0, 45)];
/// Falling: a command almost heard.
const UNSURE: &[Note] = &[(520.0, 35), (390.0, 60)];
/// Hz, and ms.
type Note = (f32, u32);

const RATE: u32 = 48_000;
/// Fades each note in and out, not to click.
const FADE: Duration = Duration::from_millis(4);

pub struct Feedback {
    osd: Option<Connection>,
    /// Each command's icon and name, from its desktop file.
    shown: Vec<(String, String)>,
    prefix: String,
    volume: Option<f32>,
}

impl Feedback {
    /// As the config asks; the OSD is shown over `bus`.
    pub fn new(config: &Config, bus: &Connection) -> Self {
        let osd = match config.notification.kind {
            NotificationKind::Kde => config.notification.enabled.then(|| bus.clone()),
        };
        let shown = config
            .commands
            .iter()
            .map(|command| {
                let key = |key| switch::desktop_key(&command.switch, key);
                (
                    key("Icon").unwrap_or_else(|| "application-x-executable".into()),
                    key("Name").unwrap_or_else(|| command.name().into()),
                )
            })
            .collect();
        Self {
            osd,
            shown,
            prefix: config.prefix.clone(),
            volume: config.sound.enabled.then_some(config.sound.volume),
        }
    }

    /// Command `i` is heard.
    pub fn done(&self, i: usize) {
        self.beep(DONE);
        let (icon, name) = &self.shown[i];
        self.show(icon, name);
    }

    /// Command `i` is heard, too unsure; or, with none, the prefix then
    /// something else.
    pub fn unsure(&self, i: Option<usize>) {
        self.beep(UNSURE);
        let text = match i {
            Some(i) => format!("{} ?", self.shown[i].1),
            None => format!("{} … ?", self.prefix),
        };
        self.show("dialog-question", &text);
    }

    fn show(&self, icon: &str, text: &str) {
        if let Some(bus) = &self.osd
            && let Err(e) = osd(bus, icon, text)
        {
            eprintln!("notification: {e}");
        }
    }

    fn beep(&self, notes: &'static [Note]) {
        let Some(volume) = self.volume else { return };
        let asked = Instant::now();
        std::thread::spawn(move || {
            if let Err(message) = play(&tone(notes, volume), asked) {
                eprintln!("sound: {message}");
            }
        });
    }
}

/// Asks Plasma to show `text`, without waiting for it.
fn osd(bus: &Connection, icon: &str, text: &str) -> zbus::Result<()> {
    let message = zbus::Message::method_call("/org/kde/osdService", "showText")?
        .destination("org.kde.plasmashell")?
        .interface("org.kde.osdService")?
        .with_flags(zbus::message::Flags::NoReplyExpected)?
        .build(&(icon, text))?;
    zbus::block_on(bus.send(&message))
}

/// The notes, at `RATE`, mono.
fn tone(notes: &[Note], volume: f32) -> Vec<i16> {
    #[expect(clippy::cast_precision_loss, reason = "rates and counts are small")]
    let (rate, fade) = (RATE as f32, frames_in(FADE, RATE) as f32);
    let mut samples = vec![];
    for &(hz, ms) in notes {
        let n = frames_in(Duration::from_millis(ms.into()), RATE);
        for i in 0..n {
            #[expect(clippy::cast_precision_loss, reason = "counts are small")]
            let (t, left) = (i as f32, (n - i) as f32);
            let envelope = (t / fade).min(left / fade).min(1.0);
            let wave = (std::f32::consts::TAU * hz * t / rate).sin();
            #[expect(clippy::cast_possible_truncation, reason = "within ±32767")]
            samples.push((wave * envelope * volume * f32::from(i16::MAX)) as i16);
        }
    }
    samples
}

/// Plays `samples` on the default output, then closes it. Says how long after
/// `asked` the speakers took the first of them.
fn play(samples: &[i16], asked: Instant) -> Result<(), String> {
    let device = cpal::default_host()
        .default_output_device()
        .ok_or("no output device")?;
    let config = cpal::StreamConfig {
        channels: 2,
        sample_rate: RATE,
        buffer_size: cpal::BufferSize::Fixed(frames_in(Duration::from_millis(10), RATE)),
    };
    let samples: Arc<[i16]> = samples.into();
    let (played, done) = (Arc::clone(&samples), Arc::new(AtomicBool::new(false)));
    let finished = Arc::clone(&done);
    let first = Arc::new(std::sync::OnceLock::new());
    let first_seen = Arc::clone(&first);
    let mut next = 0;
    let stream = device
        .build_output_stream::<i16, _, _>(
            config,
            move |data, _| {
                first_seen.get_or_init(Instant::now);
                for frame in data.chunks_mut(2) {
                    frame.fill(played.get(next).copied().unwrap_or(0));
                    next += 1;
                }
                if next >= played.len() {
                    finished.store(true, Ordering::Relaxed);
                }
            },
            |e| eprintln!("sound: {e}"),
            None,
        )
        .map_err(|e| e.to_string())?;
    stream.play().map_err(|e| e.to_string())?;
    let opened = asked.elapsed();
    let deadline = Instant::now() + Duration::from_secs(2);
    while !done.load(Ordering::Relaxed) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    // What the callback wrote is still in the buffers.
    std::thread::sleep(Duration::from_millis(100));
    drop(stream);
    match first.get() {
        Some(at) => eprintln!(
            "sound: first audio {} ms after the decision (output opened in {} ms)",
            at.duration_since(asked).as_millis(),
            opened.as_millis()
        ),
        None => eprintln!("sound: the output never asked for audio"),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tones_fade_in_and_out() {
        let samples = tone(DONE, 0.5);
        assert_eq!(samples.len(), 48 * (35 + 45));
        assert_eq!(samples[0], 0);
        assert!(samples.last().unwrap().unsigned_abs() < 200);
        let peak = samples.iter().map(|s| s.unsigned_abs()).max().unwrap();
        assert!((16_000..=16_384).contains(&peak), "{peak}");
    }
}
