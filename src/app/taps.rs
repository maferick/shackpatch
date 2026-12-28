//! One capture stream per sound device, shared by everything that listens to it: all cords from
//! the device, from its left and right halves, and the level lamps.
//!
//! Opening an input makes Windows show "microphone in use" and can push a Bluetooth headset into
//! its call mode, so an input is open only while a cord or a visible lamp needs it.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::thread::{sleep, spawn};
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use rtrb::{Consumer, Producer, RingBuffer};
use shackpatch::WIRE_RATE;
use shackpatch::resample::Resampler;

use super::config::{PretendInput, Source, TestSettings};
use super::devices::{Health, Kind, find_exact};
use super::patching::{FRAME, Peak};
use super::program::Program;
use super::stalls::Stalls;
use super::{catch_up, now_ns, use_audio_priority};

/// Left and right.
pub type Pair = [f32; 2];

const RETRY: Duration = Duration::from_secs(2);

/// What kind of thing is captured.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum How {
    Device,
    /// A playback device: whatever it plays.
    Loopback,
    Program,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Key {
    name: String,
    how: How,
}

impl Key {
    /// None for sources that are not sound devices.
    pub fn of(s: &Source) -> Option<Key> {
        if let Some(p) = s.program() {
            return Some(Key { name: p.into(), how: How::Program });
        }
        match s {
            Source::Capture(n) | Source::Left(n) | Source::Right(n) => Some(Key { name: n.clone(), how: How::Device }),
            Source::Loopback(n) => Some(Key { name: n.clone(), how: How::Loopback }),
            Source::Line(..) | Source::Tone => None,
        }
    }
}

#[derive(Default)]
struct Shared {
    stop: AtomicBool,
    error: Mutex<Option<String>>,
    /// Set together with `error`; the audio threads look at this one.
    failed: AtomicBool,
    splitter: Mutex<Splitter>,
    /// Left, right, and the two mixed.
    peaks: [Peak; 3],
    /// Glitches reported by Windows plus samples dropped.
    losses: AtomicU64,
    /// 0 until the device is open.
    channels: AtomicU16,
}

/// Hands every frame to every listener. Frames are numbered, and a listener always starts at a
/// whole packet, so packets with the same position hold the same moment whoever sends them.
#[derive(Default)]
struct Splitter {
    count: u64,
    taps: Vec<TapIn>,
}

struct TapIn {
    tx: Producer<Pair>,
    start: Arc<AtomicU64>,
    started: bool,
}

impl Splitter {
    fn add(&mut self) -> (Consumer<Pair>, Arc<AtomicU64>) {
        let (tx, rx) = RingBuffer::new(WIRE_RATE as usize);
        let start = Arc::new(AtomicU64::new(0));
        self.taps.push(TapIn { tx, start: start.clone(), started: false });
        (rx, start)
    }

    /// Returns how many listeners had no room.
    fn push(&mut self, frame: Pair) -> u64 {
        let mut dropped = 0;
        for t in &mut self.taps {
            if !t.started && self.count.is_multiple_of(FRAME as u64) {
                t.started = true;
                t.start.store(self.count, Relaxed);
            }
            if t.started && t.tx.push(frame).is_err() {
                dropped += 1;
            }
        }
        self.count += 1;
        dropped
    }
}

/// One listener.
pub struct Tap {
    samples: Consumer<Pair>,
    start: Arc<AtomicU64>,
    shared: Arc<Shared>,
}

impl Tap {
    pub fn next(&mut self) -> Option<Pair> {
        self.samples.pop().ok()
    }

    /// Frame number of the first sample. Valid once `next` has returned one.
    pub fn start(&self) -> u64 {
        self.start.load(Relaxed)
    }

    pub fn losses(&self) -> u64 {
        self.shared.losses.load(Relaxed)
    }

    pub fn failed(&self) -> bool {
        self.shared.failed.load(Relaxed)
    }
}

/// Where frames come from, always at 48 kHz.
enum Origin {
    Device {
        samples: Consumer<Pair>,
        /// None when the device already runs at 48 kHz, so samples pass through untouched.
        resamplers: Option<[Resampler; 2]>,
        /// What the right one still has to take.
        right: VecDeque<f32>,
        health: Arc<Health>,
        dropped: Arc<AtomicU64>,
        _streams: Vec<cpal::Stream>,
    },
    Program(Program),
    /// A made-up device for tests: a tone on each side that swells and fades.
    Pretend { hz: [f64; 2], volume: f32, swing_db: f32, start_ns: u64, made: u64 },
}

