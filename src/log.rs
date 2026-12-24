//! voicy's log: a line for each thing that happens, for the user to see why voicy
//! did something or not. What happened comes first, in a column of its own; the
//! measures, `name=value`, follow the line's last ` | `.

use std::fmt::Display;
use std::os::unix::fs::MetadataExt as _;

use crate::config::Command;
use crate::sys::time;

/// Prints a line. The journal has the time already.
pub fn say(line: &str) {
    if in_journal() {
        println!("{line}");
    } else {
        let now = time::local_time();
        println!("{}:{}:{}  {line}", &now[9..11], &now[11..13], &now[13..15]);
    }
}

/// Whether stdout is the journal. `JOURNAL_STREAM` alone doesn't tell: what the
/// desktop starts, terminals included, inherits it.
fn in_journal() -> bool {
    let stdout = std::fs::metadata("/proc/self/fd/1");
    let journal = std::env::var("JOURNAL_STREAM");
    stdout
        .ok()
        .zip(journal.ok())
        .is_some_and(|(stdout, journal)| journal == format!("{}:{}", stdout.dev(), stdout.ino()))
}

/// What happened, in a column of its own, then the rest.
pub fn labelled(label: &str, text: impl Display) -> String {
    format!("{label:<11} {text}")
}

/// What happened to a command.
pub fn about(label: &str, command: &Command, text: impl Display) -> String {
    labelled(label, format_args!("{}: {text}", command.first_phrase()))
}
