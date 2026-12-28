//! Receiver engine, split in two halves that run on different threads:
//!
//! * `Intake` runs where packets arrive. It picks one stream and counts loss.
//! * `Playout` runs in the audio callback. It owns the jitter buffer, the drift loop and the
//!   resampler, and it never locks, allocates or waits.
//!
//! A lock-free queue of `Arrived` packets connects them. Time is always passed in, in
//! nanoseconds from any fixed starting point.

use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;

use rtrb::{Consumer, Producer, RingBuffer};

use crate::arrival::Schedule;
use crate::drift::DriftController;
use crate::jitter::{Insert, JitterBuffer, Read};
use crate::packet::Packet;
use crate::resample::Resampler;
use crate::seq::{Arrival, SeqTracker};
use crate::stats::PlayoutStats;
use crate::{WIRE_CHANNELS, WIRE_RATE};

/// Queue length in packets; over a second at 10 ms per packet.
const QUEUE: usize = 128;
/// A second sender is ignored until the current one has been quiet this long.
const TAKEOVER_NS: u64 = 500_000_000;

pub struct Arrived {
    at_ns: u64,
    packet: Packet,
}

pub fn receiver(out_rate: u32, buffer_ms: f64, stats: Arc<PlayoutStats>) -> (Intake, Playout) {
    let (tx, rx) = RingBuffer::new(QUEUE);
    (Intake::new(tx), Playout::new(rx, out_rate, buffer_ms, stats))
}

pub struct Intake {
    queue: Producer<Arrived>,
    current: Option<u32>,
    ended: bool,
    last_ns: u64,
    pub seq: SeqTracker,
    /// Totals of streams that came before the current one: (unique, lost, reordered, duplicate).
    past: [u64; 4],
    /// Packets of which only the second copy came.
    pub rescued: u64,
    /// Number of the first packet of this stream.
    first: u32,
    pub streams: u64,
    /// Packets from another sender, or in a format this version cannot play.
    pub rejected: u64,
    /// Packets dropped because the audio side stopped taking them.
    pub queue_full: u64,
}

impl Intake {
    fn new(queue: Producer<Arrived>) -> Self {
        Intake {
            queue,
            current: None,
            ended: false,
            last_ns: 0,
            seq: SeqTracker::default(),
            past: [0; 4],
            rescued: 0,
            first: 0,
            streams: 0,
            rejected: 0,
            queue_full: 0,
        }
    }

    /// Returns true when this packet started a new stream.
    pub fn on_packet(&mut self, packet: Packet, now_ns: u64) -> bool {
        if packet.sample_rate != WIRE_RATE || packet.channels != WIRE_CHANNELS {
            self.rejected += 1;
            return false;
        }
        let is_new = self.current != Some(packet.stream_id);
        if is_new {
            let quiet = now_ns.saturating_sub(self.last_ns) > TAKEOVER_NS;
            if packet.is_end() || (self.current.is_some() && !self.ended && !quiet) {
                self.rejected += 1;
                return false;
            }
            self.past = self.totals();
            self.seq = SeqTracker::default();
            self.current = Some(packet.stream_id);
            self.ended = false;
            self.streams += 1;
            self.first = packet.seq;
        }
        self.last_ns = now_ns;
        if packet.is_end() {
            // Sent several times, so it is kept out of the loss counting.
            self.ended = true;
        } else if self.seq.on_packet(packet.seq) == Arrival::Duplicate {
            // Nothing new for the audio side, and arriving late says nothing about the timing. A
            // first copy that comes after the second was slow and not lost.
            self.rescued -= (!packet.is_again() && self.rescued > 0) as u64;
            return false;
        } else {
            // Copies of what was sent before this PC listened saved nothing.
            let since_start = packet.seq.wrapping_sub(self.first) as i32 > 0;
            self.rescued += (packet.is_again() && since_start) as u64;
        }
        if self.queue.push(Arrived { at_ns: now_ns, packet }).is_err() {
            self.queue_full += 1;
        }
        is_new
    }

    /// Packets that did not come at all, not even as a second copy.
    pub fn lost_for_good(&self) -> u64 {
        self.past[1] + self.seq.lost_for_good()
    }

