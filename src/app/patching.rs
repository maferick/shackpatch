//! Makes the running audio match the wanted patches.
//!
//! All cords from one input device share its one capture stream, see `taps`. Every cord into an
//! output opens its own playback stream, and Windows mixes them.
//!
//! * device -> another PC: capture, a pump thread, packets on the network. A source with cords to
//!   several PCs has a pump and a stream for each, so that they do not depend on each other
//! * line -> device: packets from the network, the jitter buffer, playback
//! * device -> device: capture, a pump thread, packets handed straight to the jitter buffer.
//!   Using the same path gives local cables the same correction for unequal sound card clocks.

use std::collections::{BTreeMap, BTreeSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::thread::{JoinHandle, sleep, spawn};
use std::time::{Duration, Instant};

use anyhow::Result;
use shackpatch::WIRE_RATE;
use shackpatch::engine::{Intake, Playout, receiver};
use shackpatch::link::Status;
use shackpatch::packetizer::Packetizer;
use shackpatch::stats::PlayoutStats;
use shackpatch::twice::Twice;

use super::board::{Board, Drops, PatchView, State, Why};
use super::config::{Channel, Config, Dest, Patch, Source, SourceSettings, program_input, random};
use super::devices::{Health, Kind, find_exact, names};
use super::input::{ChannelSwitch, Input};
use super::net::Feed;
use super::program::running;
use super::recv::run_clocked;
use super::taps::{Key, OpenInputs, Tap};
use super::transmit::Gated;
use super::stalls::Stalls;
use super::{fault, now_ns, use_audio_priority};

pub const FRAME: usize = 480;
const RETRY: Duration = Duration::from_secs(2);
const DEVICE_SCAN: Duration = Duration::from_secs(2);
/// How long a dropout stays visible.
const TROUBLE: Duration = Duration::from_secs(10);
/// Opening devices causes harmless glitches; they are not shown.
const SETTLING: Duration = Duration::from_secs(2);
/// The footer reports on this much history.
const HISTORY: Duration = Duration::from_secs(600);
/// An armed transmitter that hears nothing for this long becomes safe again.
const DISARM_AFTER: Duration = Duration::from_secs(10);

/// Loudest sample since it was last read, as f32 bits. Works because for non-negative floats the
/// bit patterns sort like the values.
#[derive(Default)]
pub struct Peak(AtomicU32);

impl Peak {
    pub fn note(&self, peak: f32) {
        self.0.fetch_max(peak.to_bits(), Relaxed);
    }

    /// In dBFS; -120 for nothing at all.
    pub fn take_db(&self) -> f32 {
        20.0 * f32::from_bits(self.0.swap(0, Relaxed)).max(1e-6).log10()
    }
}

/// Live values of one cable, shared with its audio threads.
#[derive(Default)]
pub struct Flow {
    pub peak: Peak,
    /// What reached the sound card.
    out_peak: Arc<Peak>,
    pub playout: Arc<PlayoutStats>,
    /// Packets of an incoming line.
    pub received: AtomicU64,
    pub lost: AtomicU64,
    /// Packets of which only the second copy came.
    pub rescued: AtomicU64,
    /// Packets sent over the network, and packets that could not be sent.
    sent: AtomicU64,
    /// How many of those went out a second time.
    again: AtomicU64,
    unsent: AtomicU64,
    /// Capture glitches plus dropped samples.
    capture_loss: AtomicU64,
    failed: AtomicBool,
}

/// Source settings, readable by the audio threads.
#[derive(Default)]
struct Knobs {
    channel: ChannelSwitch,
    gain_db: AtomicU32,
    /// Send every packet a second time.
    twice: AtomicBool,
}

impl Knobs {
    fn set(&self, s: SourceSettings) {
        self.channel.set(s.channel);
        self.gain_db.store(s.gain_db.to_bits(), Relaxed);
    }
}

struct Running {
    flow: Arc<Flow>,
    knobs: Arc<Knobs>,
    buffer_ms: u32,
    stop: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
    playback: Option<(cpal::Stream, Arc<Health>)>,
    /// Set for cables that send: the PC, and the label they are offered under.
    offered_as: Option<(String, String)>,
    since: Instant,
    losses: u64,
    /// Dry, late and realigned while the buffer first filled up. That is normal, so not shown.
    settling: [u64; 3],
    trouble_until: Option<Instant>,
    numbers: Vec<(&'static str, String)>,
    detail_at: Option<Instant>,
}

/// Where a cord's samples come from.
enum From {
    Tone(Input),
    Device(Tap),
}

// One per cord, so its size does not matter.
#[allow(clippy::large_enum_variant)]
enum Out {
    /// To the PC with this id.
    Network(Arc<Board>, String),
    Local(Intake),
}

/// Moves audio from a source to the network or to a local jitter buffer.
fn pump(mut from: From, mut out: Out, stream: u32, knobs: Arc<Knobs>, flow: Arc<Flow>, stop: Arc<AtomicBool>) {
    use_audio_priority();
    let mut packetizer = Packetizer::new(stream, FRAME, 0.0);
    let mut started = false;
    let mut stalls = Stalls::new("cord");
    let mut copies = Twice::default();
    while !stop.load(Relaxed) && !fault::down() {
        packetizer.set_gain_db(f32::from_bits(knobs.gain_db.load(Relaxed)));
        let now = now_ns();
        for _ in 0..WIRE_RATE {
            let s = match &mut from {
                From::Tone(i) => i.next(now),
                From::Device(t) => t.next().map(|pair| {
                    if !std::mem::replace(&mut started, true) {
                        packetizer.start_at(t.start());
                    }
                    knobs.channel.pick(pair)
                }),
            };
            let Some(s) = s else { break };
            packetizer.push(s, |p| {
                flow.peak.note(p.peak());
                match &mut out {
                    Out::Network(b, pc) => {
                        let count = if b.net.send_audio(pc, p) { &flow.sent } else { &flow.unsent };
                        count.fetch_add(1, Relaxed);
                        if knobs.twice.load(Relaxed) {
                            copies.add(p, now);
                        }
                    }
                    Out::Local(intake) => {
                        intake.on_packet(*p, now);
                    }
                }
            });
        }
        send_copies(&mut copies, &out, &flow, now);
        if let From::Device(t) = &from {
            flow.capture_loss.store(t.losses(), Relaxed);
            if t.failed() {
                flow.failed.store(true, Relaxed);
                break;
            }
        }
        sleep(Duration::from_millis(1));
        stalls.beat(1_000_000);
    }
    // The last copies do not wait for their time.
    send_copies(&mut copies, &out, &flow, u64::MAX);
    if let Out::Network(b, pc) = out {
        // Tells the far side that this silence is intended. Repeated because UDP may lose one.
        for _ in 0..3 {
            b.net.send_audio(&pc, packetizer.end());
            sleep(Duration::from_millis(2));
        }
    }
}

fn send_copies(copies: &mut Twice, out: &Out, flow: &Flow, now: u64) {
    while let (Out::Network(b, pc), Some(p)) = (out, copies.due(now)) {
        flow.again.fetch_add(b.net.send_audio(pc, &p) as u64, Relaxed);
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
    }
}

/// Sound of one cord that kept dropping, without ten quiet seconds in between.
struct Stretch {
    cord: Patch,
    first: Instant,
    last: Instant,
}

/// What of it falls in the last ten minutes. When several cords drop at the same time, that counts once.
fn tally(drops: &[Stretch], now: Instant) -> Drops {
    let ago = |t: Instant| now.saturating_duration_since(t).min(HISTORY);
    let mut spans: Vec<(Duration, Duration)> = drops.iter().map(|s| (ago(s.first), ago(s.last))).collect();
    spans.sort_by_key(|(first, _)| std::cmp::Reverse(*first));
    let (mut count, mut total, mut until) = (0, Duration::ZERO, None::<Duration>);
    for (first, last) in spans {
        // Times count back from now, so the later one is the smaller.
        let from = match until {
            Some(u) if first >= u => u,
            _ => {
                count += 1;
                first
            }
        };
        total += from.saturating_sub(last);
        until = Some(until.map_or(last, |u| u.min(last)));
    }
    Drops { count, seconds: total.as_secs() / 5 * 5 }
}

impl Running {
    fn start(board: &Arc<Board>, patch: &Patch, config: &Config, inputs: &OpenInputs) -> Result<Running> {
        let (settings, buffer_ms) = (config.settings_for(&patch.from), config.buffer_ms);
        let from = match Key::of(&patch.from) {
            Some(k) => Some(From::Device(inputs.tap(&k)?)),
            None if patch.from == Source::Tone => Some(From::Tone(Input::tone(1000.0, 0.0))),
            None => None,
        };
        let flow = Arc::new(Flow::default());
        let knobs = Arc::new(Knobs::default());
        knobs.set(settings);
        // Dropping this on an early return stops whatever was already started.
        let mut run = Running {
            flow: flow.clone(),
            knobs: knobs.clone(),
            buffer_ms,
            stop: Arc::default(),
            threads: vec![],
            playback: None,
            offered_as: None,
            since: Instant::now(),
            losses: 0,
            settling: [0; 3],
            trouble_until: None,
            numbers: vec![],
            detail_at: None,
        };

        let play = |rate: u32| -> (Intake, Gated<Playout>) {
            let (intake, playout) = receiver(rate, buffer_ms as f64, flow.playout.clone());
            (intake, Gated::new(playout, board.gate(&patch.to), flow.out_peak.clone()))
        };
        let test = config.test.clone().unwrap_or_default();
        let intake = match &patch.to {
            Dest::Pc(_) => None,
            Dest::Playback(name) if !test.pretending() => {
                let endpoint = find_exact(Kind::Playback, name)?;
                let (intake, render) = play(endpoint.rate());
                let health = Arc::new(Health::default());
                run.playback = Some((endpoint.play(health.clone(), render)?, health));
                Some(intake)
            }
            Dest::Playback(_) | Dest::Silent => {
                let (intake, render) = play(WIRE_RATE);
                let file = format!("{} to {}.wav", patch.from.label(), patch.to.device_name());
                let wav = test.record_to.map(|dir| dir.join(file));
                let stop = run.stop.clone();
                run.threads.push(spawn(move || {
                    let _ = run_clocked(render, wav.as_deref(), || stop.load(Relaxed) || fault::down());
                }));
                Some(intake)
            }
        };

        let (from, out) = match (from, intake, &patch.to) {
            (Some(from), Some(intake), _) => (from, Out::Local(intake)),
            (Some(from), None, Dest::Pc(pc)) => (from, Out::Network(board.clone(), pc.clone())),
            (None, Some(intake), _) => {
                let feed = Feed { patch: patch.clone(), intake, flow };
                board.net.add_feed(feed);
                return Ok(run);
            }
            _ => anyhow::bail!("A line from another PC cannot be passed on. Plug it in there"),
        };
        let stream = random() as u32 | 1;
        if let Out::Network(_, pc) = &out {
            let line = (pc.clone(), patch.from.label());
            board.sending.lock().unwrap().insert(line.clone(), stream);
            run.offered_as = Some(line);
        }
        knobs.twice.store(twice(board, config, &patch.to), Relaxed);
        let stop = run.stop.clone();
        run.threads.push(spawn(move || pump(from, out, stream, knobs, flow, stop)));
        Ok(run)
    }

    fn stop(mut self, board: &Board, patch: &Patch) {
        self.stop.store(true, Relaxed);
        board.net.remove_feed(patch);
        if let Some(line) = &self.offered_as {
            board.sending.lock().unwrap().remove(line);
        }
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }

    fn broken(&self) -> bool {
        self.flow.failed.load(Relaxed) || self.playback.as_ref().is_some_and(|(_, h)| h.check().is_err())
    }

    /// Reads the live values. `idle` means the source is known to be silent right now.
    /// Notes each stretch of dropouts in `drops`.
    fn view(&mut self, patch: &Patch, idle: Option<Why>, drops: &mut Vec<Stretch>) -> PatchView {
        let (flow, now) = (&self.flow, Instant::now());
        let (level_db, out_db) = (flow.peak.take_db(), flow.out_peak.take_db());
        let (received, lost) = (flow.received.load(Relaxed), flow.lost.load(Relaxed));
        let p = &flow.playout;
        let (under, late, resyncs) =
            (p.underruns.load(Relaxed), p.late.load(Relaxed), p.resyncs.load(Relaxed));
        let losses = lost + under + late + resyncs + flow.unsent.load(Relaxed) + flow.capture_loss.load(Relaxed);
        if losses > self.losses && idle.is_none() && self.since.elapsed() > SETTLING {
            let going_on = self.trouble_until.is_some_and(|t| now < t);
            match drops.iter_mut().rev().find(|s| going_on && s.cord == *patch) {
                Some(s) => s.last = now,
                None => drops.push(Stretch { cord: patch.clone(), first: now, last: now }),
            }
            self.trouble_until = Some(now + TROUBLE);
        }
        self.losses = losses;
        if self.since.elapsed() <= SETTLING {
            self.settling = [under, late, resyncs];
        }
        let [under, late, resyncs] = [under - self.settling[0], late - self.settling[1], resyncs - self.settling[2]];

        let (comes_in, goes_out) = (matches!(patch.from, Source::Line(..)), matches!(patch.to, Dest::Pc(_)));
        if self.detail_at.is_none_or(|t| t.elapsed() >= Duration::from_secs(1)) {
            self.detail_at = Some(now);
            let mut n = vec![];
            if comes_in {
                n.push(("Packets received", received.to_string()));
                n.push(("Saved by the second copy", flow.rescued.load(Relaxed).to_string()));
                n.push(("Lost on the way", lost.to_string()));
                n.push(("Too late to play", late.to_string()));
            } else if goes_out {
                n.push(("Packets sent", flow.sent.load(Relaxed).to_string()));
                n.push(("Sent a second time", flow.again.load(Relaxed).to_string()));
                n.push(("Could not be sent", flow.unsent.load(Relaxed).to_string()));
            }
            if !goes_out {
                let fill = p.fill.take().map_or("empty".into(), |(_, avg, _)| {
                    format!("{:.0} ms", avg * 1000.0 / WIRE_RATE as f64)
                });
                n.push(("Buffer now", fill));
                n.push(("Buffer ran dry", under.to_string()));
                n.push(("Realigned", resyncs.to_string()));
                let ppm = p.milli_ppm.load(Relaxed) / 1000;
                n.push(("Speed correction", format!("{ppm:+} ppm")));
            }
            if !comes_in {
                n.push(("Glitches at the input", flow.capture_loss.load(Relaxed).to_string()));
            }
            self.numbers = n;
        }
        PatchView {
            state: idle.map_or(State::Live, State::Waiting),
            level_db,
            out_db,
            trouble: self.trouble_until.is_some_and(|t| now < t),
            numbers: self.numbers.clone(),
        }
    }
}

/// Whether sound to this destination goes out twice.
fn twice(board: &Board, config: &Config, to: &Dest) -> bool {
    let to_old = config.test.as_ref().is_some_and(|t| t.twice_to_old);
    let takes = |pc: &String| to_old || board.link.lock().unwrap().takes_twice(pc);
    config.send_twice && matches!(to, Dest::Pc(pc) if takes(pc))
}

/// The programs that something here wants the sound of.
fn wanted_programs(board: &Board, config: &Config) -> BTreeSet<String> {
    let mut wanted = config.programs();
    wanted.extend(board.watched().iter().filter_map(|s| s.program().map(String::from)));
    wanted
}

/// Which of these run now, as input names.
fn there(wanted: BTreeSet<String>, config: &Config) -> Vec<String> {
    let there = match config.test.as_ref().filter(|t| t.pretending()) {
        Some(t) => wanted.into_iter().filter(|w| t.programs().any(|(p, part, _)| p == w || part == Some(w))).collect(),
        None => running(wanted),
    };
    there.iter().map(|p| program_input(p)).collect()
}

/// Whether the device of this source is there now. `captures` includes running programs.
fn is_there(s: &Source, captures: &[String], playbacks: &[String]) -> bool {
    match s {
        Source::Capture(n) | Source::Left(n) | Source::Right(n) => captures.contains(n),
        Source::Loopback(n) => playbacks.contains(n),
        Source::Tone | Source::Line(..) => true,
    }
}

/// Why this patch cannot run right now, if so.
fn blocked(patch: &Patch, board: &Board, captures: &[String], playbacks: &[String]) -> Option<Why> {
    if !is_there(&patch.from, captures, playbacks) {
        return Some(if patch.from.program().is_some() { Why::ProgramClosed } else { Why::SourceUnplugged });
    }
    match &patch.to {
        Dest::Playback(n) if !playbacks.contains(n) => Some(Why::DestUnplugged),
        Dest::Pc(id) if board.link.lock().unwrap().status_of(id, now_ns()) != Status::Linked => Some(Why::OtherPc),
        _ => None,
    }
}

fn device_names(board: &Board, kind: Kind) -> Result<Vec<String>> {
    if let Some(t) = board.config().test.as_ref().filter(|t| t.pretending()) {
        return Ok(match kind {
            Kind::Capture => t.pretend_inputs.iter().map(|p| p.name.clone()).collect(),
            Kind::Playback => t.pretend_outputs.clone(),
        });
    }
    names(kind)
}

/// How many of the five lamp segments light up. The first does for anything clearly above the
/// noise of a silent input.
pub fn segments(db: f32) -> usize {
    [-60.0, -45.0, -32.0, -20.0, -8.0].iter().filter(|from| db > **from).count()
}

/// Changes when something in the window should look different.
fn visible(board: &Board) -> u64 {
    let mut h = DefaultHasher::new();
    let link = board.link_view();
    let found: Vec<_> = link.found.iter().map(|f| (&f.name, f.adding, f.age)).collect();
    let pcs: Vec<_> = link.pcs().map(|m| (&m.name, m.status, m.age, &m.lines)).collect();
    format!("{found:?} {pcs:?}").hash(&mut h);
    (!board.notices.lock().unwrap().is_empty()).hash(&mut h);
    let seen = board.seen.lock().unwrap();
    for (s, db) in &seen.levels {
        (s, segments(*db)).hash(&mut h);
    }
    for (p, v) in &seen.patches {
        (p, format!("{:?}", v.state), segments(v.out_db), v.trouble).hash(&mut h);
    }
    (&seen.captures, &seen.playbacks, seen.drops, &seen.mono).hash(&mut h);
    (&seen.port_error, &seen.save_error, format!("{:?}", seen.firewall)).hash(&mut h);
    h.finish()
}

pub fn run(board: &Arc<Board>) {
    let mut running: BTreeMap<Patch, Running> = BTreeMap::new();
    let mut failed: BTreeMap<Patch, (Instant, String)> = BTreeMap::new();
    let mut heard: BTreeMap<Dest, Instant> = BTreeMap::new();
    let mut drops: Vec<Stretch> = vec![];
    let mut inputs = OpenInputs::default();
    let mut shown = 0;
    let mut scanned: Option<Instant> = None;
    let mut last_save = Instant::now();
    let (mut captures, mut playbacks, mut talking) = (vec![], vec![], vec![]);
    let mut asked = BTreeSet::new();
    let mut last_round = now_ns();

    while !board.stopping() {
        fault::here("patching");
        let now = now_ns();
        if now - last_round > DISARM_AFTER.as_nanos() as u64 {
            // Nobody can have watched the transmitter meanwhile.
            board.disarm(|_| true, "this PC was asleep, or stood still");
        }
        last_round = now;
        let scan = scanned.is_none_or(|t| t.elapsed() > DEVICE_SCAN);
        if scan {
            // If Windows cannot list devices for a moment, keep the previous list.
            captures = device_names(board, Kind::Capture).unwrap_or(captures);
            playbacks = device_names(board, Kind::Playback).unwrap_or(playbacks);
            scanned = Some(Instant::now());
            let mut seen = board.seen.lock().unwrap();
            seen.captures.clone_from(&captures);
            seen.playbacks.clone_from(&playbacks);
        }
        let config = board.config();
        let wanted = wanted_programs(board, &config);
        // A new cord should not have to wait for the next look.
        if scan || wanted != asked {
            talking = there(wanted.clone(), &config);
            asked = wanted;
        }
        let captures: Vec<String> = captures.iter().chain(&talking).cloned().collect();
        board.net.port.store(config.port, Relaxed);
        let patches = config.patches();

        // Stop what is no longer wanted or no longer possible.
        let ended: Vec<Patch> = running
            .iter()
            .filter(|(p, r)| {
                !patches.contains(p)
                    || r.buffer_ms != config.buffer_ms
                    || r.broken()
                    || blocked(p, board, &captures, &playbacks).is_some()
            })
            .map(|(p, _)| p.clone())
            .collect();
        for p in ended {
            if let Some(r) = running.remove(&p) {
                if r.broken() {
                    failed.insert(p.clone(), (Instant::now(), "The sound device stopped".into()));
                }
                r.stop(board, &p);
            }
        }
        failed.retain(|p, _| patches.contains(p));

        // Lamps on show and cords that can run need their device open; nothing else does.
        let mut listening: BTreeSet<Source> = board.watched();
        listening.retain(|s| is_there(s, &captures, &playbacks));
        let can_run = patches.iter().filter(|p| blocked(p, board, &captures, &playbacks).is_none());
        listening.extend(can_run.map(|p| p.from.clone()));
        inputs.keep(&listening.iter().filter_map(Key::of).collect(), config.test.as_ref());

        let mut views = BTreeMap::new();
        for patch in patches {
            let reason = blocked(patch, board, &captures, &playbacks);
            let resting = failed.get(patch).is_some_and(|(at, _)| at.elapsed() < RETRY);
            if reason.is_none() && !resting && !running.contains_key(patch) {
                match Running::start(board, patch, &config, &inputs) {
                    Ok(r) => {
                        failed.remove(patch);
                        running.insert(patch.clone(), r);
                    }
                    Err(e) => {
                        failed.insert(patch.clone(), (Instant::now(), format!("{e:#}")));
                    }
                }
            }
            let view = if let Some(r) = running.get_mut(patch) {
                r.knobs.set(config.settings_for(&patch.from));
                r.knobs.twice.store(twice(board, &config, &patch.to), Relaxed);
                let idle = match &patch.from {
                    Source::Line(pc, l) => board.line_idle(pc, l),
                    _ => None,
                };
                r.view(patch, idle, &mut drops)
            } else {
                let state = match (reason, failed.get(patch)) {
                    (Some(r), _) => State::Waiting(r),
                    (None, Some((_, e))) => State::Failed(e.clone()),
                    (None, None) => State::Waiting(Why::Starting),
                };
                PatchView { state, level_db: -120.0, out_db: -120.0, trouble: false, numbers: vec![] }
            };
            views.insert(patch.clone(), view);
        }

        // An armed transmitter becomes safe when its device goes, or when nothing has fed it for
        // a while: whoever comes back later should not find it still open.
        let armed = board.armed();
        heard.retain(|d, _| armed.contains(d));
        for d in armed {
            let gone = matches!(&d, Dest::Playback(n) if !playbacks.contains(n));
            let fed = views.iter().any(|(p, v)| p.to == d && v.state == State::Live);
            let last = heard.entry(d.clone()).or_insert_with(Instant::now);
            if fed {
                *last = Instant::now();
            }
            if gone || last.elapsed() > DISARM_AFTER {
                board.disarm(|x| *x == d, if gone { "it was unplugged" } else { "nothing was coming in" });
            }
        }

        let measured = inputs.levels();
        let mut levels: BTreeMap<Source, f32> = BTreeMap::new();
        for s in listening {
            if let Some(m) = Key::of(&s).and_then(|k| measured.get(&k)) {
                let set = config.settings_for(&s);
                let raw = match set.channel {
                    Channel::Left => m[0],
                    Channel::Right => m[1],
                    Channel::Both => m[2],
                };
                levels.insert(s, if raw <= -120.0 { raw } else { raw + set.gain_db });
            }
        }
        for ((pc, label), peak) in board.net.line_peaks.lock().unwrap().iter() {
            levels.insert(Source::Line(pc.clone(), label.clone()), peak.take_db());
        }
        for (_, v) in views.iter().filter(|(p, _)| p.from == Source::Tone) {
            levels.insert(Source::Tone, v.level_db);
        }

        drops.retain(|s| s.last.elapsed() < HISTORY);
        {
            let mut seen = board.seen.lock().unwrap();
            seen.patches = views;
            seen.levels = levels;
            seen.drops = tally(&drops, Instant::now());
            seen.mono.extend(inputs.mono().cloned());
        }
        let look = visible(board);
        if look != shown {
            shown = look;
            board.redraw();
        }

        if last_save.elapsed() > Duration::from_secs(1) {
            board.save_if_needed();
            last_save = Instant::now();
        }
        board.wait(Duration::from_millis(100));
    }
    for (p, r) in running {
        r.stop(board, &p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_bad_stretch_is_not_a_click() {
        let start = Instant::now();
        let at = |s: u64| start + Duration::from_secs(s);
        let of = |cord: &str, first, last| Stretch {
            cord: Patch { from: Source::Capture(cord.into()), to: Dest::Silent },
            first: at(first),
            last: at(last),
        };
        let told = |drops: &[Stretch], now| {
            let d = tally(drops, at(now));
            (d.count, d.seconds)
        };
        assert_eq!(told(&[], 5), (0, 0));
        assert_eq!(told(&[of("a", 5, 5)], 9), (1, 0));
        assert_eq!(told(&[of("a", 5, 187)], 190), (1, 180));
        assert_eq!(told(&[of("a", 5, 6), of("a", 50, 110)], 190), (2, 60));
        // Two cords at the same time, and one within the other.
        assert_eq!(told(&[of("a", 5, 65), of("b", 35, 95), of("c", 40, 41)], 190), (1, 90));
        assert_eq!(told(&[of("b", 7, 7), of("a", 7, 7)], 9), (1, 0));
        // Only what is in the last ten minutes.
        assert_eq!(told(&[of("a", 100, 800)], 1000), (1, 400));
    }
}
