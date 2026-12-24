//! One listening session: from the microphone to the ears, and from what they heard
//! to the desktop, the log and the recordings.

use std::path::{Path, PathBuf};
use std::time::Instant;

use zbus::Connection;

use super::journal::{self, Summary};
use super::recorder::Recorder;
use super::requests::Requests;
use crate::config::Config;
use crate::desktop::Desktop;
use crate::desktop::alerts::Alerts;
use crate::hearing::{Ears, Heard, Outcome};
use crate::log;
use crate::sound::microphone::{Microphone, Source};
use crate::speech::Model;
use crate::sys::{plural, usage, warn};
use crate::voice::{Obeyed, Voices};

/// Listens on the microphone until a request interrupts it: loads the config and the
/// networks, and frees them when done.
pub fn listen(
    config: &Path,
    bus: &Connection,
    alerts: &Alerts,
    requests: &Requests,
) -> Result<(), String> {
    let config = Config::load(config)?;
    let desktop = Desktop::new(&config, bus, alerts)?;
    let mut ears = ears(&config, alerts)?;
    let mut recorder = config.record_dir.clone().and_then(recorder);
    let mut microphone = Microphone::open(|| requests.interrupting())?;
    eprintln!("listening on {}", microphone.description());
    if let Some(source) = microphone.source() {
        hear_through(&mut ears, source);
    }

    let mut summary = Summary::start();
    let mut ended = Ok(());
    while let Some(frame) = microphone.next() {
        if let Some(change) = microphone.changed()
            && let Some(source) = microphone.source()
        {
            eprintln!("{change}");
            hear_through(&mut ears, source);
        }
        let frame = match frame {
            Ok(frame) => frame,
            Err(message) => {
                ended = Err(message);
                break;
            }
        };
        if let Some(recorder) = &mut recorder {
            recorder.push(&frame);
        }
        if let Some(mut heard) = ears.hear(&frame) {
            respond(&mut heard, &desktop);
            // After the response: nothing here delays it.
            let saved = recorder
                .as_mut()
                .and_then(|recorder| recorder.record(&heard));
            summary.add(heard.outcome);
            log::say(&journal::line(&heard, &config, saved.as_deref()));
        }
    }
    eprintln!("{}", summary.text(ears.stats()));
    ended
}

/// The networks, loaded, and obeying the voices learnt.
fn ears(config: &Config, alerts: &Alerts) -> Result<Ears, String> {
    let started = Instant::now();
    let (mut ears, problems) = Ears::new(&Model::load()?, config)?;
    problems.iter().for_each(warn);
    match Voices::load() {
        Ok(voices) => ears.obey_only(voices),
        // Rather any voice than none: voicy must listen.
        Err(message) => alerts.any_voice(&message),
    }
    // What only loading took: half of it.
    usage::release_memory();
    eprintln!(
        "voicy {}: {}, loaded in {:.1} s",
        env!("CARGO_PKG_VERSION"),
        plural(ears.phrases().len(), "phrase"),
        started.elapsed().as_secs_f32()
    );
    Ok(ears)
}

/// Goes on without it, if it can't record.
fn recorder(dir: PathBuf) -> Option<Recorder> {
    let shown = dir.display().to_string();
    Recorder::new(dir)
        .inspect(|_| eprintln!("recording each decoded segment into {shown}"))
        .inspect_err(|message| warn(format_args!("not recording: {message}")))
        .ok()
}

fn hear_through(ears: &mut Ears, microphone: &Source) {
    match ears.hear_through(microphone) {
        Obeyed::Any => {}
        Obeyed::Here => eprintln!("obeys only the voice learnt on it"),
        Obeyed::Elsewhere => warn(
            "your voice isn't learnt on this microphone: some commands may be ignored as \
             another's. Run `voicy learn` on it",
        ),
    }
}

/// Shows a command, then does it: the user sees at once that voicy heard.
fn respond(heard: &mut Heard, desktop: &Desktop) {
    match heard.outcome {
        Outcome::Obeyed(command) => {
            heard.steps.time("notify", || desktop.show(command));
            desktop.start(command);
        }
        Outcome::Unsure(command) => desktop.show_unsure(command),
        Outcome::OtherVoice(_) | Outcome::Dropped(_) | Outcome::TooLong | Outcome::NoMatch => {}
    }
}
