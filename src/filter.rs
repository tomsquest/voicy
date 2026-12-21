//! What is worth decoding: isolated, short speech.

use std::time::Duration;

use crate::config;
use crate::segmenter::Segment;

/// Why a speech is dropped, whatever it says: only isolated, short ones are
/// kept, commands, not conversation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rejection {
    /// A noise.
    Short,
    Long {
        max: Duration,
    },
    /// To the speech before.
    Close {
        gap: Duration,
        min: Duration,
    },
}

impl Rejection {
    pub fn of(segment: &Segment, listen: &config::Listen) -> Option<Self> {
        if segment.speech < listen.min_speech {
            return Some(Self::Short);
        }
        if segment.speech > listen.max_speech {
            return Some(Self::Long {
                max: listen.max_speech,
            });
        }
        let gap = segment.gap_before.filter(|&gap| gap < listen.min_gap)?;
        Some(Self::Close {
            gap,
            min: listen.min_gap,
        })
    }

    /// For the log.
    pub fn label(self) -> &'static str {
        match self {
            Self::Short => "too short",
            Self::Long { .. } => "too long",
            Self::Close { .. } => "too close",
        }
    }
}

/// For the log: the setting that rejects it.
impl std::fmt::Display for Rejection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Short => write!(f, "a noise"),
            Self::Long { max } => write!(f, "over max_speech_ms ({})", max.as_millis()),
            Self::Close { gap, min } => write!(
                f,
                "{} ms after other speech, under min_gap_ms ({})",
                gap.as_millis(),
                min.as_millis()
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
        let listen = config::Listen::default();
        let of = |speech, gap| Rejection::of(&segment(speech, gap), &listen);
        assert_eq!(of(800, None), None);
        assert_eq!(of(800, Some(3000)), None);
        assert_eq!(of(100, None), Some(Rejection::Short));
        assert_eq!(of(2500, None), Some(Rejection::Long { max: 2000 * MS }));
        let close = Rejection::Close {
            gap: 300 * MS,
            min: 500 * MS,
        };
        assert_eq!(of(800, Some(300)), Some(close));
    }
}
