//! Learns the user's voice on this microphone, and suggests the `min_confidence`
//! that hears it best: records the user, then replays the recordings with several.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::audio::Source;
use crate::config::Config;
use crate::replay::{self, Mistakes, Recording};
use crate::segmenter::{FRAME_DURATION, Frame};
use crate::voice::{self, Voices};
use crate::vosk::{Model, Vosk};
use crate::{Ears, Heard, Respond, audio, jsonc, record, service, switch, sys, warn};

/// How each phrase is said, in turn.
const TAKES: [&str; 3] = ["as usual", "fast", "softly, or from further away"];
/// How long the user has to say a phrase.
const TAKE: Duration = Duration::from_secs(4);
/// What is recorded after the phrase was heard.
const AFTER: Duration = Duration::from_millis(800);
/// Speech without a command, where any command is a mistake.
const TALK: Duration = Duration::from_secs(60);

/// The `min_confidence`s tried.
const TRIED: [f64; 5] = [0.5, 0.6, 0.7, 0.8, 0.9];

/// `voicy learn`: from the recordings in `dir`, or from new ones.
pub fn run(path: &Path, dir: Option<PathBuf>) -> Result<(), String> {
    let config = Config::load(path)?;
    // A folder's voice is left unlearnt: which microphone heard it is unknown.
    let (dir, recorded) = if let Some(dir) = dir {
        (dir, None)
    } else {
        let (dir, microphone) = record(&config)?;
        (dir, Some(microphone))
    };
    let recordings = replay::load(&dir, &config)?;
    if let Some(microphone) = &recorded
        && let Err(e) = learn_voice(&config, &recordings, microphone)
    {
        warn(&[format!("your voice isn't learnt: {e}")]);
    }
    // Tried as voicy listens: obeying only these.
    let voices = usable_voices(&config).unwrap_or_else(|e| {
        warn(&[format!("any voice is obeyed: {e}")]);
        Voices::default()
    });
    let current = config.min_confidence;
    println!(
        "\nTrying other values of min_confidence on {}...",
        replay::describe(&recordings)
    );
    let results = try_all(&config, &recordings, &voices, &to_try(current))?;
    let (now, (best, mistakes)) = (results[0].1, best(&results));
    println!("\nYour min_confidence, {current:?}: {now}");
    if same(best, current) {
        println!("No other does better: keep it.");
    } else {
        println!("Suggested, {best:?}: {mistakes}\n");
        if now.total() - mistakes.total() == 1 {
            println!("Only one mistake fewer: it may be chance. Kept.");
        } else if sys::ask("Apply it?", true)? {
            // The recordings' place comes last: say it all the same.
            if let Err(e) = apply(path, best).and_then(|()| service::reload()) {
                warn(&[e]);
            }
        }
    }
    print_hard_phrases(&with(&config, best), &recordings, voices)?;
    println!("\nThe recordings are in {}", dir.display());
    if recorded.is_some() {
        println!(
            "until the next reboot: move them to keep them. To start voicy again:\n  \
             voicy start"
        );
    }
    Ok(())
}

fn with(config: &Config, min_confidence: f64) -> Config {
    let mut config = config.clone();
    config.min_confidence = min_confidence;
    config
}

