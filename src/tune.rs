//! Suggests the settings that hear this voice best, on this microphone: records
//! the user, then replays the recordings with many settings.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use crate::config::Config;
use crate::replay::{self, Mistakes, Recording};
use crate::segmenter::{FRAME_DURATION, Frame};
use crate::{Ears, Heard, Respond, audio, record, switch, sys, warn};

/// How each phrase is said, in turn.
const TAKES: [&str; 3] = ["as usual", "fast", "softly, or from further away"];
/// How long the user has to say a phrase.
const TAKE: Duration = Duration::from_secs(4);
/// What is recorded after the phrase was heard.
const AFTER: Duration = Duration::from_millis(800);
/// Speech without a command, where any command is a mistake.
const TALK: Duration = Duration::from_secs(120);

const GAINS: [f32; 4] = [1.0, 1.5, 2.0, 3.0];
const MIN_CONFIDENCES: [f64; 5] = [0.5, 0.6, 0.7, 0.8, 0.9];
const WHILE_SPEAKING_CONFIDENCES: [f64; 2] = [0.9, 1.0];

/// What `voicy tune` tunes.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Settings {
    min_confidence: f64,
    gain: f32,
    while_speaking_confidence: f64,
}

/// `voicy tune`: on the recordings in `dir`, or on new ones.
pub fn run(path: &Path, dir: Option<PathBuf>) -> Result<(), String> {
    let config = Config::load(path)?;
    let (dir, new) = match dir {
        Some(dir) => (dir, false),
        None => (record(&config)?, true),
    };
    let recordings = replay::load(&dir, &config)?;
    let current = Settings::of(&config);
    let tries = grid(current);
    println!(
        "\nTrying {} settings on {}. The more recordings, the longer: about\n\
         a minute for a new session...",
        tries.len(),
        replay::describe(&recordings)
    );
    let results = try_all(&config, &recordings, &tries)?;
    let (now, best) = (results[0].1, best(&results));
    println!("\nYour settings: {now}");
    if best.0 == current {
        println!("No other does better: keep them.");
    } else {
        println!(
            "Suggested:     {}\n\nIn {}, set:\n\n{}\n",
            best.1,
            path.display(),
            best.0
        );
        if now.total() - best.1.total() == 1 {
            println!("Only one mistake fewer: it may be chance.");
        }
    }
    print_hard_phrases(&best.0.applied(&config), &recordings)?;
    println!("\nThe recordings are in {}", dir.display());
    if new {
        println!(
            "until the next reboot: move them to keep them. To start voicy again:\n  \
             systemctl --user start voicy"
        );
    }
    Ok(())
}

impl Settings {
    fn of(config: &Config) -> Self {
        Self {
            min_confidence: config.min_confidence,
            gain: config.listen.gain,
            while_speaking_confidence: config.listen.while_speaking_confidence,
        }
    }

    fn applied(self, config: &Config) -> Config {
        let mut config = config.clone();
        config.min_confidence = self.min_confidence;
        config.listen.gain = self.gain;
        config.listen.while_speaking_confidence = self.while_speaking_confidence;
        config
    }

    /// How far from `other`: between settings that do as well, the nearest to
    /// the user's wins.
    fn distance(self, other: Self) -> f64 {
        (self.min_confidence - other.min_confidence).abs()
            + f64::from((self.gain - other.gain).abs())
            + (self.while_speaking_confidence - other.while_speaking_confidence).abs()
    }
}

impl std::fmt::Display for Settings {
    /// As the config writes them.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "\"min_confidence\": {:?}\n\nand in \"listen\":\n\n\
             \"gain\": {:?}\n\"while_speaking_confidence\": {:?}",
            self.min_confidence, self.gain, self.while_speaking_confidence
        )
    }
}

/// The settings to try: `current` first, then every other.
fn grid(current: Settings) -> Vec<Settings> {
    let mut grid = vec![current];
    for gain in GAINS {
        for min_confidence in MIN_CONFIDENCES {
            for while_speaking_confidence in WHILE_SPEAKING_CONFIDENCES {
                let settings = Settings {
                    min_confidence,
                    gain,
                    while_speaking_confidence,
                };
                // voicy takes the higher of the two: lower does the same.
                if while_speaking_confidence >= min_confidence && settings != current {
                    grid.push(settings);
                }
            }
        }
    }
    grid
}

