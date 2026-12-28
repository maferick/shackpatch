//! Wire format: a 32-byte little-endian header followed by interleaved 16-bit PCM.
//!
//! | offset | type | field                                   |
//! |--------|------|-----------------------------------------|
//! | 0      | u32  | magic `SHKL`                            |
//! | 4      | u8   | version                                 |
//! | 5      | u8   | flags (bit 0: end, bit 1: second copy)  |
//! | 6      | u16  | channel count                           |
//! | 8      | u32  | stream id, random per sender run        |
//! | 12     | u32  | sequence number, +1 per packet          |
//! | 16     | u64  | position of the first sample frame      |
//! | 24     | u32  | sample rate                             |
//! | 28     | u16  | sample frames in this packet            |
//! | 30     | u16  | reserved, 0                             |

pub const MAGIC: u32 = u32::from_le_bytes(*b"SHKL");
pub const VERSION: u8 = 1;
pub const HEADER_LEN: usize = 32;
/// Largest payload that avoids IP fragmentation on a 1500-byte MTU (with room for IPv6 headers and
/// for the protection around it, see `secure`).
pub const MAX_SAMPLES: usize = 680;
pub const MAX_PACKET: usize = HEADER_LEN + MAX_SAMPLES * 2;
pub const FLAG_END: u8 = 1;
/// The same sound was sent before, see `twice`. Versions before 0.4 do not look at this.
pub const FLAG_AGAIN: u8 = 2;

/// A decoded packet. Fixed size, so it can travel through a lock-free queue without allocating.
#[derive(Clone, Copy, Debug)]
pub struct Packet {
    pub flags: u8,
    pub channels: u16,
    pub stream_id: u32,
    pub seq: u32,
    pub position: u64,
    pub sample_rate: u32,
    /// Total samples across all channels.
    pub len: usize,
    pub samples: [i16; MAX_SAMPLES],
}

#[derive(Debug, PartialEq, Eq)]
pub enum DecodeError {
    TooShort,
    BadMagic,
    BadVersion(u8),
    BadLength,
    BadField,
}

impl Packet {
    pub fn samples(&self) -> &[i16] {
        &self.samples[..self.len]
    }

    /// Largest sample, 0.0 to 1.0.
    pub fn peak(&self) -> f32 {
        self.samples().iter().map(|s| s.unsigned_abs()).max().unwrap_or(0) as f32 / 32768.0
    }

    pub fn is_end(&self) -> bool {
        self.flags & FLAG_END != 0
    }

    pub fn is_again(&self) -> bool {
        self.flags & FLAG_AGAIN != 0
    }

    /// Writes the packet to `out` and returns the number of bytes used.
    pub fn encode(&self, out: &mut [u8; MAX_PACKET]) -> usize {
        let frames = (self.len / self.channels.max(1) as usize) as u16;
        out[0..4].copy_from_slice(&MAGIC.to_le_bytes());
        out[4] = VERSION;
        out[5] = self.flags;
        out[6..8].copy_from_slice(&self.channels.to_le_bytes());
        out[8..12].copy_from_slice(&self.stream_id.to_le_bytes());
        out[12..16].copy_from_slice(&self.seq.to_le_bytes());
        out[16..24].copy_from_slice(&self.position.to_le_bytes());
        out[24..28].copy_from_slice(&self.sample_rate.to_le_bytes());
        out[28..30].copy_from_slice(&frames.to_le_bytes());
        out[30..32].fill(0);
        for (dst, s) in out[HEADER_LEN..].as_chunks_mut::<2>().0.iter_mut().zip(self.samples()) {
            dst.copy_from_slice(&s.to_le_bytes());
        }
        HEADER_LEN + self.len * 2
    }