impl Origin {
    /// Also returns the number of channels.
    fn open(key: &Key, test: Option<&TestSettings>) -> Result<(Origin, u16)> {
        if let Some(t) = test.filter(|t| t.pretending()) {
            let mut other = PretendInput { level_db: -120.0, ..PretendInput::default() };
            if key.how == How::Program && t.programs().any(|(p, part, d)| (p == key.name || part == Some(&key.name)) && t.pretend_outputs.contains(d)) {
                other = PretendInput { level_db: -18.0, hz: 1500.0, ..other };
            }
            let p = t.pretend_inputs.iter().find(|p| p.name == key.name && key.how == How::Device).unwrap_or(&other);
            let hz = [p.hz, p.right_hz.unwrap_or(p.hz)];
            let volume = 10f32.powf(p.level_db / 20.0);
            let channels = 1 + p.right_hz.is_some() as u16;
            return Ok((Origin::Pretend { hz, volume, swing_db: p.swing_db, start_ns: now_ns(), made: 0 }, channels));
        }
        if key.how == How::Program {
            return Ok((Origin::Program(Program::open(&key.name, now_ns())?), 2));
        }
        let endpoint = find_exact(if key.how == How::Loopback { Kind::Playback } else { Kind::Capture }, &key.name)?;
        let rate = endpoint.rate();
        let health = Arc::new(Health::default());
        let dropped = Arc::new(AtomicU64::new(0));
        let (mut tx, samples) = RingBuffer::new(rate as usize);
        let mut streams = vec![];
        if key.how == How::Loopback {
            streams.push(endpoint.keep_awake(health.clone())?);
        }
        let lost = dropped.clone();
        streams.push(endpoint.capture(health.clone(), move |s| {
            if tx.push(s).is_err() {
                lost.fetch_add(1, Relaxed);
            }
        })?);
        let resamplers = (rate != WIRE_RATE).then(|| [(); 2].map(|_| Resampler::new(rate, WIRE_RATE)));
        let channels = endpoint.channels();
        Ok((Origin::Device { samples, resamplers, right: VecDeque::new(), health, dropped, _streams: streams }, channels))
    }

    fn next(&mut self, now: u64) -> Option<Pair> {
        match self {
            Origin::Program(p) => p.next(now),
            Origin::Device { samples, resamplers: None, .. } => samples.pop().ok(),
            Origin::Device { samples, resamplers: Some([l, r]), right, .. } => {
                if samples.slots() < l.needed() {
                    return None;
                }
                // Both run in step, so the right one needs exactly what the left one took.
                right.clear();
                let left = l.next(|| {
                    let [a, b] = samples.pop().unwrap_or_default();
                    right.push_back(b);
                    a
                });
                Some([left, r.next(|| right.pop_front().unwrap_or(0.0))])
            }
            Origin::Pretend { hz, volume, swing_db, start_ns, made } => {
                let due = (now.saturating_sub(*start_ns) as f64 * 1e-9 * WIRE_RATE as f64) as u64;
                *made = catch_up(*made, due, WIRE_RATE as u64);
                if *made >= due {
                    return None;
                }
                let t = *made as f64 / WIRE_RATE as f64;
                *made += 1;
                let sine = |hz: f64| ((hz * t).fract() * std::f64::consts::TAU).sin() as f32;
                let v = *volume * 10f32.powf(*swing_db * (sine(1.3) - 1.0) / 40.0);
                Some(hz.map(|f| sine(f) * v))
            }
        }
    }

    fn check(&mut self) -> Result<()> {
        match self {
            Origin::Program(p) => p.check(),
            Origin::Device { health, .. } => health.check(),
            Origin::Pretend { .. } => Ok(()),
        }
    }

    fn losses(&self) -> u64 {
        match self {
            Origin::Program(p) => p.glitches,
            Origin::Device { health, dropped, .. } => health.glitches.load(Relaxed) + dropped.load(Relaxed),
            Origin::Pretend { .. } => 0,
        }
    }
}

fn run(key: &Key, test: Option<&TestSettings>, s: &Shared) -> Result<()> {
    use_audio_priority();
    let (mut origin, channels) = Origin::open(key, test)?;
    s.channels.store(channels, Relaxed);
    let mut full = 0;
    let mut stalls = Stalls::new("input");
    while !s.stop.load(Relaxed) {
        let now = now_ns();
        let mut loudest = [0f32; 3];
        {
            let mut splitter = s.splitter.lock().unwrap();
            splitter.taps.retain(|t| !t.tx.is_abandoned());
            // Never without end, because others wait for the lock, and `stop` has to be seen.
            for _ in 0..WIRE_RATE {
                let Some([l, r]) = origin.next(now) else { break };
                full += splitter.push([l, r]);
                for (max, v) in loudest.iter_mut().zip([l, r, (l + r) / 2.0]) {
                    *max = max.max(v.abs());
                }
            }
        }
        for (peak, v) in s.peaks.iter().zip(loudest) {
            peak.note(v);
        }
        s.losses.store(origin.losses() + full, Relaxed);
        origin.check()?;
        sleep(Duration::from_millis(1));
        stalls.beat(1_000_000);
    }
    Ok(())
}

struct OpenInput(Arc<Shared>);

