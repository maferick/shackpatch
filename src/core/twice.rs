//! Sends every sound packet a second time, a little later, so that one lost datagram does no harm.
//!
//! Losses on Wi-Fi come in bunches, so the copy does not go right behind the first. It must also
//! still arrive in time to be played. One packet later does both: it covers a bunch of up to 10 ms,
//! and with the normal buffer of 40 ms it still has some 10 ms to spare. Two packets later would
//! cover twice that, but leave nothing for a network that is slow as well.
//!
//! The second copy is a datagram of its own with the same sound in it. A mark tells the receiver, so
//! that it does not take the later arrival for a change in the timing, and can count what it saved.

use std::collections::VecDeque;

use crate::packet::{FLAG_AGAIN, Packet};

/// How much later the second copy goes, at the least.
pub const LATER_NS: u64 = 10_000_000;

#[derive(Default)]
pub struct Twice {
    waiting: VecDeque<(u64, Packet)>,
}

impl Twice {
    /// Call for every packet that goes out for the first time.
    pub fn add(&mut self, p: &Packet, now_ns: u64) {
        self.waiting.push_back((now_ns + LATER_NS, Packet { flags: p.flags | FLAG_AGAIN, ..*p }));
    }

    /// The next copy whose time has come.
    pub fn due(&mut self, now_ns: u64) -> Option<Packet> {
        self.waiting.pop_front_if(|(at, _)| *at <= now_ns).map(|(_, p)| p)
    }
}
