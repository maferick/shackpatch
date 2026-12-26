//! Turns a stream of 48 kHz mono samples into packets.

use crate::packet::{FLAG_END, MAX_SAMPLES, Packet};
use crate::{WIRE_CHANNELS, WIRE_RATE};

pub struct Packetizer {
    packet: Packet,
    frame: usize,
    gain: f32,
    /// Largest absolute sample since the last `take_peak`, after gain. Above 1.0 means clipping.
    peak: f32,
}

impl Packetizer {
    pub fn new(stream_id: u32, frame: usize, gain_db: f32) -> Self {
        assert!((1..=MAX_SAMPLES).contains(&frame));
        Packetizer {
            packet: Packet {
                flags: 0,
                channels: WIRE_CHANNELS,
                stream_id,
                seq: 0,
                position: 0,
                sample_rate: WIRE_RATE,
                len: 0,
                samples: [0; MAX_SAMPLES],
            },
            frame,
            gain: 10f32.powf(gain_db / 20.0),
            peak: 0.0,
        }
    }

    pub fn set_gain_db(&mut self, gain_db: f32) {
        self.gain = 10f32.powf(gain_db / 20.0);
    }

    /// Numbers the first sample. Call before the first `push`.
    pub fn start_at(&mut self, position: u64) {
        self.packet.position = position;
    }

    /// Adds one sample; calls `send` whenever that completes a packet.
    pub fn push(&mut self, sample: f32, send: impl FnOnce(&Packet)) {
        let v = sample * self.gain;
        self.peak = self.peak.max(v.abs());
        let p = &mut self.packet;
        p.samples[p.len] = (v * 32768.0).round() as i16; // saturates when clipping
        p.len += 1;
        if p.len == self.frame {
            send(p);
            p.position += p.len as u64;
            p.seq = p.seq.wrapping_add(1);
            p.len = 0;
        }
    }

    /// The marker that tells the receiver the stream ended on purpose. Any partial frame is
    /// dropped.
    pub fn end(&mut self) -> &Packet {
        self.packet.flags |= FLAG_END;
        self.packet.len = 0;
        &self.packet
    }

    pub fn take_peak(&mut self) -> f32 {
        std::mem::take(&mut self.peak)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packets_are_contiguous_and_scaled() {
        let mut p = Packetizer::new(7, 480, -6.0206);
        let mut got = vec![];
        for _ in 0..1000 {
            p.push(0.5, |k| got.push(*k));
        }
        assert_eq!(got.len(), 2);
        assert_eq!((got[1].seq, got[1].position, got[1].len), (1, 480, 480));
        assert_eq!(got[0].samples()[0], 8192);
        assert!(p.end().is_end());
    }

    #[test]
    fn unity_gain_is_bit_exact_and_clips_cleanly() {
        let mut p = Packetizer::new(7, 5, 0.0);
        let mut got = None;
        for v in [i16::MIN, -1, 0, 1, i16::MAX] {
            p.push(v as f32 / 32768.0, |k| got = Some(*k));
        }
        assert_eq!(got.unwrap().samples(), [i16::MIN, -1, 0, 1, i16::MAX]);
        for v in [2.0, -2.0, 1.0, -1.0, 0.0] {
            p.push(v, |k| got = Some(*k));
        }
        assert_eq!(got.unwrap().samples(), [i16::MAX, i16::MIN, i16::MAX, i16::MIN, 0]);
    }
}
