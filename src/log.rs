//! The measures, `name=value`, follow a line's last ` | `: an action may have others.

use std::fmt::Display;
use std::os::unix::fs::MetadataExt as _;

use crate::config::Command;
use crate::sys::time;

/// The journal has the time already.
pub fn say(line: &str) {
    if in_journal() {
        println!("{line}");
    } else {
        let now = time::local_time();
        println!("{}:{}:{}  {line}", &now[9..11], &now[11..13], &now[13..15]);
    }
}

/// `JOURNAL_STREAM` alone doesn't tell: what the desktop starts, terminals included,
/// inherits it.
fn in_journal() -> bool {
    let stdout = std::fs::metadata("/proc/self/fd/1");
    let journal = std::env::var("JOURNAL_STREAM");
    stdout
        .ok()
        .zip(journal.ok())
        .is_some_and(|(stdout, journal)| journal == format!("{}:{}", stdout.dev(), stdout.ino()))
}

pub fn labelled(label: &str, text: impl Display) -> String {
    format!("{label:<11} {text}")
}

pub fn about(label: &str, command: &Command, text: impl Display) -> String {
    labelled(label, format_args!("{}: {text}", command.first_phrase()))
}
