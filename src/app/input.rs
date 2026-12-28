//! 48 kHz mono samples from the tone generator, or for the `send` command from a sound card. The
//! window's cords get theirs from a `Station`.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering::Relaxed};

use anyhow::Result;
use shackpatch::WIRE_RATE;
use shackpatch::resample::Resampler;

use super::config::Channel;
use super::devices::{Endpoint, Health};
use super::{catch_up, now_ns};
use super::program::Program;

/// The channel choice, readable from the audio thread.
#[derive(Default)]
pub struct ChannelSwitch(AtomicU8);

impl ChannelSwitch {
    pub fn set(&self, c: Channel) {
        self.0.store(c as u8, Relaxed);
    }

    /// One mono sample from left and right.
    pub fn pick(&self, [left, right]: [f32; 2]) -> f32 {
        match self.0.load(Relaxed) {
            c if c == Channel::Left as u8 => left,
            c if c == Channel::Right as u8 => right,
            _ => (left + right) / 2.0,
        }
    }
}

pub enum Input {
    Tone { hz: f64, rate: f64, start_ns: u64, made: u64 },
    Device(DeviceInput),
    Program(Program),
}

pub struct DeviceInput {
    samples: rtrb::Consumer<f32>,
    /// None when the device already runs at 48 kHz, so samples pass through untouched.
    resampler: Option<Resampler>,
    health: Arc<Health>,
    dropped: Arc<AtomicU64>,
    _streams: Vec<cpal::Stream>,
}

impl Input {
    /// A sine at -6 dBFS whose clock runs `clock_ppm` fast.
    pub fn tone(hz: f64, clock_ppm: f64) -> Input {
        let rate = WIRE_RATE as f64 * (1.0 + clock_ppm * 1e-6);
        Input::Tone { hz, rate, start_ns: now_ns(), made: 0 }
    }

    pub fn device(endpoint: &Endpoint, loopback: bool) -> Result<Input> {
        let rate = endpoint.rate();
        let health = Arc::new(Health::default());
        let dropped = Arc::new(AtomicU64::new(0));
        let (mut tx, samples) = rtrb::RingBuffer::new(rate as usize);
        let mut streams = vec![];
        if loopback {
            streams.push(endpoint.keep_awake(health.clone())?);
        }
        let lost = dropped.clone();
        streams.push(endpoint.capture(health.clone(), move |[l, r]| {
            if tx.push((l + r) / 2.0).is_err() {
                lost.fetch_add(1, Relaxed);
            }
        })?);
        let resampler = (rate != WIRE_RATE).then(|| Resampler::new(rate, WIRE_RATE));
        Ok(Input::Device(DeviceInput { samples, resampler, health, dropped, _streams: streams }))
    }

    /// Next sample, or None if none is available yet.
    pub fn next(&mut self, now_ns: u64) -> Option<f32> {
        match self {
            Input::Tone { hz, rate, start_ns, made } => {
                let due = (now_ns.saturating_sub(*start_ns) as f64 * 1e-9 * *rate) as u64;
                *made = catch_up(*made, due, WIRE_RATE as u64);
                if *made >= due {
                    return None;
                }
                let cycles = *hz * *made as f64 / WIRE_RATE as f64;
                *made += 1;
                Some((cycles.fract() * std::f64::consts::TAU).sin() as f32 * 0.5)
            }
            Input::Program(p) => p.next(now_ns).map(|[l, r]| (l + r) / 2.0),
            Input::Device(DeviceInput { samples, resampler: None, .. }) => samples.pop().ok(),
            Input::Device(DeviceInput { samples, resampler: Some(r), .. }) => {
                (samples.slots() >= r.needed()).then(|| r.next(|| samples.pop().unwrap_or(0.0)))
            }
        }
    }

    /// Err once the device has stopped working.
    pub fn check(&mut self) -> Result<()> {
        match self {
            Input::Tone { .. } => Ok(()),
            Input::Program(p) => p.check(),
            Input::Device(d) => d.health.check(),
        }
    }

    /// Totals so far: (glitches reported by Windows, samples dropped).
    pub fn losses(&self) -> (u64, u64) {
        match self {
            Input::Tone { .. } => (0, 0),
            Input::Program(p) => (p.glitches, 0),
            Input::Device(d) => (d.health.glitches.load(Relaxed), d.dropped.load(Relaxed)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn after_a_night_of_sleep_the_tone_goes_on_from_now() {
        const S: u64 = 1_000_000_000;
        let mut tone = Input::tone(1000.0, 0.0);
        let Input::Tone { start_ns, .. } = &mut tone else { panic!() };
        *start_ns = 0;
        let mut made = |now| std::iter::from_fn(|| tone.next(now)).take(200_000).count();
        assert_eq!((made(S / 100), made(S / 100)), (480, 0));
        // Half a second is made up for, so that nothing is missing.
        assert_eq!(made(S / 2), 24_000 - 480);
        let night = 8 * 3600 * S;
        assert!(made(night) == 0 && made(night + S / 100) == 480);
    }

    #[test]
    fn channel_choice() {
        let s = ChannelSwitch::default();
        let mut got = vec![];
        for c in [Channel::Both, Channel::Left, Channel::Right] {
            s.set(c);
            got.push(s.pick([0.2, 0.6]));
        }
        assert_eq!(got, [0.4, 0.2, 0.6]);
    }
}
