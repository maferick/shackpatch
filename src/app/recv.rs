use std::io::ErrorKind;
use std::net::{ToSocketAddrs, UdpSocket};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::thread::{JoinHandle, sleep, spawn};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, ensure};
use shackpatch::WIRE_RATE;
use shackpatch::engine::{Intake, Playout, receiver};
use shackpatch::packet::Packet;
use shackpatch::stats::PlayoutStats;

use super::devices::{Health, Kind, Render, find};
use super::stalls::Stalls;
use super::{Pacer, catch_up, now_ns, stop, stopping, use_audio_priority};
use crate::{RecvArgs, Sink};

/// Runs the engine inside the sound card callback and notes how late callbacks come.
pub struct DeviceRender {
    playout: Playout,
    last_ns: u64,
    max_gap_ns: Arc<AtomicU64>,
}

impl DeviceRender {
    pub fn new(playout: Playout, max_gap_ns: Arc<AtomicU64>) -> Self {
        DeviceRender { playout, last_ns: 0, max_gap_ns }
    }
}

impl Render for DeviceRender {
    fn begin_block(&mut self) {
        let now = now_ns();
        if self.last_ns != 0 {
            self.max_gap_ns.fetch_max(now - self.last_ns, Relaxed);
        }
        self.last_ns = now;
        self.playout.begin_block(now);
    }

    fn next(&mut self) -> f32 {
        self.playout.next()
    }
}

impl Render for Playout {
    fn begin_block(&mut self) {
        Playout::begin_block(self, now_ns());
    }

    fn next(&mut self) -> f32 {
        Playout::next(self)
    }
}

/// Stands in for a sound card: takes 10 ms of audio every 10 ms of PC time.
pub fn run_clocked(mut render: impl Render, wav: Option<&Path>, stop: impl Fn() -> bool) -> Result<()> {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: WIRE_RATE,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut writer = wav
        .map(|p| hound::WavWriter::create(p, spec).with_context(|| format!("cannot write {}", p.display())))
        .transpose()?;
    use_audio_priority();
    let mut stalls = Stalls::new("stand-in output");
    let start = now_ns();
    let mut blocks = 0u64;
    while !stop() {
        let now = now_ns();
        blocks = catch_up(blocks, (now - start) / 10_000_000, 100);
        let due = start + (blocks + 1) * 10_000_000;
        if now < due {
            sleep(Duration::from_nanos(due - now));
            continue;
        }
        render.begin_block();
        for _ in 0..WIRE_RATE / 100 {
            let s = (render.next() * 32768.0).round() as i16;
            if let Some(w) = &mut writer {
                w.write_sample(s)?;
            }
        }
        blocks += 1;
        stalls.beat(10_000_000);
    }
    writer.map(|w| w.finalize()).transpose()?;
    Ok(())
}

fn receive(socket: UdpSocket, intake: Arc<Mutex<Intake>>, garbage: Arc<AtomicU64>) {
    use_audio_priority();
    let mut buf = [0u8; 2048];
    while !stopping() {
        match socket.recv_from(&mut buf) {
            Ok((n, from)) => {
                let now = now_ns();
                match Packet::decode(&buf[..n]) {
                    Ok(p) => {
                        if intake.lock().unwrap().on_packet(p, now) {
                            println!("stream {:08x} from {from}", p.stream_id);
                        }
                    }
                    Err(_) => {
                        garbage.fetch_add(1, Relaxed);
                    }
                }
            }
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            Err(e) => {
                // Includes datagrams larger than the buffer, which Windows reports as an error.
                eprintln!("receive error: {e}");
                sleep(Duration::from_millis(20));
            }
        }
    }
}

/// Every running total the stats line shows, so one second is a plain subtraction.
fn counters(intake: &Intake, s: &PlayoutStats, garbage: &AtomicU64) -> [i64; 10] {
    let [received, lost, reordered, duplicate] = intake.totals();
    [
        received,
        lost,
        s.late.load(Relaxed),
        reordered,
        duplicate,
        s.underruns.load(Relaxed),
        s.concealed.load(Relaxed),
        s.resyncs.load(Relaxed),
        intake.rejected + garbage.load(Relaxed),
        intake.queue_full,
    ]
    .map(|v| v as i64)
}

fn counters_text(c: [i64; 10]) -> String {
    let [rx, lost, late, reord, dup, under, conc, resync, rejected, full] = c;
    let mut text = format!(
        "rx {rx:>4} | lost {lost} late {late} reord {reord} dup {dup} | underruns {under} concealed {:.0} ms resyncs {resync}",
        conc as f64 / 48.0
    );
    if rejected > 0 {
        text += &format!(" | rejected {rejected}");
    }
    if full > 0 {
        text += &format!(" | queue full {full}");
    }
    text
}

