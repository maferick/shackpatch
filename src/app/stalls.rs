//! Measures how late the audio threads run. A thread that is held up longer than the buffer lasts
//! is a dropout, so this tells apart a slow network from a PC that could not keep up.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, Weak};

use super::now_ns;

#[derive(Default)]
struct Record {
    worst_us: AtomicU64,
    /// Rounds that took longer than 10 ms, and than 30 ms.
    slow: [AtomicU64; 2],
}

/// Belongs to one thread, which calls `beat` every round.
pub struct Stalls {
    last: u64,
    record: Arc<Record>,
}

static ALL: Mutex<Vec<(&str, Weak<Record>)>> = Mutex::new(vec![]);

impl Stalls {
    pub fn new(thread: &'static str) -> Stalls {
        let record = Arc::new(Record::default());
        let mut all = ALL.lock().unwrap();
        // Each cord makes one, so those that ended must not stay.
        all.retain(|(_, r)| r.strong_count() > 0);
        all.push((thread, Arc::downgrade(&record)));
        drop(all);
        Stalls { last: now_ns(), record }
    }

    /// Leaves out the time since the last beat.
    pub fn start(&mut self) {
        self.last = now_ns();
    }

    /// `idle_ns` is how long this round was meant to wait.
    pub fn beat(&mut self, idle_ns: u64) {
        let now = now_ns();
        let late = (now - self.last).saturating_sub(idle_ns);
        self.last = now;
        self.record.worst_us.fetch_max(late / 1000, Relaxed);
        for (n, limit) in self.record.slow.iter().zip([10_000_000, 30_000_000]) {
            if late > limit {
                n.fetch_add(1, Relaxed);
            }
        }
    }
}

/// One line per running thread, counted since the previous call.
pub fn report() -> Vec<String> {
    let mut all = ALL.lock().unwrap();
    all.retain(|(_, r)| r.strong_count() > 0);
    let live = all.iter().filter_map(|(name, r)| Some((name, r.upgrade()?)));
    live.map(|(name, r)| {
        let worst = r.worst_us.swap(0, Relaxed) as f64 / 1000.0;
        let [a, b] = r.slow.each_ref().map(|n| n.swap(0, Relaxed));
        format!("{name}: worst delay {worst:.1} ms, over 10 ms {a}x, over 30 ms {b}x")
    })
    .collect()
}
