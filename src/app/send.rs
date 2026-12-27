use std::net::{SocketAddr, ToSocketAddrs, UdpSocket};
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use shackpatch::packet::{MAX_PACKET, Packet};
use shackpatch::packetizer::Packetizer;

use super::devices::{Kind, find};
use super::input::Input;
use super::program::Program;
use super::{Pacer, config, now_ns, use_audio_priority};
use crate::{SendArgs, Source};

fn open(args: &SendArgs) -> Result<(Input, String)> {
    let device = |kind, spec: &str, loopback| -> Result<(Input, String)> {
        let e = find(kind, spec)?;
        let what = if loopback { "loopback of " } else { "" };
        let input = Input::device(&e, loopback)?;
        Ok((input, format!("{what}{}", e.describe())))
    };
    match &args.source {
        Source::Capture(d) => device(Kind::Capture, d, false),
        Source::Loopback(d) => device(Kind::Playback, d, true),
        Source::Program(n) => Ok((Input::Program(Program::open(n, now_ns())?), format!("the sound of {n}"))),
        Source::Tone(hz) => {
            Ok((Input::tone(*hz, args.tone_clock_ppm), format!("{hz} Hz test tone at -6 dBFS")))
        }
    }
}

pub fn run(args: SendArgs) -> Result<()> {
    let to: SocketAddr = args
        .to
        .to_socket_addrs()
        .with_context(|| format!("cannot resolve \"{}\" (expected HOST:PORT)", args.to))?
        .min_by_key(|a| a.is_ipv6())
        .context("address resolved to nothing")?;
    ensure!(to.ip().is_loopback(), "send has no protection, so it only sends to 127.0.0.1. Use the window between PCs");
    let socket = UdpSocket::bind((to.ip(), 0))?;

    let stream_id = config::random() as u32;
    let mut packetizer = Packetizer::new(stream_id, args.frame_ms as usize * 48, args.gain_db);
    let mut pacer = Pacer::new(args.duration_s)?;
    let (mut input, name) = open(&args)?;
    println!("source: {name}\nsending to {to}, stream {stream_id:08x}, {} ms packets", args.frame_ms);

    let mut buf = [0u8; MAX_PACKET];
    let mut last_error = None;
    let (mut sent, mut failed) = (0u64, 0u64);
    let mut send = |p: &Packet| {
        let n = p.encode(&mut buf);
        match socket.send_to(&buf[..n], to) {
            Ok(_) => sent += 1,
            Err(e) => {
                failed += 1;
                last_error = Some(e);
            }
        }
        (sent, failed)
    };

    let mut totals = (0, 0);
    let mut shown = (0, 0);
    let mut shown_device = (0, 0);
    let mut result = Ok(());
    use_audio_priority();
    while pacer.running() {
        let now = now_ns();
        while let Some(s) = input.next(now) {
            packetizer.push(s, |p| totals = send(p));
        }
        let device = input.losses();
        result = input.check();
        if result.is_err() {
            break;
        }
        if let Some(t) = pacer.line_due() {
            let peak = packetizer.take_peak();
            println!(
                "[{t:>5}s] sent {:>4} | send errors {} | capture glitches {} | dropped {} smp | peak {:>6.1} dBFS{}",
                totals.0 - shown.0,
                totals.1 - shown.1,
                device.0 - shown_device.0,
                device.1 - shown_device.1,
                20.0 * peak.max(1e-6).log10(),
                if peak > 1.0 { " CLIPPING" } else { "" },
            );
            shown = totals;
            shown_device = device;
        }
        std::thread::sleep(Duration::from_millis(1));
    }

    // Repeated because UDP may lose one. The sequence number is not consumed.
    for _ in 0..3 {
        send(packetizer.end());
        std::thread::sleep(Duration::from_millis(5));
    }
    println!(
        "\nsummary: {:.1} s, {} packets sent, {} send errors, {} capture glitches, {} samples dropped",
        pacer.elapsed_s(), totals.0, totals.1, shown_device.0, shown_device.1
    );
    if let Some(e) = last_error {
        println!("last send error: {e}");
    }
    result
}
