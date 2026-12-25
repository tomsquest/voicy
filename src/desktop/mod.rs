//! All that depends on KDE Plasma 6 is in here: another desktop would change nothing
//! else.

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

pub struct Desktop {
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

    pub fn show(&self, command: usize) {
        if let Some(notifier) = &self.notifier {
            notifier.done(command);
        }
    }

    pub fn show_unsure(&self, command: usize) {
        if let Some(notifier) = &self.notifier {
            notifier.unsure(command);
        }
    }

    pub fn start(&self, command: usize) {
        self.actor.start(command);
    }
}
