//! Estimates the sender's schedule from packet arrival times.
//!
//! For every packet, `arrival time - time its last sample represents` is the same number plus
//! network jitter. Averaging that over about a second gives a steady clock for "how much audio
//! should have arrived by now", which measures buffer level without the packet-sized sawtooth
//! and without favouring early or late packets.

use crate::WIRE_RATE;

const NS_PER_SAMPLE: f64 = 1e9 / WIRE_RATE as f64;
/// One packet can only pull the average as if it were this far off.
const OUTLIER_NS: f64 = 5e6;
/// Beyond this the schedule itself has moved, for example because the sender paused.
const MOVED_NS: f64 = 50e6;
/// This many packets in a row off the same way mean the network path itself has changed.
const PATH_CHANGED: i32 = 50;

#[derive(Default)]
pub struct Schedule {
    offset: f64,
    packets: u32,
    newest_offset: f64,
    /// How many packets in a row were off by more than an outlier, in the same direction.
    off_in_a_row: i32,
}

impl Schedule {
    pub fn is_empty(&self) -> bool {
        self.packets == 0
    }

    pub fn on_packet(&mut self, end_position: u64, len: usize, at_ns: u64) {
        self.newest_offset = at_ns as f64 - end_position as f64 * NS_PER_SAMPLE;
        if self.packets == 0 {
            self.offset = self.newest_offset;
        }
        self.packets = self.packets.saturating_add(1);
        let weight = (1.0 / self.packets as f64).max(len as f64 / WIRE_RATE as f64);
        let off_by = self.newest_offset - self.offset;
        if off_by.abs() <= OUTLIER_NS {
            self.off_in_a_row = 0;
        } else {
            let sign = off_by.signum() as i32;
            self.off_in_a_row = (self.off_in_a_row * sign).max(0) * sign + sign;
        }
        self.offset += off_by.clamp(-OUTLIER_NS, OUTLIER_NS) * weight;
        if self.off_in_a_row.abs() >= PATH_CHANGED {
            self.restart();
        }
    }

    /// Call while nothing is playing: starts over if the newest packet is on a new schedule.
    pub fn restart_if_moved(&mut self) {
        if (self.newest_offset - self.offset).abs() > MOVED_NS {
            self.restart();
        }
    }

    /// Forgets the average and trusts the newest packet.
    pub fn restart(&mut self) {
        self.offset = self.newest_offset;
        self.packets = 1;
        self.off_in_a_row = 0;
    }

    /// The (fractional) sample position that should have arrived by now.
    pub fn position_at(&self, now_ns: u64) -> f64 {
        (now_ns as f64 - self.offset) / NS_PER_SAMPLE
    }
}
