//! Sample-position-indexed jitter buffer.
//!
//! Packets are written to the slot their sample position says they belong in, so reordering
//! fixes itself and a lost packet leaves a hole that is concealed at playout. All storage is
//! allocated up front.

/// 2.7 s at 48 kHz.
const CAPACITY: u64 = 1 << 17;
/// Concealment starts from the last good sample and fades to silence with this per-sample factor
/// (time constant 2.5 ms), which avoids both a hard click and a held DC offset.
const FADE: f32 = 0.9917;

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Insert {
    Stored,
    /// Every sample was already present.
    Duplicate,
    /// The whole packet was for audio that has already been played.
    Late,
    /// The packet is so far ahead that the buffer was cleared and restarted at it.
    Restarted,
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Read {
    Sample(f32),
    /// Hole left by a lost or late packet; carries the concealment sample.
    Concealed(f32),
    /// Nothing at or beyond the play position.
    Empty(f32),
}

pub struct JitterBuffer {
    data: Vec<i16>,
    present: Vec<bool>,
    play: u64,
    end: u64,
    empty: bool,
    last: f32,
}

impl Default for JitterBuffer {
    fn default() -> Self {
        JitterBuffer {
            data: vec![0; CAPACITY as usize],
            present: vec![false; CAPACITY as usize],
            play: 0,
            end: 0,
            empty: true,
            last: 0.0,
        }
    }
}

fn slot(pos: u64) -> usize {
    (pos % CAPACITY) as usize
}

impl JitterBuffer {
    /// Forgets everything; the next packet defines the play position.
    pub fn clear(&mut self) {
        self.present.fill(false);
        self.empty = true;
        self.play = 0;
        self.end = 0;
    }

    pub fn insert(&mut self, position: u64, samples: &[i16]) -> Insert {
        if samples.is_empty() {
            return Insert::Duplicate;
        }
        let packet_end = position + samples.len() as u64;
        let mut result = Insert::Duplicate;
        if self.empty {
            self.empty = false;
            self.play = position;
            self.end = position;
        } else if packet_end <= self.play {
            return Insert::Late;
        } else if packet_end - self.play > CAPACITY {
            self.clear();
            self.empty = false;
            self.play = position;
            self.end = position;
            result = Insert::Restarted;
        }
        for (i, &s) in samples.iter().enumerate() {
            let pos = position + i as u64;
            if pos < self.play || self.present[slot(pos)] {
                continue;
            }
            self.data[slot(pos)] = s;
            self.present[slot(pos)] = true;
            if result == Insert::Duplicate {
                result = Insert::Stored;
            }
        }
        self.end = self.end.max(packet_end);
        result
    }

    /// Samples between the play position and the newest received sample, holes included.
    pub fn fill(&self) -> u64 {
        self.end - self.play
    }

    /// Position of the next sample to be read.
    pub fn play_position(&self) -> u64 {
        self.play
    }

    /// Takes the sample at the play position. The position does not advance on `Empty`.
    pub fn read(&mut self) -> Read {
        if self.play >= self.end {
            self.last *= FADE;
            return Read::Empty(self.last);
        }
        let i = slot(self.play);
        self.play += 1;
        if std::mem::take(&mut self.present[i]) {
            self.last = self.data[i] as f32 / 32768.0;
            Read::Sample(self.last)
        } else {
            self.last *= FADE;
            Read::Concealed(self.last)
        }
    }

    /// Drops audio so that `fill` becomes at most `keep` samples.
    pub fn skip_to_fill(&mut self, keep: u64) -> u64 {
        let skip = self.fill().saturating_sub(keep);
        for pos in self.play..self.play + skip {
            self.present[slot(pos)] = false;
        }
        self.play += skip;
        skip
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Packet `n` of 4 samples, holding 4n+1, 4n+2, ...
    fn pkt(n: u64) -> (u64, [i16; 4]) {
        let p = n * 4;
        (p, [1, 2, 3, 4].map(|k| p as i16 + k))
    }

    fn put(j: &mut JitterBuffer, n: u64) -> Insert {
        let (p, s) = pkt(n);
        j.insert(p, &s)
    }

    fn drain(j: &mut JitterBuffer) -> Vec<Option<i16>> {
        let mut out = vec![];
        loop {
            match j.read() {
                Read::Sample(s) => out.push(Some((s * 32768.0) as i16)),
                Read::Concealed(_) => out.push(None),
                Read::Empty(_) => return out,
            }
        }
    }

    #[test]
    fn reorder_is_repaired() {
        let mut j = JitterBuffer::default();
        for n in [0, 2, 1, 3] {
            assert_eq!(put(&mut j, n), Insert::Stored);
        }
        assert_eq!(j.fill(), 16);
        assert_eq!(drain(&mut j), (1..=16).map(Some).collect::<Vec<_>>());
    }

    #[test]
    fn loss_keeps_timing_and_fades_from_last_sample() {
        let mut j = JitterBuffer::default();
        put(&mut j, 0);
        put(&mut j, 2);
        let mut got = vec![];
        for _ in 0..12 {
            got.push(j.read());
        }
        assert_eq!(got[3], Read::Sample(4.0 / 32768.0));
        for r in &got[4..8] {
            let Read::Concealed(s) = r else { panic!("{r:?}") };
            assert!(*s > 0.0 && *s < 4.0 / 32768.0);
        }
        assert_eq!(got[8], Read::Sample(9.0 / 32768.0));
        assert!(matches!(j.read(), Read::Empty(_)));
    }

    #[test]
    fn duplicate_is_ignored() {
        let mut j = JitterBuffer::default();
        put(&mut j, 0);
        put(&mut j, 1);
        assert_eq!(j.insert(4, &[99; 4]), Insert::Duplicate);
        assert_eq!(drain(&mut j), (1..=8).map(Some).collect::<Vec<_>>());
    }

    #[test]
    fn late_packet_is_rejected_and_partly_late_is_used() {
        let mut j = JitterBuffer::default();
        put(&mut j, 0);
        put(&mut j, 2);
        for _ in 0..6 {
            j.read();
        }
        assert_eq!(put(&mut j, 0), Insert::Late);
        assert_eq!(put(&mut j, 1), Insert::Stored);
        assert_eq!(drain(&mut j), (7..=12).map(Some).collect::<Vec<_>>());
    }

    #[test]
    fn empty_does_not_advance() {
        let mut j = JitterBuffer::default();
        put(&mut j, 0);
        drain(&mut j);
        for _ in 0..100 {
            assert!(matches!(j.read(), Read::Empty(_)));
        }
        assert_eq!(put(&mut j, 1), Insert::Stored);
        assert_eq!(drain(&mut j), (5..=8).map(Some).collect::<Vec<_>>());
    }

    #[test]
    fn far_ahead_restarts_and_leaves_no_stale_samples() {
        let mut j = JitterBuffer::default();
        put(&mut j, 0);
        assert_eq!(j.insert(CAPACITY * 3, &[7; 4]), Insert::Restarted);
        assert_eq!(drain(&mut j), vec![Some(7); 4]);
        // One full lap later the same slots must read as holes, not as old audio.
        j.insert(CAPACITY * 4 - 4, &[8; 4]);
        assert!(drain(&mut j)[..100].iter().all(Option::is_none));
    }

    #[test]
    fn skip_drops_oldest() {
        let mut j = JitterBuffer::default();
        (0..4).for_each(|n| { put(&mut j, n); });
        assert_eq!(j.skip_to_fill(5), 11);
        assert_eq!(drain(&mut j), (12..=16).map(Some).collect::<Vec<_>>());
    }
}
