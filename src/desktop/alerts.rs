//! What went wrong, for the user: always a notification, even on Plasma, as there is
//! more to read than on its on-screen display, and it stays in the history.

use zbus::Connection;

use crate::desktop::bus::{self, Urgency};
use crate::sys::warn;

/// Says what went wrong, in the log and in a desktop notification.
#[derive(Clone)]
pub struct Alerts {
    bus: Connection,
}

impl Alerts {
    pub fn new(bus: Connection) -> Self {
        Self { bus }
    }

    /// voicy couldn't do `what`, e.g. "switch to firefox".
    pub fn failed(&self, what: &str, why: &str) {
        eprintln!("failed to {what}: {why}");
        self.show(Urgency::Normal, &format!("Failed to {what}"), why);
    }

    /// [`Self::failed`], for later: told why once known.
    pub fn on_failure(&self, what: String) -> impl FnOnce(&str) + Send + use<> {
        let alerts = self.clone();
        move |why| alerts.failed(&what, why)
    }

    /// voicy no longer listens: shown until the user closes it.
    pub fn stopped(&self, why: &str) {
        eprintln!("voicy: {why}");
        self.show(Urgency::Critical, "voicy stopped listening", why);
    }

    /// voicy can't tell the user's voice, though it learnt it: shown until the
    /// user closes it.
    pub fn any_voice(&self, why: &str) {
        warn(format_args!("any voice is obeyed: {why}"));
        self.show(
            Urgency::Critical,
            "voicy obeys any voice, not only yours",
            why,
        );
    }

    fn show(&self, urgency: Urgency, summary: &str, body: &str) {
        bus::notify(&self.bus, "dialog-error", (summary, body), urgency);
    }
}
