pub mod check;
pub mod child;
pub mod files;
pub mod time;
pub mod usage;

use std::fmt::Display;
use std::sync::atomic::{AtomicU32, Ordering};

pub fn warn(message: impl Display) {
    eprintln!("warning: {message}");
}

/// Unique among the voicys that run too, and fit for a D-Bus path.
pub fn unique_name() -> String {
    static NAMES: AtomicU32 = AtomicU32::new(0);
    let n = NAMES.fetch_add(1, Ordering::Relaxed);
    format!("voicy_{}_{n}", std::process::id())
}

pub fn plural(n: usize, word: &str) -> String {
    if n == 1 {
        format!("1 {word}")
    } else {
        format!("{n} {word}s")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_are_plural_but_one() {
        assert_eq!(plural(1, "problem"), "1 problem");
        assert_eq!(plural(0, "warning"), "0 warnings");
        assert_eq!(plural(3, "command"), "3 commands");
    }
}
