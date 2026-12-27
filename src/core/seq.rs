//! Tracks sequence numbers of one stream to count lost, reordered and duplicated packets.

const WINDOW: usize = 1024;
/// A packet that is missing among this many of the newest ones may still be on its way, out of
/// order or as a second copy. It is not counted as lost yet.
const MAY_COME: u32 = 5;

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Arrival {
    InOrder,
    Reordered,
    Duplicate,
}

pub struct SeqTracker {
    started: bool,
    highest: u32,
    expected: u64,
    unique: u64,
    pub reordered: u64,
    pub duplicates: u64,
    /// `seen[seq % WINDOW]` for the last WINDOW sequence numbers.
    seen: [bool; WINDOW],
}

impl Default for SeqTracker {
    fn default() -> Self {
        SeqTracker {
            started: false,
            highest: 0,
            expected: 0,
            unique: 0,
            reordered: 0,
            duplicates: 0,
            seen: [false; WINDOW],
        }
    }
}

impl SeqTracker {
    pub fn on_packet(&mut self, seq: u32) -> Arrival {
        let slot = seq as usize % WINDOW;
        if !self.started {
            self.started = true;
            self.highest = seq;
            self.expected = 1;
            self.unique = 1;
            self.seen[slot] = true;
            return Arrival::InOrder;
        }
        let ahead = seq.wrapping_sub(self.highest) as i32;
        if ahead > 0 {
            for i in 1..=(ahead as usize).min(WINDOW) as u32 {
                self.seen[seq.wrapping_sub(i - 1) as usize % WINDOW] = false;
            }
            self.seen[slot] = true;
            self.highest = seq;
            self.expected += ahead as u64;
            self.unique += 1;
            return Arrival::InOrder;
        }
        let behind = ahead.unsigned_abs() as u64;
        if behind < WINDOW as u64 && self.seen[slot] {
            self.duplicates += 1;
            return Arrival::Duplicate;
        }
        self.seen[slot] |= behind < WINDOW as u64;
        self.reordered += 1;
        self.unique += 1;
        // Older than the first packet seen: the stream started earlier than we thought.
        self.expected = self.expected.max(behind + 1);
        Arrival::Reordered
    }

    /// Packets missing so far. Can go down again when a reordered packet turns up.
    pub fn lost(&self) -> u64 {
        self.expected.saturating_sub(self.unique)
    }

    /// The same without those that may still come.
    pub fn lost_for_good(&self) -> u64 {
        let recent = (MAY_COME as u64).min(self.expected) as u32;
        let open = (0..recent).filter(|i| !self.seen[self.highest.wrapping_sub(*i) as usize % WINDOW]).count();
        self.lost().saturating_sub(open as u64)
    }

    pub fn unique(&self) -> u64 {
        self.unique
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_loss_reorder_and_duplicates() {
        let mut t = SeqTracker::default();
        // 13 is lost, 11 arrives after 12, 14 arrives twice.
        let got: Vec<_> = [10, 12, 11, 14, 14, 15].map(|s| t.on_packet(s)).to_vec();
        use Arrival::*;
        assert_eq!(got, [InOrder, InOrder, Reordered, InOrder, Duplicate, InOrder]);
        assert_eq!((t.lost(), t.reordered, t.duplicates, t.unique()), (1, 1, 1, 5));
    }

    #[test]
    fn a_packet_is_only_lost_when_it_cannot_come_any_more() {
        let mut t = SeqTracker::default();
        let mut lost = vec![];
        for s in [u32::MAX - 1, 0, 1, u32::MAX, 3, 4, 5, 6, 7, 8] {
            t.on_packet(s);
            lost.push((t.lost(), t.lost_for_good()));
        }
        assert_eq!(lost, [(0, 0), (1, 0), (1, 0), (0, 0), (1, 0), (1, 0), (1, 0), (1, 0), (1, 1), (1, 1)]);
    }

    #[test]
    fn survives_wraparound_and_long_runs() {
        let mut t = SeqTracker::default();
        let start = u32::MAX - 3000;
        for i in 0..6000u32 {
            if i % 100 != 50 {
                t.on_packet(start.wrapping_add(i));
            }
        }
        assert_eq!((t.lost(), t.reordered, t.duplicates), (60, 0, 0));
    }

    #[test]
    fn large_gap_is_loss() {
        let mut t = SeqTracker::default();
        t.on_packet(0);
        t.on_packet(5000);
        assert_eq!(t.lost(), 4999);
        assert_eq!(t.on_packet(4999), Arrival::Reordered);
        assert_eq!(t.lost(), 4998);
    }
}
