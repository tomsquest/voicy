//! Always notifications, even on Plasma: there is more to read than on its on-screen
//! display, and they stay in the history.

use zbus::Connection;

use crate::desktop::bus::{self, Urgency};
use crate::sys::warn;

#[derive(Clone)]
pub struct Alerts {
    bus: Connection,
}

impl Alerts {
    pub fn new(bus: Connection) -> Self {
        Self { bus }
    }

    pub fn failed(&self, what: &str, why: &str) {
        eprintln!("failed to {what}: {why}");
        self.show(Urgency::Normal, &format!("Failed to {what}"), why);
    }

    pub fn on_failure(&self, what: String) -> impl FnOnce(&str) + Send + use<> {
        let alerts = self.clone();
        move |why| alerts.failed(&what, why)
    }

    pub fn stopped(&self, why: &str) {
        eprintln!("voicy: {why}");
        self.show(Urgency::Critical, "voicy stopped listening", why);
    }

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
