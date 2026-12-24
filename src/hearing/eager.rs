//! Finds a command while the user still speaks, from what is heard so far.

use std::time::Duration;

/// Speech between two looks.
const LOOK: Duration = Duration::from_millis(32);
/// The least confidence to obey while the user still speaks: half a word is easier
/// to mistake than a whole one.
pub const MIN_CONFIDENCE: f64 = 0.9;

/// The looks at one segment.
#[derive(Default)]
pub struct Eager {
    next: Duration,
    /// The command the last look found, for sure.
    last: Option<usize>,
}

impl Eager {
    /// Whether to look, after this much speech.
    pub fn is_due(&self, speech: Duration) -> bool {
        speech >= self.next
    }

    /// Takes the command found after `speech`; returns whether it confirms the
    /// look before: the start of a word alone may pass for a command.
    pub fn confirms(&mut self, speech: Duration, command: Option<usize>) -> bool {
        self.next = speech + LOOK;
        let before = std::mem::replace(&mut self.last, command);
        command.is_some() && command == before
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
        assert!(!eager.confirms(200 * MS, None));
        assert!(!eager.is_due(216 * MS));
        assert!(eager.is_due(232 * MS));
        assert!(!eager.confirms(232 * MS, Some(1)));
        assert!(eager.confirms(264 * MS, Some(1)));
    }

    #[test]
    fn another_command_or_none_starts_over() {
        let mut eager = Eager::default();
        assert!(!eager.confirms(200 * MS, Some(1)));
        assert!(!eager.confirms(232 * MS, Some(2)));
        assert!(!eager.confirms(264 * MS, None));
        assert!(!eager.confirms(296 * MS, Some(2)));
        assert!(eager.confirms(328 * MS, Some(2)));
    }
}
