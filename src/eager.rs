//! Finds a command while the user still speaks, from what Vosk hears so far.

use std::time::Duration;

/// Speech between two looks...
const SEARCH: Duration = Duration::from_millis(64);
/// ...and after a look that found a command, to find it again.
const CONFIRM: Duration = Duration::from_millis(32);
/// Looks in a row at something else than a command, after which the segment is
/// conversation: spares the CPU.
const MISSES: u32 = 2;
/// The least confidence to obey while the user still speaks: half a word is easier
/// to mistake than a whole one.
pub const MIN_CONFIDENCE: f64 = 0.9;

/// What a look heard.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Look {
    /// This command, for sure.
    Command(usize),
    /// Maybe the start of one.
    #[default]
    Maybe,
    /// Words no command starts with.
    Other,
}

/// The looks at one segment.
#[derive(Default)]
pub struct Eager {
    next: Duration,
    last: Look,
    misses: u32,
}

impl Eager {
    /// Whether to look, after this much speech.
    pub fn is_due(&self, speech: Duration) -> bool {
        self.misses < MISSES && speech >= self.next
    }

    /// Takes a look made after `speech`; returns whether it confirms the one
    /// before: the start of a word alone may pass for a command.
    pub fn confirms(&mut self, speech: Duration, look: Look) -> bool {
        let command = matches!(look, Look::Command(_));
        self.misses = if look == Look::Other {
            self.misses + 1
        } else {
            0
        };
        self.next = speech + if command { CONFIRM } else { SEARCH };
        let before = std::mem::replace(&mut self.last, look);
        command && look == before
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn a_command_heard_twice_is_confirmed() {
        let mut eager = Eager::default();
        assert!(eager.is_due(200 * MS));
        assert!(!eager.confirms(200 * MS, Look::Maybe));
        assert!(!eager.is_due(250 * MS));
        assert!(eager.is_due(264 * MS));
        assert!(!eager.confirms(264 * MS, Look::Command(1)));
        assert!(eager.is_due(296 * MS));
        assert!(eager.confirms(296 * MS, Look::Command(1)));
    }

    #[test]
    fn another_command_or_none_starts_over() {
        let mut eager = Eager::default();
        assert!(!eager.confirms(200 * MS, Look::Command(1)));
        assert!(!eager.confirms(232 * MS, Look::Command(2)));
        assert!(!eager.confirms(264 * MS, Look::Maybe));
        assert!(!eager.confirms(328 * MS, Look::Command(2)));
        assert!(eager.confirms(360 * MS, Look::Command(2)));
    }

    #[test]
    fn conversation_is_left_alone() {
        let mut eager = Eager::default();
        eager.confirms(200 * MS, Look::Other);
        eager.confirms(264 * MS, Look::Maybe);
        eager.confirms(328 * MS, Look::Other);
        assert!(eager.is_due(1000 * MS));
        eager.confirms(392 * MS, Look::Other);
        assert!(!eager.is_due(1000 * MS));
    }
}