/// The fewest mistakes, the first of `results` being the user's settings.
fn best(results: &[(Settings, Mistakes)]) -> (Settings, Mistakes) {
    let (current, now) = results[0];
    results
        .iter()
        .copied()
        .min_by(|(a, x), (b, y)| {
            (x.total().cmp(&y.total())).then(a.distance(current).total_cmp(&b.distance(current)))
        })
        .unwrap_or((current, now))
}

/// Replays `recordings` with each of `tries`, on a few threads: each loads a
/// model of its own, about 120 MB.
fn try_all(
    config: &Config,
    recordings: &[Recording],
    tries: &[Settings],
) -> Result<Vec<(Settings, Mistakes)>, String> {
    let threads = std::thread::available_parallelism().map_or(1, |n| (n.get() / 2).clamp(1, 8));
    let next = AtomicUsize::new(0);
    let work = || {
        let mut done = vec![];
        while let Some(&settings) = tries.get(next.fetch_add(1, Ordering::Relaxed)) {
            let config = settings.applied(config);
            let (ears, _) = Ears::new(Respond::nothing(&config))?;
            done.push((settings, replay::replay(ears, recordings, |_, _, _| ())));
        }
        Ok::<_, String>(done)
    };
    let mut results = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads).map(|_| scope.spawn(work)).collect();
        let mut results = vec![];
        for worker in workers {
            results.extend(worker.join().map_err(|_| "a replay crashed")??);
        }
        Ok::<_, String>(results)
    })?;
    results.sort_by_key(|(settings, _)| tries.iter().position(|tried| tried == settings));
    Ok(results)
}

/// What `config` gets wrong more than once: no setting helps, another phrase
/// may.
fn print_hard_phrases(config: &Config, recordings: &[Recording]) -> Result<(), String> {
    let mut missed = BTreeMap::<&str, usize>::new();
    let mut fired = BTreeMap::<&str, usize>::new();
    let (ears, _) = Ears::new(Respond::nothing(config))?;
    replay::replay(ears, recordings, |recording, _, heard| {
        let expected = recording.expected.as_ref();
        let obeyed = || heard.iter().filter_map(|heard| heard.obeyed);
        if let Some((phrase, command)) = expected
            && obeyed().all(|i| i != *command)
        {
            *missed.entry(phrase).or_default() += 1;
        }
        for i in obeyed().filter(|&i| expected.is_none_or(|e| e.1 != i)) {
            *fired.entry(config.commands[i].first_phrase()).or_default() += 1;
        }
    });
    for (what, counts) in [("missed", missed), ("obeyed by mistake", fired)] {
        for (phrase, count) in counts.into_iter().filter(|&(_, count)| count > 1) {
            println!("\"{phrase}\" {what} {count} times: another phrase may do better.");
        }
    }
    Ok(())
}

