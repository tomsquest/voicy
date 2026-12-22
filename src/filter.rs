//! What is worth decoding: isolated, short speech.

use std::time::Duration;

use crate::segmenter::{FRAME_DURATION, MIN_SPEECH, Segment};

/// Longer speech is conversation: 2 s.
pub const MAX_SPEECH: Duration = FRAME_DURATION.saturating_mul(MAX_SPEECH_FRAMES);
pub const MAX_SPEECH_FRAMES: u32 = 125;
/// The silence needed before a command: it isn't said in the middle of a sentence.
const MIN_GAP: Duration = Duration::from_millis(500);

/// Why a speech is dropped, whatever it says: only isolated, short ones are
/// kept, commands, not conversation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rejection {
    /// A noise.
    Short,
    Long,
    /// To the speech before.
    Close {
        gap: Duration,
    },
}

impl Rejection {
    pub fn of(segment: &Segment) -> Option<Self> {
        if segment.speech < MIN_SPEECH {
            return Some(Self::Short);
        }
        if segment.speech > MAX_SPEECH {
            return Some(Self::Long);
        }
        let gap = segment.gap_before.filter(|&gap| gap < MIN_GAP)?;
        Some(Self::Close { gap })
    }

    /// For the log.
    pub fn label(self) -> &'static str {
        match self {
            Self::Short => "too short",
            Self::Long => "too long",
            Self::Close { .. } => "too close",
        }
    }
}

/// For the log: the limit that rejects it.
impl std::fmt::Display for Rejection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Short => write!(f, "a noise"),
            Self::Long => write!(f, "over {} ms", MAX_SPEECH.as_millis()),
            Self::Close { gap } => write!(
                f,
                "{} ms after other speech, under {} ms",
                gap.as_millis(),
                MIN_GAP.as_millis()
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    fn segment(speech_ms: u32, gap_ms: Option<u32>) -> Segment {
        Segment {
            samples: vec![],
            speech: MS * speech_ms,
            gap_before: gap_ms.map(|ms| MS * ms),
        }
    }

    #[test]
    fn the_filter_keeps_isolated_short_speech() {
        let of = |speech, gap| Rejection::of(&segment(speech, gap));
        assert_eq!(of(800, None), None);
        assert_eq!(of(800, Some(3000)), None);
        assert_eq!(of(100, None), Some(Rejection::Short));
        assert_eq!(of(2500, None), Some(Rejection::Long));
        let close = Rejection::Close { gap: 300 * MS };
        assert_eq!(of(800, Some(300)), Some(close));
    }
}
