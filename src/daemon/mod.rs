//! `voicy run`: listens, does what it hears, and pauses, resumes and quits when asked.
//!
//! This is where the ears meet the desktop: neither knows the other.

pub mod instance;
pub mod journal;
pub mod paused;
mod recorder;
mod requests;
mod session;
mod tray;

use std::path::Path;

use crate::desktop::alerts::Alerts;
use crate::sys::{usage, warn};
use instance::Instance;
use paused::Paused;
use requests::Requests;

/// Listens until Quit, Ctrl+C or SIGTERM. SIGHUP reads the config again.
/// Without the tray, voicy exits when listening ends on its own.
pub fn run(config: &Path) -> Result<(), String> {
    usage::single_heap();
    // First: another voicy may be running, and this one must then do nothing.
    let instance = Instance::claim()?;
    let alerts = Alerts::new(instance.bus().clone());
    let requests = Requests::default();
    requests.take_signals()?;
    let tray = tray::spawn(requests.clone(), config.to_path_buf(), alerts.clone())
        .inspect_err(|message| warn(message))
        .ok();
    let show = |listening: bool| {
        instance.set_listening(listening);
        if let Some(tray) = &tray {
            tray.update(|tray| tray.listening = listening);
        }
    };

    // What Resume and Pause asked for last. A session that ends on its own (a
    // wrong config) leaves it, so that Reload starts it again.
    let mut listening = starts_listening(tray.is_some(), Paused::file().get());
    if !listening {
        eprintln!("starting paused, as it was left: Resume, in the tray, has it listen");
    }
    loop {
        // Requests sent before the session would end it at once.
        let Some(still) = requests.take(listening) else {
            return Ok(());
        };
        listening = still;
        if listening {
            show(true);
            let listened = session::listen(config, instance.bus(), &alerts, &requests);
            usage::release_memory();
            show(false);
            if tray.is_none() && !requests.interrupting() {
                // An error, for systemd to restart voicy. Not notified: it
                // would be again at each restart, every 5 s.
                return listened;
            }
            match listened {
                // Asked to pause meanwhile: the user knows.
                Err(message) if requests.interrupting() => {
                    eprintln!("stopping, as asked ({message})");
                }
                Err(message) => alerts.stopped(&message),
                Ok(()) => {}
            }
            eprintln!("not listening");
        }
        let Some(next) = requests.wait(listening) else {
            return Ok(());
        };
        listening = next;
    }
}

/// Without the tray, nothing could start it later: voicy listens anyway.
fn starts_listening(tray: bool, paused: Result<bool, String>) -> bool {
    let paused = paused.unwrap_or_else(|message| {
        warn(format_args!("was voicy paused? {message}"));
        false
    });
    if paused && !tray {
        warn("voicy was left paused, but listens: no tray to resume it from");
    }
    !tray || !paused
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_as_it_was_left() {
        assert!(starts_listening(true, Ok(false)));
        assert!(!starts_listening(true, Ok(true)));
        assert!(starts_listening(false, Ok(true)), "no tray");
        assert!(starts_listening(true, Err("unreadable".into())));
    }
}