/// Records the user saying each phrase, then talking. Returns where.
fn record(config: &Config) -> Result<PathBuf, String> {
    // One voicy at a time: the other would obey what is said here.
    let _bus = switch::session_bus()?;
    let (mut ears, left_out) = Ears::new(Respond::nothing(config))?;
    warn(&left_out);
    let phrases = ears.vosk.phrases().to_vec();
    let dir = std::env::temp_dir().join(format!("voicy-tune-{}", record::local_time()));
    println!(
        "voicy will record you, on the microphone it listens on, into\n  {}\n\
         First {} phrases to say, one at a time, {} times each; then {} minutes of\n\
         ordinary talk. Nothing is switched to, or opened.",
        dir.display(),
        phrases.len(),
        TAKES.len(),
        TALK.as_secs() / 60
    );
    if !sys::ask("Ready?", true)? {
        return Err("nothing recorded".into());
    }
    record::create_dir(&dir)?;
    let audio::Microphone {
        stream: _stream,
        name,
        mut frames,
        ..
    } = audio::microphone(
        config.listen.microphone.as_deref(),
        || false,
        config.listen.buffer,
    )?;
    println!("Listening on {name}.");

    for how in TAKES {
        println!("\nSay each one {how}:");
        for (phrase, command) in &phrases {
            // Kept from one try to the next: the phrase may start in the first.
            let (mut samples, mut spoke) = (vec![], false);
            for otherwise in ["once more", "skipped"] {
                println!("  {phrase}");
                spoke = said(&mut frames, &mut ears, *command, &mut samples)?;
                if spoke {
                    break;
                }
                println!("    nothing heard: {otherwise}");
            }
            if spoke {
                let name = format!("{}_said_{}.wav", record::local_time(), record::slug(phrase));
                record::write(&dir.join(name), &samples)?;
            }
        }
    }

    println!(
        "\nNow talk for {} minutes, about anything but these commands; or play a video.",
        TALK.as_secs() / 60
    );
    let mut samples = vec![];
    listen(&mut frames, &mut ears, TALK, |frame, heard| {
        samples.extend_from_slice(frame);
        if let Some(command) = heard.and_then(|heard| heard.obeyed) {
            println!("  by mistake: {}", config.commands[command].first_phrase());
        }
        false
    })?;
    let name = format!("{}_talk.wav", record::local_time());
    record::write(&dir.join(name), &samples)?;
    Ok(dir)
}

/// One take of a phrase, added to `samples`; shows whether voicy heard it.
/// False when no speech came.
fn said(
    frames: &mut impl Iterator<Item = Result<Frame, String>>,
    ears: &mut Ears<'_>,
    command: usize,
    samples: &mut Vec<i16>,
) -> Result<bool, String> {
    let (mut spoke, mut obeyed) = (false, false);
    let (mut listened, mut after) = (Duration::ZERO, Duration::ZERO);
    listen(frames, ears, TAKE + AFTER, |frame, heard| {
        samples.extend_from_slice(frame);
        if let Some(heard) = heard {
            spoke |= heard.decoded;
            obeyed |= heard.obeyed == Some(command);
        }
        listened += FRAME_DURATION;
        if obeyed {
            after += FRAME_DURATION;
            after >= AFTER
        } else {
            listened >= TAKE
        }
    })?;
    if spoke {
        println!("    {}", if obeyed { "heard" } else { "not recognized" });
    }
    Ok(spoke)
}

/// Feeds `ears` for at most `time`, until `done` says so.
fn listen(
    frames: &mut impl Iterator<Item = Result<Frame, String>>,
    ears: &mut Ears<'_>,
    time: Duration,
    mut done: impl FnMut(&Frame, Option<Heard>) -> bool,
) -> Result<(), String> {
    let mut listened = Duration::ZERO;
    while listened < time {
        let frame = frames.next().ok_or("the microphone stopped")??;
        listened += FRAME_DURATION;
        if done(&frame, ears.hear(&frame, Duration::ZERO)) {
            break;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const CURRENT: Settings = Settings {
        min_confidence: 0.6,
        gain: 2.0,
        while_speaking_confidence: 0.9,
    };

    fn missed(missed: usize) -> Mistakes {
        Mistakes {
            missed,
            ..Mistakes::default()
        }
    }

    #[test]
    fn the_grid_starts_with_the_current_settings_once() {
        let grid = grid(CURRENT);
        assert_eq!(grid[0], CURRENT);
        assert_eq!(grid.iter().filter(|&&s| s == CURRENT).count(), 1);
    }

    #[test]
    fn the_best_makes_fewer_mistakes_or_changes_least() {
        let near = Settings {
            min_confidence: 0.7,
            ..CURRENT
        };
        let far = Settings {
            gain: 1.0,
            ..CURRENT
        };
        let best = |now, far_, near_| {
            best(&[
                (CURRENT, missed(now)),
                (far, missed(far_)),
                (near, missed(near_)),
            ])
            .0
        };
        assert_eq!(best(1, 1, 1), CURRENT);
        assert_eq!(best(2, 1, 1), near);
        assert_eq!(best(2, 0, 1), far);
    }
}