    /// (unique received, lost, reordered, duplicate) over all streams.
    pub fn totals(&self) -> [u64; 4] {
        let s = &self.seq;
        let now = [s.unique(), s.lost(), s.reordered, s.duplicates];
        std::array::from_fn(|i| self.past[i] + now[i])
    }
}

pub struct Playout {
    queue: Consumer<Arrived>,
    jitter: JitterBuffer,
    resampler: Resampler,
    drift: DriftController,
    stats: Arc<PlayoutStats>,
    stream: Option<u32>,
    playing: bool,
    ended: bool,
    target: f64,
    schedule: Schedule,
    frame: f64,
    last_block_ns: u64,
    declick: Declick,
    /// The previous sample was concealment.
    in_gap: bool,
}

/// Hides the step where two pieces of audio that do not belong together meet, by fading out the
/// difference over a few milliseconds.
#[derive(Default)]
struct Declick {
    armed: bool,
    step: f32,
    last: f32,
}

impl Declick {
    /// The next sample does not continue the previous one.
    fn arm(&mut self) {
        self.armed = true;
    }

    fn pass(&mut self, s: f32) -> f32 {
        if std::mem::take(&mut self.armed) {
            self.step = self.last - s;
        }
        self.last = s + self.step;
        self.step *= 0.98;
        if self.step.abs() < 1e-6 {
            self.step = 0.0;
        }
        self.last
    }
}

impl Playout {
    fn new(
        queue: Consumer<Arrived>,
        out_rate: u32,
        buffer_ms: f64,
        stats: Arc<PlayoutStats>,
    ) -> Self {
        Playout {
            queue,
            jitter: JitterBuffer::default(),
            resampler: Resampler::new(WIRE_RATE, out_rate),
            drift: DriftController::default(),
            stats,
            stream: None,
            playing: false,
            ended: false,
            target: buffer_ms * WIRE_RATE as f64 / 1000.0,
            schedule: Schedule::default(),
            frame: 0.0,
            last_block_ns: 0,
            declick: Declick::default(),
            in_gap: false,
        }
    }

    /// Call once per audio callback, then call `next` for each output frame.
    pub fn begin_block(&mut self, now_ns: u64) {
        while let Ok(a) = self.queue.pop() {
            self.ingest(&a);
        }
        if !self.playing {
            self.schedule.restart_if_moved();
        }
        // Packets add audio in steps, so the plain buffer level is a 10 ms sawtooth. The drift
        // loop instead uses the level as it would be if audio arrived continuously, which is
        // half a packet higher on average.
        let fill = self.jitter.fill() as f64;
        let level = self.schedule.position_at(now_ns) - self.jitter.play_position() as f64;
        let setpoint = self.target + self.frame / 2.0;
        let excess = level - setpoint;

        if !self.playing {
            let keep = fill - excess;
            if self.stream.is_none() || self.ended {
                // Nothing to wait for.
            } else if excess >= 0.0 && keep >= self.target / 2.0 {
                self.realign(keep);
                self.playing = true;
                self.declick.arm();
            } else if fill >= setpoint {
                // Plenty of audio, yet the schedule says it is overdue: the sender slipped by
                // less than `restart_if_moved` notices. Starting now would run dry at once.
                self.schedule.restart();
            }
        } else {
            let target_s = self.target / WIRE_RATE as f64;
            if !self.ended && self.drift.out_of_bounds(target_s) {
                self.stats.resyncs.fetch_add(1, Relaxed);
                if excess > 0.0 {
                    self.realign(fill - excess);
                } else {
                    // Far too little: pause for a moment and start again with a full buffer.
                    self.playing = false;
                    self.drift.realigned();
                }
                self.declick.arm();
            } else if !self.ended {
                let dt = now_ns.saturating_sub(self.last_block_ns) as f64 * 1e-9;
                let ppm = self.drift.update(excess / WIRE_RATE as f64, dt);
                self.resampler.set_correction_ppm(ppm);
                self.stats.milli_ppm.store((ppm * 1000.0) as i64, Relaxed);
                self.stats.fill.record(self.jitter.fill());
            }
        }
        self.last_block_ns = now_ns;
        self.stats.playing.store(self.playing as u64, Relaxed);
    }