    pub fn decode(b: &[u8]) -> Result<Packet, DecodeError> {
        if b.len() < HEADER_LEN {
            return Err(DecodeError::TooShort);
        }
        let u16_at = |i: usize| u16::from_le_bytes([b[i], b[i + 1]]);
        let u32_at = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
        if u32_at(0) != MAGIC {
            return Err(DecodeError::BadMagic);
        }
        if b[4] != VERSION {
            return Err(DecodeError::BadVersion(b[4]));
        }
        let channels = u16_at(6);
        let position = u32_at(16) as u64 | (u32_at(20) as u64) << 32;
        let sample_rate = u32_at(24);
        // The position limit keeps later `position + len` arithmetic from overflowing.
        if channels == 0 || sample_rate == 0 || position > u64::MAX / 4 {
            return Err(DecodeError::BadField);
        }
        let len = u16_at(28) as usize * channels as usize;
        if len > MAX_SAMPLES || b.len() != HEADER_LEN + len * 2 {
            return Err(DecodeError::BadLength);
        }
        let mut samples = [0i16; MAX_SAMPLES];
        for (s, c) in samples.iter_mut().zip(b[HEADER_LEN..].as_chunks::<2>().0) {
            *s = i16::from_le_bytes([c[0], c[1]]);
        }
        Ok(Packet {
            flags: b[5],
            channels,
            stream_id: u32_at(8),
            seq: u32_at(12),
            position,
            sample_rate,
            len,
            samples,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_packet() -> Packet {
        let mut samples = [0i16; MAX_SAMPLES];
        for (i, s) in samples.iter_mut().enumerate().take(480) {
            *s = (i as i16 - 240) * 136;
        }
        samples[0] = i16::MIN;
        samples[1] = i16::MAX;
        Packet {
            flags: FLAG_END,
            channels: 1,
            stream_id: 0xDEAD_BEEF,
            seq: 0x0102_0304,
            position: 0x0001_0203_0405_0607,
            sample_rate: 48_000,
            len: 480,
            samples,
        }
    }

    #[test]
    fn round_trip() {
        let p = sample_packet();
        let mut buf = [0u8; MAX_PACKET];
        let n = p.encode(&mut buf);
        assert_eq!(n, HEADER_LEN + 960);
        let q = Packet::decode(&buf[..n]).unwrap();
        assert_eq!(
            (q.flags, q.channels, q.stream_id, q.seq, q.position, q.sample_rate),
            (p.flags, p.channels, p.stream_id, p.seq, p.position, p.sample_rate)
        );
        assert_eq!(q.samples(), p.samples());
    }

    #[test]
    fn header_is_little_endian_at_fixed_offsets() {
        let mut buf = [0u8; MAX_PACKET];
        sample_packet().encode(&mut buf);
        assert_eq!(&buf[0..4], b"SHKL");
        assert_eq!(&buf[12..16], &[4, 3, 2, 1]);
        assert_eq!(&buf[16..24], &[7, 6, 5, 4, 3, 2, 1, 0]);
        assert_eq!(&buf[24..28], &[0x80, 0xBB, 0, 0]);
    }

    #[test]
    fn rejects_garbage() {
        let mut buf = [0u8; MAX_PACKET];
        let n = sample_packet().encode(&mut buf);
        assert_eq!(Packet::decode(&buf[..10]).unwrap_err(), DecodeError::TooShort);
        assert_eq!(Packet::decode(&buf[..n - 1]).unwrap_err(), DecodeError::BadLength);
        let mut bad = buf;
        bad[0] = 0;
        assert_eq!(Packet::decode(&bad[..n]).unwrap_err(), DecodeError::BadMagic);
        let mut bad = buf;
        bad[4] = 9;
        assert_eq!(Packet::decode(&bad[..n]).unwrap_err(), DecodeError::BadVersion(9));
        let mut bad = buf;
        bad[6] = 0;
        assert_eq!(Packet::decode(&bad[..n]).unwrap_err(), DecodeError::BadField);
        let mut bad = buf;
        bad[28..30].copy_from_slice(&u16::MAX.to_le_bytes());
        assert_eq!(Packet::decode(&bad[..n]).unwrap_err(), DecodeError::BadLength);
    }
}
