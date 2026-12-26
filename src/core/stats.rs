//! Lock-free counters written by the playout side and read by whoever prints them.

use std::sync::atomic::{AtomicI64, AtomicU64, Ordering::Relaxed};

/// Accumulates min / average / max between two reads.
pub struct Gauge {
    min: AtomicU64,
    max: AtomicU64,
    sum: AtomicU64,
    count: AtomicU64,
}

impl Default for Gauge {
    fn default() -> Self {
        Gauge { min: AtomicU64::new(u64::MAX), max: 0.into(), sum: 0.into(), count: 0.into() }
    }
}

impl Gauge {
    pub fn record(&self, v: u64) {
        self.min.fetch_min(v, Relaxed);
        self.max.fetch_max(v, Relaxed);
        self.sum.fetch_add(v, Relaxed);
        self.count.fetch_add(1, Relaxed);
    }

    /// Returns (min, average, max) since the last call, or None if nothing was recorded.
    pub fn take(&self) -> Option<(u64, f64, u64)> {
        let count = self.count.swap(0, Relaxed);
        let sum = self.sum.swap(0, Relaxed);
        let min = self.min.swap(u64::MAX, Relaxed);
        let max = self.max.swap(0, Relaxed);
        (count > 0 && min <= max).then(|| (min, sum as f64 / count as f64, max))
    }
}

#[derive(Default)]
pub struct PlayoutStats {
    /// Buffer level in samples, measured each time the sink asks for audio.
    pub fill: Gauge,
    /// Times the buffer ran dry while a stream was active.
    pub underruns: AtomicU64,
    /// Samples replaced because their packet was lost or too late.
    pub concealed: AtomicU64,
    /// Packets that arrived after their audio should have been played.
    pub late: AtomicU64,
    /// Times playout jumped because the buffer was far above target.
    pub resyncs: AtomicU64,
    /// Current speed correction in thousandths of a ppm.
    pub milli_ppm: AtomicI64,
    /// 1 while audio is being played out, 0 while waiting or buffering.
    pub playing: AtomicU64,
}
