//! The reusable engine: wire format, loss tracking, jitter buffer, resampler, drift control.
//!
//! Nothing in this library touches a sound card, a socket or the system clock. Callers pass in
//! packets, sample blocks and timestamps, which is also what makes it testable in simulated time.

pub mod core;

pub use crate::core::*;

/// Sample rate on the wire.
pub const WIRE_RATE: u32 = 48_000;
/// Channel count on the wire.
pub const WIRE_CHANNELS: u16 = 1;
