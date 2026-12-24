//! Opens a page or a file in the app the user chose for it.

use std::ffi::OsStr;
use std::process::Command;

use crate::desktop::alerts::Alerts;
use crate::sys::child;

/// kde-open first: it starts the app in a systemd scope of its own, as kstart does,
/// so that it outlives voicy's service. xdg-open runs it as voicy's child unless it
/// knows the desktop is KDE.
pub const TOOLS: [&str; 2] = ["kde-open", "xdg-open"];

/// Doesn't wait for the app: an alert says that `what` failed, if it does later.
pub fn open(target: impl AsRef<OsStr>, what: &str, alerts: &Alerts) -> Result<(), String> {
    let run = |tool| {
        let mut open = Command::new(tool);
        child::spawn_quiet(open.arg(&target), alerts.on_failure(what.into()))
    };
    let [first, other] = TOOLS;
    run(first).or_else(|_| run(other))
}