    /// Next output sample at the sink's rate. Silence while there is nothing to play.
    // Not an iterator: it never ends.
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> f32 {
        let Playout { jitter, resampler, stats, playing, ended, declick, in_gap, .. } = self;
        resampler.next(|| {
            if !*playing {
                return declick.pass(0.0);
            }
            match jitter.read() {
                Read::Sample(s) => {
                    if std::mem::take(in_gap) {
                        declick.arm();
                    }
                    declick.pass(s)
                }
                Read::Concealed(s) => {
                    stats.concealed.fetch_add(1, Relaxed);
                    *in_gap = true;
                    declick.pass(s)
                }
                Read::Empty(s) => {
                    *playing = false;
                    if !*ended {
                        stats.underruns.fetch_add(1, Relaxed);
                    }
                    *in_gap = false;
                    let s = declick.pass(s);
                    declick.arm();
                    s
                }
            }
        })
    }

    fn ingest(&mut self, a: &Arrived) {
        let p = &a.packet;
        if self.stream != Some(p.stream_id) {
            self.stream = Some(p.stream_id);
            self.jitter.clear();
            self.drift = DriftController::default();
            self.playing = false;
            self.ended = false;
            self.schedule = Schedule::default();
        }
        if p.is_end() {
            self.ended = true;
            return;
        }
        match self.jitter.insert(p.position, p.samples()) {
            Insert::Late => {
                self.stats.late.fetch_add(1, Relaxed);
                return;
            }
            Insert::Restarted => {
                self.stats.resyncs.fetch_add(1, Relaxed);
                self.playing = false;
            }
            Insert::Stored | Insert::Duplicate => {}
        }
        if !p.is_again() || self.schedule.is_empty() {
            self.schedule.on_packet(p.position + p.len as u64, p.len, a.at_ns);
        }
        self.frame = p.len as f64;
    }

