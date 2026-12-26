use std::time::Duration;

const LOOK_INTERVAL: Duration = Duration::from_millis(32);
/// Half a word is easier to mistake than a whole one.
pub const MIN_CONFIDENCE: f64 = 0.9;

#[derive(Default)]
pub struct Eager {
    next: Duration,
    last: Option<usize>,
}

impl Eager {
    pub fn is_due(&self, speech: Duration) -> bool {
        speech >= self.next
    }

    /// Whether it confirms the look before: the start of a word alone may pass for a
    /// command.
    pub fn confirms(&mut self, speech: Duration, command: Option<usize>) -> bool {
        self.next = speech + LOOK_INTERVAL;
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