pub fn run(args: RecvArgs) -> Result<()> {
    let on = args.listen.to_socket_addrs().ok().and_then(|mut a| a.next());
    let on = on.with_context(|| format!("\"{}\" is not an address and port", args.listen))?;
    ensure!(on.ip().is_loopback(), "recv has no protection, so it only listens on 127.0.0.1. Use the window between PCs");
    let socket = UdpSocket::bind(on).with_context(|| format!("cannot listen on {on}"))?;
    socket.set_read_timeout(Some(Duration::from_millis(100)))?;

    let stats = Arc::new(PlayoutStats::default());
    let health = Arc::new(Health::default());
    let max_gap_ns = Arc::new(AtomicU64::new(0));
    let mut pacer = Pacer::new(args.duration_s)?;

    // `_stream` keeps the sound card running until the end of this function.
    let (intake, _stream, mut clocked, name): (_, _, Option<JoinHandle<Result<()>>>, _) = match args.sink {
        Sink::Device(spec) => {
            let e = find(Kind::Playback, &spec)?;
            let (intake, playout) = receiver(e.rate(), args.buffer_ms, stats.clone());
            let render = DeviceRender::new(playout, max_gap_ns.clone());
            (intake, Some(e.play(health.clone(), render)?), None, e.describe())
        }
        sink => {
            let (intake, playout) = receiver(WIRE_RATE, args.buffer_ms, stats.clone());
            let wav = match sink {
                Sink::Wav(p) => Some(p),
                _ => None,
            };
            let name = wav.as_ref().map_or("null".into(), |p| format!("WAV file {}", p.display()));
            let thread = spawn(move || run_clocked(playout, wav.as_deref(), stopping));
            (intake, None, Some(thread), name)
        }
    };
    println!("sink: {name}\nlistening on {}, buffer target {} ms", socket.local_addr()?, args.buffer_ms);

    let intake = Arc::new(Mutex::new(intake));
    let garbage = Arc::new(AtomicU64::new(0));
    let network = {
        let (intake, garbage) = (intake.clone(), garbage.clone());
        spawn(move || receive(socket, intake, garbage))
    };
    let totals = || counters(&intake.lock().unwrap(), &stats, &garbage);

    let mut shown = [0; 10];
    let mut result = Ok(());
    let (mut run_min, mut run_max, mut run_sum, mut run_n) = (f64::MAX, 0f64, 0.0, 0u32);
    while pacer.running() {
        sleep(Duration::from_millis(10));
        result = health.check();
        if result.is_err() || clocked.as_ref().is_some_and(|t| t.is_finished()) {
            break;
        }
        let Some(t) = pacer.line_due() else { continue };
        let now = totals();
        let delta = std::array::from_fn(|i| now[i] - shown[i]);
        shown = now;
        let ms = |v: f64| v * 1000.0 / WIRE_RATE as f64;
        let fill = match stats.fill.take() {
            Some((min, avg, max)) => {
                let (min, avg, max) = (ms(min as f64), ms(avg), ms(max as f64));
                run_min = run_min.min(min);
                run_max = run_max.max(max);
                run_sum += avg;
                run_n += 1;
                format!("fill {min:.1}/{avg:.1}/{max:.1} ms")
            }
            None => "fill -/-/- ms".into(),
        };
        let gap = match max_gap_ns.swap(0, Relaxed) {
            0 => String::new(),
            ns => format!(" | sink gap {:.1} ms", ns as f64 / 1e6),
        };
        let state = if stats.playing.load(Relaxed) == 1 { "" } else { " | waiting" };
        println!(
            "[{t:>5}s] {} | {fill} | {:+.1} ppm{gap}{state}",
            counters_text(delta),
            stats.milli_ppm.load(Relaxed) as f64 / 1000.0
        );
    }

    stop();
    let _ = network.join();
    if let Some(t) = clocked.take() {
        result = result.and(t.join().unwrap_or_else(|_| Err(anyhow!("audio writer crashed"))));
    }
    println!("\nsummary: {:.1} s, {} stream(s)", pacer.elapsed_s(), intake.lock().unwrap().streams);
    println!("  {}", counters_text(totals()));
    if run_n > 0 {
        println!(
            "  fill {run_min:.1}/{:.1}/{run_max:.1} ms (min/avg/max), last correction {:+.1} ppm",
            run_sum / run_n as f64,
            stats.milli_ppm.load(Relaxed) as f64 / 1000.0
        );
    }
    result
}
