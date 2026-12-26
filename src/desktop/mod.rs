//! Does what the commands ask for on KDE Plasma 6, and shows it.
//!
//! Another desktop would change what is in here, and nothing else: voicy only says
//! which command it heard, and `voicy doctor` prints what [`checks`] finds.

mod actions;
pub mod alerts;
pub mod apps;
mod browser;
pub mod bus;
pub mod checks;
pub mod icons;
mod keyboard;
mod kwin;
mod notifier;
pub mod opener;
mod switcher;

use zbus::Connection;

use crate::config::Config;
use actions::Actor;
use alerts::Alerts;
use browser::Browser;
use kwin::Kwin;
use notifier::Notifier;
use switcher::Switcher;

/// The commands of a config, ready to be done. Each is told by its index there.
/// Once this is dropped, the actions not started yet never are.
pub struct Desktop {
    /// None when notifications are off.
    notifier: Option<Notifier>,
    actor: Actor,
}

impl Desktop {
    pub fn new(config: &Config, bus: &Connection, alerts: &Alerts) -> Result<Self, String> {
        let browser = Browser::new(config);
        let kwin = Kwin::new(bus.clone())?;
        let notifier = Notifier::new(config, bus, &kwin, browser.id.as_deref());
        let switcher = Switcher::new(kwin, alerts.clone())?;
        Ok(Self {
            notifier,
            actor: Actor::new(config, switcher, browser, alerts.clone()),
        })
    }

    /// Shows what a command does.
    pub fn show(&self, command: usize) {
        if let Some(notifier) = &self.notifier {
            notifier.done(command);
        }
    }

    /// Asks whether it was this command, heard too unsure to do it.
    pub fn show_unsure(&self, command: usize) {
        if let Some(notifier) = &self.notifier {
            notifier.unsure(command);
        }
    }

    /// Does a command, away from this thread. The log tells how it went, and an
    /// alert what failed.
    pub fn start(&self, command: usize) {
        self.actor.start(command);
    }
}