impl Drop for OpenInput {
    fn drop(&mut self) {
        self.0.stop.store(true, Relaxed);
    }
}

/// All inputs that are open.
#[derive(Default)]
pub struct OpenInputs {
    on: BTreeMap<Key, OpenInput>,
    failed: BTreeMap<Key, (Instant, String)>,
}

impl OpenInputs {
    /// Starts what is needed and stops the rest.
    pub fn keep(&mut self, needed: &BTreeSet<Key>, test: Option<&TestSettings>) {
        self.on.retain(|k, s| {
            let error = s.0.error.lock().unwrap().clone();
            if let Some(e) = &error {
                self.failed.insert(k.clone(), (Instant::now(), e.clone()));
            }
            error.is_none() && needed.contains(k)
        });
        self.failed.retain(|k, (at, _)| needed.contains(k) && at.elapsed() < RETRY);
        for k in needed {
            if self.on.contains_key(k) || self.failed.contains_key(k) {
                continue;
            }
            let shared = Arc::new(Shared::default());
            self.on.insert(k.clone(), OpenInput(shared.clone()));
            // Opened over there because a slow device must not hold up the cords.
            let (key, test) = (k.clone(), test.cloned());
            spawn(move || {
                if let Err(e) = run(&key, test.as_ref(), &shared) {
                    *shared.error.lock().unwrap() = Some(format!("{e:#}"));
                    shared.failed.store(true, Relaxed);
                }
            });
        }
    }

    /// Listens to an input that `keep` was told about.
    pub fn tap(&self, k: &Key) -> Result<Tap> {
        if let Some((_, e)) = self.failed.get(k) {
            bail!("{e}");
        }
        let Some(OpenInput(shared)) = self.on.get(k) else { bail!("the device is not open yet") };
        let (samples, start) = shared.splitter.lock().unwrap().add();
        Ok(Tap { samples, start, shared: shared.clone() })
    }

    /// Peak levels in dBFS since the last call: left, right, mixed.
    pub fn levels(&self) -> BTreeMap<Key, [f32; 3]> {
        self.on.iter().map(|(k, s)| (k.clone(), s.0.peaks.each_ref().map(Peak::take_db))).collect()
    }

    /// Input devices found to have only one channel.
    pub fn mono(&self) -> impl Iterator<Item = &String> {
        let one = |s: &OpenInput| s.0.channels.load(Relaxed) == 1;
        self.on.iter().filter(move |(k, s)| k.how == How::Device && one(s)).map(|(k, _)| &k.name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listeners_that_join_at_different_times_agree_on_positions() {
        let mut s = Splitter::default();
        let frame = |i: u64| [i as f32, -(i as f32)];
        let (mut a, a_start) = s.add();
        (0..700).for_each(|i| assert_eq!(s.push(frame(i)), 0));
        let (mut b, b_start) = s.add();
        (700..2000).for_each(|i| assert_eq!(s.push(frame(i)), 0));
        assert_eq!((a_start.load(Relaxed), b_start.load(Relaxed)), (0, 960));
        assert_eq!((a.pop().unwrap(), b.pop().unwrap()), (frame(0), frame(960)));
        assert_eq!(b.slots(), 2000 - 961);
    }

    #[test]
    fn one_stream_serves_both_halves() {
        let test = TestSettings {
            pretend_inputs: vec![PretendInput {
                name: "Radio".into(),
                level_db: -20.0,
                hz: 700.0,
                right_hz: Some(1900.0),
                ..PretendInput::default()
            }],
            ..TestSettings::default()
        };
        let sources = [Source::Left("Radio".into()), Source::Right("Radio".into())];
        let needed: BTreeSet<Key> = sources.iter().filter_map(Key::of).collect();
        assert_eq!(needed.len(), 1);
        let mut inputs = OpenInputs::default();
        inputs.keep(&needed, Some(&test));
        let key = needed.first().unwrap();
        let mut tap = inputs.tap(key).unwrap();
        sleep(Duration::from_millis(400));
        let frames: Vec<Pair> = std::iter::from_fn(|| tap.next()).collect();
        assert!(frames.len() > 9600, "{}", frames.len());
        // How much of a frequency is in one channel.
        let strength = |side: usize, hz: f64| {
            let (mut re, mut im) = (0.0, 0.0);
            for (i, f) in frames[..9600].iter().enumerate() {
                let w = std::f64::consts::TAU * hz * i as f64 / 48000.0;
                re += f[side] as f64 * w.cos();
                im += f[side] as f64 * w.sin();
            }
            re.hypot(im) / 4800.0
        };
        assert!(strength(0, 700.0) > 0.05 && strength(1, 1900.0) > 0.05);
        assert!(strength(0, 1900.0) < 1e-4 && strength(1, 700.0) < 1e-4);
        assert_eq!(inputs.mono().count(), 0);
        inputs.keep(&BTreeSet::new(), Some(&test));
        assert!(inputs.tap(key).is_err());
    }
}
