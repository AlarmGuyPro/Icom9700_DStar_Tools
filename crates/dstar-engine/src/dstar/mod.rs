//! D-STAR structures shared by the radio and reflector sides.

pub mod crc;
pub mod dsvt;
pub mod header;
pub mod slowdata;

pub use dsvt::{Dsvt, DsvtVoice};
pub use header::Header;

/// Bytes of AMBE voice in one 20 ms frame.
pub const AMBE_LEN: usize = 9;
/// Bytes of slow data in one 20 ms frame.
pub const SLOW_DATA_LEN: usize = 3;
/// Voice frames per superframe; the frame counter runs 0 to 20.
pub const FRAMES_PER_SUPERFRAME: u8 = 21;
/// Time between voice frames.
pub const FRAME_INTERVAL_MS: u64 = 20;

/// AMBE silence, used to pad and to end a stream.
pub const AMBE_SILENCE: [u8; AMBE_LEN] = [0x9E, 0x8D, 0x32, 0x88, 0x26, 0x1A, 0x3F, 0x61, 0xE8];
/// Slow data sync pattern sent on frame 0 of every superframe.
pub const SYNC_SLOW_DATA: [u8; SLOW_DATA_LEN] = [0x55, 0x2D, 0x16];