fn same(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

/// `current` first, then every other.
fn to_try(current: f64) -> Vec<f64> {
    let others = TRIED.into_iter().filter(|&other| !same(other, current));
    std::iter::once(current).chain(others).collect()
}

/// The fewest mistakes, the first of `results` being the user's `min_confidence`;
/// between equals, the nearest to it.
fn best(results: &[(f64, Mistakes)]) -> (f64, Mistakes) {
    let (current, _) = results[0];
    let distance = |confidence: f64| (confidence - current).abs();
    (results.iter().copied())
        .min_by(|(a, x), (b, y)| {
            (x.total().cmp(&y.total())).then(distance(*a).total_cmp(&distance(*b)))
        })
        .unwrap_or(results[0])
}

/// The voices voicy obeys, once it can tell them from others.
fn usable_voices(config: &Config) -> Result<Voices, String> {
    let voices = Voices::load()?;
    let (mut ears, _) = Ears::new(Respond::nothing(config))?;
    ears.obey_only(voices.clone())?;
    Ok(voices)
}

/// Learns the user's voice from `recordings`: the phrases said, and the talk.
fn learn_voice(
    config: &Config,
    recordings: &[Recording],
    microphone: &Source,
) -> Result<(), String> {
    let (mut vosk, _) = Vosk::new(&Model::load()?, config.phrases())?;
    vosk.print_voices()?;
    let prints: Vec<Vec<f32>> = recordings
        .iter()
        .filter_map(|recording| voice::print(&mut vosk, &recording.samples()))
        .collect();
    let mut voices = Voices::load()?;
    voices.learn(microphone, &prints)?;
    let mut similarities: Vec<f32> = prints
        .iter()
        .map(|print| voices.similarity(print))
        .collect();
    similarities.sort_by(f32::total_cmp);
    println!(
        "\nYour voice on {} is learnt, from {} recordings (the least like it: {:.2?}).",
        microphone.description,
        prints.len(),
        &similarities[..similarities.len().min(3)]
    );
    println!(
        "From now on, voicy obeys only the {} learnt.",
        sys::plural(voices.len(), "voice")
    );
    Ok(())
}

/// Writes `min_confidence` into the config at `path`, comments kept.
fn apply(path: &Path, min_confidence: f64) -> Result<(), String> {
    let text = std::fs::read_to_string(path).map_err(sys::at(path))?;
    let value = format!("{min_confidence:?}");
    let text = jsonc::set(&text, "min_confidence", &value).ok_or_else(|| {
        format!(
            "couldn't change {}; put this in it: \"min_confidence\": {value},",
            path.display()
        )
    })?;
    Config::parse(&text)?;
    sys::write(path, &text)?;
    println!("Applied to {}.", path.display());
    Ok(())
}

/// Replays `recordings` with each of `tries`, all at once: each loads a model of
/// its own, about 120 MB.
fn try_all(
    config: &Config,
    recordings: &[Recording],
    voices: &Voices,
    tries: &[f64],
) -> Result<Vec<(f64, Mistakes)>, String> {
    let replay = |min_confidence| {
        let config = with(config, min_confidence);
        let (mut ears, _) = Ears::new(Respond::nothing(&config))?;
        ears.obey_only(voices.clone())?;
        let mistakes = replay::replay(ears, recordings, |_, _, _| ());
        Ok((min_confidence, mistakes))
    };
    std::thread::scope(|scope| {
        let replays: Vec<_> = (tries.iter())
            .map(|&tried| scope.spawn(move || replay(tried)))
            .collect();
        (replays.into_iter())
            .map(|replay| replay.join().map_err(|_| "a replay crashed")?)
            .collect()
    })
}

/// What `config` gets wrong more than once: no setting helps, another phrase
/// may.
fn print_hard_phrases(
    config: &Config,
    recordings: &[Recording],
    voices: Voices,
) -> Result<(), String> {
    let mut missed = BTreeMap::<&str, usize>::new();
    let mut fired = BTreeMap::<&str, usize>::new();
    let (mut ears, _) = Ears::new(Respond::nothing(config))?;
    ears.obey_only(voices)?;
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

/// Records the user saying each phrase, then talking. Returns where, and on
/// which microphone.
fn record(config: &Config) -> Result<(PathBuf, Source), String> {
    // One voicy at a time: the other would obey what is said here.
    let _bus = switch::session_bus()?;
    let (mut ears, left_out) = Ears::new(Respond::nothing(config))?;
    warn(&left_out);
    // What learning the voice needs, before the user speaks for minutes.
    Voices::load()?;
    ears.vosk.print_voices()?;
    let phrases = ears.vosk.phrases().to_vec();
    let dir = std::env::temp_dir().join(format!("voicy-learn-{}", record::local_time()));
    println!(
        "voicy will record you, on the microphone it listens on, into\n  {}\n\
         First {} phrases to say, one at a time, {} times each; then {} minute of\n\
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
        source,
        stream,
        mut frames,
    } = audio::microphone(|| false)?;
    let source =
        source.ok_or("PipeWire doesn't say which microphone it is: check it is plugged in")?;
    println!("Listening on {}.", source.description);
    let again = |e| format!("{e}: your voice isn't learnt. Run `voicy learn` again");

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
            stream.still_on(&source).map_err(again)?;
            if spoke {
                let name = format!("{}_said_{}.wav", record::local_time(), record::slug(phrase));
                record::write(&dir.join(name), &samples)?;
            }
        }
    }

    println!(
        "\nNow talk for {} minute, about anything but these commands: yourself, not a\n\
         video, as voicy learns your voice from it too.",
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
    stream.still_on(&source).map_err(again)?;
    let talk = format!("{}_talk.wav", record::local_time());
    record::write(&dir.join(talk), &samples)?;
    Ok((dir, source))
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
            spoke |= heard.kept;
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
        if done(&frame, ears.hear(&frame)) {
            break;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn missed(missed: usize) -> Mistakes {
        Mistakes {
            missed,
            ..Mistakes::default()
        }
    }

    #[test]
    fn the_current_one_is_tried_first_and_once() {
        assert_eq!(to_try(0.6), [0.6, 0.5, 0.7, 0.8, 0.9]);
        assert_eq!(to_try(0.65), [0.65, 0.5, 0.6, 0.7, 0.8, 0.9]);
    }

    #[test]
    fn the_best_makes_fewer_mistakes_or_changes_least() {
        let best = |now, far, near| {
            let tried = [(0.6, missed(now)), (0.9, missed(far)), (0.7, missed(near))];
            best(&tried).0
        };
        assert_eq!(best(1, 1, 1), 0.6);
        assert_eq!(best(2, 1, 1), 0.7);
        assert_eq!(best(2, 0, 1), 0.9);
    }
}
