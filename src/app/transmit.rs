//! Keeps sound out of a transmitter until the user arms it.
//!
//! Every destination has a gate that the audio thread checks for each block, right before the
//! sound card. An ordinary output's gate is always open. A transmitter's gate is open only while
//! it is armed, and that is kept here in memory only, so it is safe again after every start.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

use super::config::{Config, Dest};
use super::devices::Render;
use super::fault;
use super::patching::Peak;

#[derive(Default)]
pub struct Transmitters {
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    armed: BTreeSet<Dest>,
    gates: BTreeMap<Dest, Arc<AtomicBool>>,
}

impl Inner {
    fn refresh(&self, c: &Config) {
        for (d, gate) in &self.gates {
            gate.store(!c.is_transmitter(d) || self.armed.contains(d), Relaxed);
        }
    }
}

impl Transmitters {
    pub fn gate(&self, d: &Dest, c: &Config) -> Arc<AtomicBool> {
        let mut t = self.inner.lock().unwrap();
        let gate = t.gates.entry(d.clone()).or_default().clone();
        t.refresh(c);
        gate
    }

    /// Call after any change to which outputs are transmitters.
    pub fn refresh(&self, c: &Config) {
        self.inner.lock().unwrap().refresh(c);
    }

    pub fn arm(&self, d: &Dest, c: &Config) {
        let mut t = self.inner.lock().unwrap();
        t.armed.insert(d.clone());
        t.refresh(c);
    }

    /// Makes these safe. Returns the ones that were armed.
    pub fn disarm(&self, which: impl Fn(&Dest) -> bool, c: &Config) -> Vec<Dest> {
        let mut t = self.inner.lock().unwrap();
        let hit: Vec<Dest> = t.armed.iter().filter(|d| which(d)).cloned().collect();
        t.armed.retain(|d| !hit.contains(d));
        t.refresh(c);
        hit
    }

    pub fn armed(&self) -> BTreeSet<Dest> {
        self.inner.lock().unwrap().armed.clone()
    }
}

/// The last step before the sound card: closes the gate and measures what gets through.
pub struct Gated<R> {
    inner: R,
    gate: Arc<AtomicBool>,
    /// Loudest sample that really went out.
    peak: Arc<Peak>,
    volume: f32,
    open: bool,
}

impl<R: Render> Gated<R> {
    pub fn new(inner: R, gate: Arc<AtomicBool>, peak: Arc<Peak>) -> Self {
        Gated { inner, gate, peak, volume: 0.0, open: false }
    }
}

impl<R: Render> Render for Gated<R> {
    fn begin_block(&mut self) {
        self.open = self.gate.load(Relaxed) && !fault::down();
        self.inner.begin_block();
    }

    fn next(&mut self) -> f32 {
        // Fading over 5 ms avoids a click. Closed means exactly zero.
        const STEP: f32 = 1.0 / 240.0;
        self.volume = (self.volume + if self.open { STEP } else { -STEP }).clamp(0.0, 1.0);
        let s = self.inner.next() * self.volume;
        self.peak.note(s.abs());
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Loud;
    impl Render for Loud {
        fn begin_block(&mut self) {}
        fn next(&mut self) -> f32 {
            1.0
        }
    }

    fn block(r: &mut impl Render) -> Vec<f32> {
        r.begin_block();
        (0..480).map(|_| r.next()).collect()
    }

    #[test]
    fn a_transmitter_is_silent_until_armed() {
        let tx = Dest::Playback("Radio".into());
        let speakers = Dest::Playback("Speakers".into());
        let mut c = Config::default();
        c.devices.entry(tx.key()).or_default().transmit = true;
        let t = Transmitters::default();
        let mut a = Gated::new(Loud, t.gate(&tx, &c), Arc::default());
        let mut b = Gated::new(Loud, t.gate(&speakers, &c), Arc::default());
        assert!(block(&mut a).iter().all(|s| *s == 0.0));
        assert_eq!(a.peak.take_db(), -120.0);
        assert_eq!(block(&mut b)[479], 1.0);

        t.arm(&tx, &c);
        assert_eq!(block(&mut a)[479], 1.0);
        assert_eq!(t.disarm(|_| true, &c), std::slice::from_ref(&tx));
        block(&mut a);
        assert!(block(&mut a).iter().all(|s| *s == 0.0));

        // Marking an output that is already playing silences it.
        c.devices.entry(speakers.key()).or_default().transmit = true;
        t.refresh(&c);
        block(&mut b);
        assert!(block(&mut b).iter().all(|s| *s == 0.0));
    }
}
