//! Learns the user's voice on this microphone, and suggests the `min_confidence`
//! that hears it best: records the user, then replays the recordings with several.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use super::replay::{self, Mistakes, Recording};
use super::{service, terminal};
use crate::config::{self, Config};
use crate::daemon::instance::Instance;
use crate::hearing::segments::speeches;
use crate::hearing::{Ears, Heard};
use crate::sound::microphone::{Microphone, Source};
use crate::sound::{FRAME_DURATION, Frame, recordings};
use crate::speech::Model;
use crate::sys::{time, warn};
use crate::voice::Voices;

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
    let model = Model::load()?;
    // A folder's voice is left unlearnt: which microphone heard it is unknown.
    let (dir, recorded) = if let Some(dir) = dir {
        (dir, None)
    } else {
        let (dir, microphone, voices) = record(&config, &model)?;
        (dir, Some((microphone, voices)))
    };
    let recordings = replay::load(&dir, &config)?;
    let microphone = recorded.map(|(microphone, voices)| {
        if let Err(e) = learn_voice(voices, &recordings, &microphone) {
            warn(format_args!("your voice isn't learnt: {e}"));
        }
        microphone
    });
    // Tried as voicy listens: obeying only these.
    let mut voices = Voices::load().unwrap_or_else(|e| {
        warn(format_args!("any voice is obeyed: {e}"));
        Voices::default()
    });
    if let Some(microphone) = &microphone {
        voices.hear_through(microphone);
    }
    let current = config.min_confidence;
    println!(
        "\nTrying other values of min_confidence on {}...",
        replay::describe(&recordings)
    );
    let results = try_all(&config, &model, &recordings, &voices, &to_try(current))?;
    let (now, (best, mistakes)) = (results[0].1, best(&results));
    println!("\nYour min_confidence, {current:?}: {now}");
    if same(best, current) {
        println!("No other does better: keep it.");
    } else {
        println!("Suggested, {best:?}: {mistakes}\n");
        if now.total() - mistakes.total() == 1 {
            println!("Only one mistake fewer: it may be chance. Kept.");
        } else if terminal::ask("Apply it?", true)? {
            // The recordings' place comes last: say it all the same.
            if let Err(e) = apply(path, best).and_then(|()| service::reload()) {
                warn(e);
            }
        }
    }
    print_hard_phrases(&with(&config, best), &model, &recordings, voices)?;
    println!("\nThe recordings are in {}", dir.display());
    if microphone.is_some() {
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

/// Has `voices` learn the user's from `recordings`: the phrases said, and the talk.
fn learn_voice(
    mut voices: Voices,
    recordings: &[Recording],
    microphone: &Source,
) -> Result<(), String> {
    let speeches: Vec<Vec<i16>> = recordings
        .iter()
        .flat_map(|recording| speeches(&recording.frames))
        .collect();
    let mut similarities = voices.learn(microphone, &speeches)?;
    similarities.sort_by(f32::total_cmp);
    println!(
        "\nYour voice on {} is learnt, from {} speeches (the least like it: {:.2?}).",
        microphone.description,
        similarities.len(),
        &similarities[..similarities.len().min(3)]
    );
    println!("From now on, voicy obeys only this voice there.");
    Ok(())
}

fn apply(path: &Path, min_confidence: f64) -> Result<(), String> {
    config::set_min_confidence(path, min_confidence)?;
    println!("Applied to {}.", path.display());
    Ok(())
}

/// Replays `recordings` with each of `tries`, all at once.
fn try_all(
    config: &Config,
    model: &Arc<Model>,
    recordings: &[Recording],
    voices: &Voices,
    tries: &[f64],
) -> Result<Vec<(f64, Mistakes)>, String> {
    let replay = |min_confidence| {
        let config = with(config, min_confidence);
        let (mut ears, _) = Ears::new(model, &config)?;
        ears.obey_only(voices.clone());
        let mistakes = replay::replay(ears, recordings, |_, _, _, _| ());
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
    model: &Arc<Model>,
    recordings: &[Recording],
    voices: Voices,
) -> Result<(), String> {
    let mut missed = BTreeMap::<&str, usize>::new();
    let mut fired = BTreeMap::<&str, usize>::new();
    let (mut ears, _) = Ears::new(model, config)?;
    ears.obey_only(voices);
    replay::replay(ears, recordings, |recording, _, heard, _| {
        let expected = recording.expected.as_ref();
        let obeyed = || heard.iter().filter_map(Heard::obeyed);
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

/// Records the user saying each phrase, then talking. Returns the recordings'
/// directory, the microphone, and the voices, ready to learn theirs.
fn record(config: &Config, model: &Arc<Model>) -> Result<(PathBuf, Source, Voices), String> {
    // One voicy at a time: the other would obey what is said here.
    let _instance = Instance::claim()?;
    let (mut ears, problems) = Ears::new(model, config)?;
    problems.iter().for_each(warn);
    // Before the user speaks for minutes: this may fail.
    let voices = Voices::to_learn()?;
    let phrases = ears.phrases().to_vec();
    let dir = std::env::temp_dir().join(format!("voicy-learn-{}", time::local_time()));
    println!(
        "voicy will record you, on the microphone it listens on, into\n  {}\n\
         First {} phrases to say, one at a time, {} times each; then {} minute of\n\
         ordinary talk. Nothing is switched to, or opened.",
        dir.display(),
        phrases.len(),
        TAKES.len(),
        TALK.as_secs() / 60
    );
    if !terminal::ask("Ready?", true)? {
        return Err("nothing recorded".into());
    }
    recordings::create_dir(&dir)?;
    let mut microphone = Microphone::open(|| false)?;
    let Some(source) = microphone.source().cloned() else {
        return Err("PipeWire doesn't say which microphone it is: check it is plugged in".into());
    };
    println!("Listening on {}.", microphone.description());
    let again = |e| format!("{e}: your voice isn't learnt. Run `voicy learn` again");

    for how in TAKES {
        println!("\nSay each one {how}:");
        for (phrase, command) in &phrases {
            // Kept from one try to the next: the phrase may start in the first.
            let (mut samples, mut spoke) = (vec![], false);
            for otherwise in ["once more", "skipped"] {
                println!("  {phrase}");
                spoke = said(&mut microphone, &mut ears, *command, &mut samples)?;
                if spoke {
                    break;
                }
                println!("    nothing heard: {otherwise}");
            }
            microphone.check_unchanged().map_err(again)?;
            if spoke {
                recordings::write(&dir.join(recordings::name_said(phrase)), &samples)?;
            }
        }
    }

    println!(
        "\nNow talk for {} minute, about anything but these commands: yourself, not a\n\
         video, as voicy learns your voice from it too.",
        TALK.as_secs() / 60
    );
    let mut samples = vec![];
    listen(&mut microphone, &mut ears, TALK, |frame, heard| {
        samples.extend_from_slice(frame);
        if let Some(command) = heard.and_then(|heard| heard.obeyed()) {
            println!("  by mistake: {}", config.commands[command].first_phrase());
        }
        false
    })?;
    microphone.check_unchanged().map_err(again)?;
    recordings::write(&dir.join(recordings::name_talk()), &samples)?;
    Ok((dir, source, voices))
}

/// One take of a phrase, added to `samples`; shows whether voicy heard it.
/// False when no speech came.
fn said(
    frames: &mut impl Iterator<Item = Result<Frame, String>>,
    ears: &mut Ears,
    command: usize,
    samples: &mut Vec<i16>,
) -> Result<bool, String> {
    let (mut spoke, mut obeyed) = (false, false);
    let (mut listened, mut after) = (Duration::ZERO, Duration::ZERO);
    listen(frames, ears, TAKE + AFTER, |frame, heard| {
        samples.extend_from_slice(frame);
        if let Some(heard) = heard {
            spoke |= !heard.is_conversation();
            obeyed |= heard.obeyed() == Some(command);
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
    ears: &mut Ears,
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