    /// Skips ahead so that `fill` samples remain. Never skips back.
    fn realign(&mut self, fill: f64) {
        self.jitter.skip_to_fill(fill.max(0.0) as u64);
        self.drift.realigned();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::packetizer::Packetizer;

    /// Simulated sender, network and sound card on one virtual clock.
    struct Sim {
        intake: Intake,
        playout: Playout,
        stats: Arc<PlayoutStats>,
        packets: Vec<(u64, Packet)>,
        out: Vec<f32>,
        ppm: Vec<f64>,
        fill_ms: Vec<f64>,
    }

    /// Deterministic noise in 0..1.
    fn noise(n: u64) -> f64 {
        let mut x = n.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0x5bd1_e995;
        x ^= x >> 29;
        x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
        x ^= x >> 32;
        (x % 1_000_000) as f64 / 1e6
    }

    impl Sim {
        /// `drift_ppm`: how much faster the sender's clock runs than the receiver's.
        fn new(secs: f64, drift_ppm: f64, jitter_ms: f64, buffer_ms: f64) -> Sim {
            let mut pk = Packetizer::new(1, 480, 0.0);
            let mut packets = vec![];
            let frame_ns = 10e6 / (1.0 + drift_ppm * 1e-6);
            for i in 0..(secs * 48000.0) as u64 {
                let s = (std::f64::consts::TAU * 1000.0 * i as f64 / 48000.0).sin() * 0.5;
                let n = packets.len() as u64;
                pk.push(s as f32, |p| {
                    let at = (n + 1) as f64 * frame_ns + noise(n) * jitter_ms * 1e6;
                    packets.push((at as u64, *p));
                });
            }
            let stats = Arc::new(PlayoutStats::default());
            let (intake, playout) = receiver(48000, buffer_ms, stats.clone());
            Sim { intake, playout, stats, packets, out: vec![], ppm: vec![], fill_ms: vec![] }
        }

        fn run(&mut self, secs: f64) {
            self.packets.sort_by_key(|p| p.0);
            let mut next = 0;
            for block in 1..(secs * 100.0) as u64 {
                let now = block * 10_000_000 + (noise(block * 31) * 1e6) as u64;
                while next < self.packets.len() && self.packets[next].0 <= now {
                    let (at, p) = self.packets[next];
                    self.intake.on_packet(p, at);
                    next += 1;
                }
                self.playout.begin_block(now);
                for _ in 0..480 {
                    let s = self.playout.next();
                    self.out.push(s);
                }
                if let Some((_, avg, _)) = self.stats.fill.take() {
                    self.fill_ms.push(avg / 48.0);
                }
                self.ppm.push(self.stats.milli_ppm.load(Relaxed) as f64 / 1000.0);
            }
        }

        fn underruns(&self) -> u64 {
            self.stats.underruns.load(Relaxed)
        }
    }

    fn mean(x: &[f64]) -> f64 {
        x.iter().sum::<f64>() / x.len() as f64
    }

    #[test]
    fn drift_is_learned_and_buffer_stays_at_target() {
        for drift in [-150.0, 0.0, 150.0] {
            let mut s = Sim::new(601.0, drift, 4.0, 40.0);
            s.run(600.0);
            assert_eq!(s.underruns(), 0);
            assert_eq!(s.stats.concealed.load(Relaxed), 0);
            assert_eq!(s.stats.resyncs.load(Relaxed), 0);
            let tail = &s.ppm[40_000..];
            assert!((mean(tail) - drift).abs() < 2.0, "{drift}: mean ppm {}", mean(tail));
            for p in tail {
                assert!((p - drift).abs() < 25.0, "{drift}: ppm wandered to {p}");
            }
            let level = mean(&s.fill_ms[40_000..]);
            assert!((level - 40.0).abs() < 2.5, "{drift}: level {level}");
        }
    }

    #[test]
    fn loss_and_reorder_are_survived_and_counted() {
        let mut s = Sim::new(21.0, 0.0, 2.0, 40.0);
        // Lose every 50th packet, delay every 70th by 25 ms so that it arrives out of order.
        s.packets.retain(|(_, p)| p.seq % 50 != 25);
        for (at, p) in &mut s.packets {
            if p.seq % 70 == 33 {
                *at += 25_000_000;
            }
        }
        s.run(20.0);
        let [_, lost, reordered, dup] = s.intake.totals();
        assert_eq!((lost, dup), (40, 0));
        assert!((26..=30).contains(&reordered), "{reordered}");
        assert_eq!(s.underruns(), 0);
        // Only the truly lost packets are concealed: 480 samples each.
        let concealed = s.stats.concealed.load(Relaxed);
        assert!((38 * 480..=40 * 480).contains(&concealed), "{concealed}");
    }

    /// Sends everything twice if asked. `lost` gets the number of a datagram and when it leaves.
    fn over_a_poor_network(twice: bool, lost: impl Fn(u64, u64) -> bool) -> Sim {
        with_slow_copies(twice, 300_000, lost)
    }

    /// The copies take `slow_ns` longer on the way than the first ones.
    fn with_slow_copies(twice: bool, slow_ns: u64, lost: impl Fn(u64, u64) -> bool) -> Sim {
        let mut s = Sim::new(61.0, 30.0, 2.0, 40.0);
        let mut copies = crate::twice::Twice::default();
        let mut all = vec![];
        for (at, p) in std::mem::take(&mut s.packets) {
            if twice {
                copies.add(&p, at);
            }
            all.push((at, p));
        }
        while let Some(p) = copies.due(u64::MAX) {
            let first = all[p.seq as usize].0;
            all.push((first + crate::twice::LATER_NS + slow_ns, p));
        }
        all.sort_by_key(|p| p.0);
        s.packets = all.into_iter().zip(0..).filter(|((at, _), i)| !lost(*i, *at)).map(|(p, _)| p).collect();
        s.run(60.0);
        s
    }

    fn gaps(s: &Sim) -> u64 {
        s.stats.concealed.load(Relaxed) / 480
    }

    #[test]
    fn a_second_copy_fills_nearly_all_single_losses() {
        for percent in [1.0, 3.0, 5.0] {
            let lost = |i: u64, _| noise(i + 7) < percent / 100.0;
            let (once, twice) = (over_a_poor_network(false, lost), over_a_poor_network(true, lost));
            let expected = 6000.0 * percent / 100.0;
            assert!((gaps(&once) as f64 - expected).abs() < expected * 0.4, "{percent}%: {}", gaps(&once));
            // Both copies are lost with a chance of a few in ten thousand.
            assert!(gaps(&twice) as f64 <= 3.0 + 2.5 * expected * percent / 100.0, "{percent}%: {}", gaps(&twice));
            assert!((twice.intake.rescued as f64 - expected).abs() < expected * 0.4);
            assert_eq!(once.intake.rescued, 0);
            for s in [&once, &twice] {
                assert!(s.intake.lost_for_good().abs_diff(gaps(s)) <= 1);
                assert_eq!((s.underruns(), s.stats.resyncs.load(Relaxed), s.stats.late.load(Relaxed)), (0, 0, 0));
            }
            println!("{percent}% lost: {} gaps once, {} twice, {} rescued", gaps(&once), gaps(&twice), twice.intake.rescued);
        }
    }

    #[test]
    fn there_is_time_left_when_the_second_copy_comes() {
        let lost = |i: u64, _| noise(i + 7) < 0.03;
        let gaps_if_slower = [0, 10, 30].map(|ms| gaps(&with_slow_copies(true, ms * 1_000_000, lost)));
        // This is why the copy goes one packet later and not two.
        assert!(gaps_if_slower[1] <= gaps_if_slower[0] + 3 && gaps_if_slower[2] > 50, "{gaps_if_slower:?}");
    }

    #[test]
    fn a_burst_longer_than_the_spacing_is_still_a_gap() {
        // Out for 8 ms, 25 ms and 45 ms, every second.
        for (ms, least, most) in [(8, 0, 0), (25, 1, 2), (45, 3, 4)] {
            let out = |_, at: u64| at % 1_000_000_000 < ms * 1_000_000;
            let s = over_a_poor_network(true, out);
            // Not the gaps that are heard, because after 45 ms the buffer is empty as well.
            let each = s.intake.lost_for_good() as f64 / 59.0;
            assert!((least as f64 - 0.3..=most as f64 + 0.3).contains(&each), "{ms} ms: {each} packets");
        }
    }

    #[test]
    fn a_second_copy_changes_neither_delay_nor_speed_nor_counts() {
        let (once, twice) = (over_a_poor_network(false, |_, _| false), over_a_poor_network(true, |_, _| false));
        assert_eq!(once.out, twice.out);
        assert_eq!(once.ppm, twice.ppm);
        assert_eq!((twice.intake.totals()[1], twice.intake.lost_for_good(), twice.intake.rescued), (0, 0, 0));
        assert_eq!(twice.intake.totals()[0], once.intake.totals()[0]);
        assert_eq!(twice.stats.late.load(Relaxed), 0);
    }

    #[test]
    fn outage_counts_once_and_returns_to_target() {
        let mut s = Sim::new(21.0, 0.0, 1.0, 40.0);
        s.packets.retain(|(_, p)| !(800..900).contains(&p.seq));
        s.run(20.0);
        assert_eq!(s.underruns(), 1);
        let level = mean(&s.fill_ms[s.fill_ms.len() - 500..]);
        assert!((level - 40.0).abs() < 4.0, "{level}");
    }

    #[test]
    fn a_night_of_sleep_ends_in_the_usual_delay() {
        // The clock jumps eight hours on both PCs, in the middle of the sound.
        const NIGHT: u64 = 8 * 3600 * 1_000_000_000;
        let mut s = Sim::new(40.0, 0.0, 2.0, 40.0);
        s.packets.sort_by_key(|p| p.0);
        let mut packets = s.packets.clone().into_iter().peekable();
        let mut quiet = 0;
        for block in 1..3900u64 {
            let before = block * 10_000_000;
            let jump = if block > 1000 { NIGHT } else { 0 };
            while let Some((at, p)) = packets.next_if(|(at, _)| *at <= before) {
                s.intake.on_packet(p, at + jump);
            }
            s.playout.begin_block(before + jump);
            let loudest = (0..480).map(|_| s.playout.next().abs()).fold(0.0, f32::max);
            quiet += u32::from(block > 100 && loudest < 0.1);
            let fill = s.stats.fill.take();
            if block > 2000 {
                let ms = fill.unwrap().1 / 48.0;
                assert!((20.0..60.0).contains(&ms), "{ms} ms at block {block}");
                assert!(s.stats.milli_ppm.load(Relaxed).abs() < 100_000);
            }
        }
        assert!(quiet < 30, "{quiet} silent blocks");
    }

    #[test]
    fn stalled_then_bursting_network_does_not_leave_extra_delay() {
        let mut s = Sim::new(21.0, 0.0, 1.0, 40.0);
        for (at, p) in &mut s.packets {
            if (800..830).contains(&p.seq) {
                *at = 8_310_000_000;
            }
        }
        s.run(20.0);
        assert_eq!(s.underruns(), 1);
        let level = mean(&s.fill_ms[s.fill_ms.len() - 500..]);
        assert!((level - 40.0).abs() < 4.0, "{level}");
    }

    #[test]
    fn sender_hiccup_causes_one_underrun_not_a_series() {
        for pause_ms in [15, 30, 45, 200] {
            let mut s = Sim::new(21.0, 0.0, 1.0, 20.0);
            for (at, p) in &mut s.packets {
                if p.seq >= 800 {
                    *at += pause_ms * 1_000_000;
                }
            }
            s.run(20.0);
            assert!(s.underruns() <= 1, "{pause_ms} ms pause: {} underruns", s.underruns());
            assert_eq!(s.stats.playing.load(Relaxed), 1);
        }
    }

    #[test]
    fn clean_end_is_not_an_underrun_and_next_stream_plays() {
        let mut s = Sim::new(2.0, 0.0, 0.0, 40.0);
        let mut again = s.packets.clone();
        let mut end = s.packets.last().unwrap().1;
        end.flags = crate::packet::FLAG_END;
        end.len = 0;
        s.packets.push((2_000_100_000, end));
        for (at, p) in &mut again {
            *at += 2_100_000_000;
            p.stream_id = 2;
        }
        s.packets.extend(again);
        end.stream_id = 2;
        s.packets.push((4_100_100_000, end));
        s.run(5.0);
        assert_eq!(s.underruns(), 0);
        assert_eq!((s.intake.streams, s.intake.rejected), (2, 0));
        assert!(s.out[3 * 48000..3 * 48000 + 48].iter().any(|v| v.abs() > 0.4));
    }

    #[test]
    fn second_simultaneous_sender_is_ignored() {
        let mut s = Sim::new(2.0, 0.0, 0.0, 40.0);
        let mut other = s.packets.clone();
        for (at, p) in &mut other {
            *at += 3_000_000;
            p.stream_id = 2;
        }
        let n = other.len() as u64;
        s.packets.extend(other);
        s.run(2.0);
        assert_eq!(s.intake.streams, 1);
        assert!(s.intake.rejected >= n - 2);
        assert_eq!(s.underruns(), 0);
    }

    #[test]
    fn irregular_sound_card_does_not_bend_the_pitch() {
        // A virtual device: every second or so its callbacks shift by a whole block for a while.
        let mut s = Sim::new(121.0, 0.0, 1.0, 40.0);
        let mut next = 0;
        let mut worst = 0f64;
        for block in 1..12_000u64 {
            let shift = (noise(block / 150) * 3.0) as u64 * 10_000_000;
            let now = block * 10_000_000 + shift;
            while next < s.packets.len() && s.packets[next].0 <= now {
                let (at, p) = s.packets[next];
                s.intake.on_packet(p, at);
                next += 1;
            }
            s.playout.begin_block(now);
            (0..480).for_each(|_| { s.playout.next(); });
            worst = worst.max((s.stats.milli_ppm.load(Relaxed) as f64 / 1000.0).abs());
        }
        assert_eq!(s.underruns(), 0);
        assert_eq!(s.stats.resyncs.load(Relaxed), 0);
        assert!(worst < 100.0, "{worst}");
    }

    #[test]
    fn far_too_much_audio_is_skipped_without_a_pitch_change_or_click() {
        let mut s = Sim::new(61.0, 0.0, 0.0, 40.0);
        // The network path suddenly becomes 80 ms shorter.
        for (at, p) in &mut s.packets {
            if p.seq < 2000 {
                *at += 80_000_000;
            }
        }
        s.run(60.0);
        assert_eq!(s.stats.resyncs.load(Relaxed), 1);
        assert!(s.ppm.iter().all(|p| p.abs() < 100.0));
        assert!(mean(&s.fill_ms[5000..]) < 46.0);
        for w in s.out[48000..].windows(2) {
            assert!((w[1] - w[0]).abs() < 0.09, "{}", (w[1] - w[0]).abs());
        }
    }

    #[test]
    fn output_tone_is_continuous_under_drift() {
        let mut s = Sim::new(61.0, 80.0, 3.0, 40.0);
        s.run(60.0);
        // Skip start-up; the steepest slope of the tone is 0.0654 per sample.
        for w in s.out[48000..].windows(2) {
            assert!((w[1] - w[0]).abs() < 0.0662);
        }
    }
}
