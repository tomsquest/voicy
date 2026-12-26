pub mod microphone;
pub mod recordings;

use std::time::Duration;

pub const SAMPLE_RATE: u32 = 16_000;
/// What earshot expects: 16 ms at 16 kHz.
pub const FRAME: usize = 256;
pub const FRAME_DURATION: Duration = Duration::from_millis(16);

pub type Frame = [i16; FRAME];
