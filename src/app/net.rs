//! The one UDP socket that carries audio, control messages and discovery.

use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::atomic::Ordering::{Acquire, Relaxed, Release};
use std::sync::atomic::{AtomicBool, AtomicU16};
use std::sync::{Arc, Mutex, RwLock, mpsc};
use std::time::Duration;

use shackpatch::control::Message;
use shackpatch::engine::Intake;
use shackpatch::link::{Event, Status};
use shackpatch::packet::{MAX_PACKET, Packet};

use super::board::Board;
use super::config::{DEFAULT_PORT, Patch, Source};
use super::patching::{Flow, Peak};
use super::stalls::Stalls;
use super::{now_ns, use_audio_priority};

/// A local destination that wants the audio of one incoming line.
pub struct Feed {
    pub patch: Patch,
    pub intake: Intake,
    pub flow: Arc<Flow>,
}

enum Change {
    Add(Feed),
    Remove(Patch),
}

/// Which incoming stream is which line.
#[derive(Clone, Default)]
struct Routes {
    from: Option<SocketAddr>,
    lines: Vec<(u32, String, Arc<Peak>)>,
}

/// The receive thread must never wait for another thread: one that holds a lock may itself be
/// waiting for a processor, and the sound would stop for that long. So it keeps its own copies,
/// and picks up news only when nobody is busy with it.
#[derive(Default)]
pub struct Net {
    socket: RwLock<Option<UdpSocket>>,
    /// Where audio goes. None while not linked.
    target: RwLock<Option<SocketAddr>>,
    /// For the receive thread, which owns the feeds.
    changes: Mutex<Vec<Change>>,
    routes: Mutex<Routes>,
    /// Set when there is something new in `changes` or `routes`.
    news: AtomicBool,
    /// The port to listen on; 0 until known.
    pub port: AtomicU16,
    /// How loud each incoming line is, by label, also when no cord takes it anywhere.
    pub line_peaks: Mutex<BTreeMap<String, Arc<Peak>>>,
}

impl Net {
    /// Sends one audio packet to the other PC. False if it could not be sent.
    pub fn send_audio(&self, p: &Packet) -> bool {
        let mut buf = [0u8; MAX_PACKET];
        let n = p.encode(&mut buf);
        let target = *self.target.read().unwrap();
        target.is_some_and(|to| self.send(&buf[..n], to))
    }

    pub fn add_feed(&self, f: Feed) {
        self.tell(Change::Add(f));
    }

    pub fn remove_feed(&self, p: &Patch) {
        self.tell(Change::Remove(p.clone()));
    }

    fn tell(&self, c: Change) {
        self.changes.lock().unwrap().push(c);
        self.news.store(true, Release);
    }

    /// Tells the receive thread which lines the other PC sends now.
    fn publish_routes(&self, board: &Board) {
        let (from, lines) = {
            let link = board.link.lock().unwrap();
            let lines: Vec<_> = link.last_lines().iter().map(|l| (l.stream, l.label.clone())).collect();
            (link.peer().map(|p| p.addr), lines)
        };
        let mut routes = self.routes.lock().unwrap();
        let same = routes.from == from
            && routes.lines.iter().map(|(s, l, _)| (*s, l)).eq(lines.iter().map(|(s, l)| (*s, l)));
        if !same {
            let mut peaks = self.line_peaks.lock().unwrap();
            let lines = lines.into_iter().map(|(s, l)| {
                let peak = peaks.entry(l.clone()).or_default().clone();
                (s, l, peak)
            });
            *routes = Routes { from, lines: lines.collect() };
            self.news.store(true, Release);
        }
    }

    /// Called by the receive thread. Does not wait: if somebody is busy, the next packet will do.
    fn catch_up(&self, feeds: &mut Vec<Feed>, routes: &mut Routes) {
        if !self.news.load(Acquire) {
            return;
        }
        let (Ok(mut changes), Ok(new)) = (self.changes.try_lock(), self.routes.try_lock()) else { return };
        self.news.store(false, Relaxed);
        for c in changes.drain(..) {
            match c {
                Change::Add(f) => feeds.push(f),
                Change::Remove(p) => feeds.retain(|f| f.patch != p),
            }
        }
        routes.clone_from(&new);
    }

    fn send(&self, bytes: &[u8], to: SocketAddr) -> bool {
        self.socket.read().unwrap().as_ref().is_some_and(|s| s.send_to(bytes, to).is_ok())
    }

    pub fn send_bye(&self, board: &Board) {
        let link = board.link.lock().unwrap();
        if let Some(p) = link.peer() {
            self.send(&Message::Bye { id: link.id.clone() }.encode(), p.addr);
        }
    }
}

fn open(on: IpAddr, port: u16) -> std::io::Result<UdpSocket> {
    let s = UdpSocket::bind((on, port))?;
    s.set_broadcast(true)?;
    s.set_read_timeout(Some(Duration::from_millis(100)))?;
    Ok(s)
}

/// Keeps the socket open on the chosen port and handles everything that arrives.
pub fn receive(board: &Arc<Board>) {
    use_audio_priority();
    let mut current: Option<(UdpSocket, IpAddr, u16)> = None;
    let mut buf = vec![0u8; 65_536];
    let mut stalls = Stalls::new("receive (time per packet)");
    let (mut feeds, mut routes) = (vec![], Routes::default());
    // Control messages change things that other threads look at, so another thread handles them.
    let (control, messages) = mpsc::channel::<(Message, SocketAddr, u64)>();
    let b = board.clone();
    let handler = std::thread::spawn(move || {
        for (m, from, now) in messages {
            on_control(&b, m, from, now);
        }
    });
    while !board.stopping() {
        let (on, port) = (board.listen_on, board.net.port.load(Relaxed));
        if port == 0 {
            std::thread::sleep(Duration::from_millis(5));
            continue;
        }
        if current.as_ref().is_none_or(|(_, o, p)| (*o, *p) != (on, port)) {
            *board.net.socket.write().unwrap() = None;
            current = None;
            let opened = open(on, port).and_then(|s| Ok((s.try_clone()?, s)));
            let error = match opened {
                Ok((copy, s)) => {
                    *board.net.socket.write().unwrap() = Some(copy);
                    current = Some((s, on, port));
                    None
                }
                Err(e) if e.kind() == ErrorKind::AddrInUse => Some(format!(
                    "Port {port} is already in use. Is ShackPatch already running?"
                )),
                Err(e) => Some(format!("Cannot use port {port}: {e}")),
            };
            let failed = error.is_some();
            board.seen.lock().unwrap().port_error = error;
            if failed {
                std::thread::sleep(Duration::from_secs(1));
                continue;
            }
        }
        let Some((socket, ..)) = &current else { continue };
        // Errors here are time-outs, or Windows reporting that an earlier packet found nobody.
        let Ok((n, from)) = socket.recv_from(&mut buf) else { continue };
        let now = now_ns();
        stalls.start();
        if Message::is_control(&buf[..n]) {
            if let Some(m) = Message::decode(&buf[..n]) {
                let _ = control.send((m, from, now));
            }
        } else if let Ok(p) = Packet::decode(&buf[..n]) {
            board.net.catch_up(&mut feeds, &mut routes);
            on_audio(&mut feeds, &routes, p, from, now);
        }
        stalls.beat(0);
    }
    drop(control);
    let _ = handler.join();
}

fn on_audio(feeds: &mut [Feed], routes: &Routes, p: Packet, from: SocketAddr, now: u64) {
    if routes.from != Some(from) {
        return;
    }
    let Some((_, label, peak)) = routes.lines.iter().find(|(s, ..)| *s == p.stream_id) else { return };
    peak.note(p.peak());
    for f in feeds {
        if matches!(&f.patch.from, Source::Line(l) if l == label) {
            f.flow.peak.note(p.peak());
            f.intake.on_packet(p, now);
            let [received, lost, ..] = f.intake.totals();
            f.flow.received.store(received, Relaxed);
            f.flow.lost.store(lost, Relaxed);
        }
    }
}

fn on_control(board: &Board, m: Message, from: SocketAddr, now: u64) {
    let (events, before, after) = {
        let mut link = board.link.lock().unwrap();
        let before = link.status(now);
        let events = link.on_message(m, from, now);
        (events, before, link.status(now))
    };
    for e in events {
        match e {
            Event::Reply(m) => {
                board.net.send(&m.encode(), from);
            }
            Event::PeerChanged => board.remember_peer(),
            Event::LinesPulled(labels) => board.lines_pulled(&labels),
            Event::Left => board.peer_left(),
        }
    }
    board.net.publish_routes(board);
    board.learn_lines();
    if before != after {
        board.wake();
    }
}

/// Where to look for other PCs: the broadcast address of every network this PC is on.
fn everywhere(on: IpAddr, port: u16) -> Vec<SocketAddr> {
    let mut hosts = vec![];
    if on.is_loopback() {
        hosts.push(on);
    } else {
        hosts.push(Ipv4Addr::BROADCAST.into());
        for i in if_addrs::get_if_addrs().unwrap_or_default() {
            if let if_addrs::IfAddr::V4(v4) = i.addr
                && !v4.ip.is_loopback()
                && let Some(b) = v4.broadcast
            {
                hosts.push(b.into());
            }
        }
    }
    let mut out: Vec<SocketAddr> =
        hosts.iter().flat_map(|h| [DEFAULT_PORT, port].map(|p| (*h, p).into())).collect();
    out.sort();
    out.dedup();
    out
}

/// Tells the other PC twice a second how things are, and looks for PCs now and then.
pub fn announce(board: &Arc<Board>) {
    const HELLO_NS: u64 = 500_000_000;
    let mut last_hello = 0;
    let mut last_look: Option<u64> = None;
    let mut last_lines = vec![];
    while !board.stopping() {
        std::thread::sleep(Duration::from_millis(50));
        let now = now_ns();
        let (lines, resting) = board.offered();
        let (hello, peer, linked) = {
            let mut link = board.link.lock().unwrap();
            link.tick(now);
            let hello = link.hello(lines.clone(), resting, now);
            (hello, link.peer().map(|p| p.addr), link.status(now) == Status::Linked)
        };
        board.net.publish_routes(board);
        // Only when it changes, because the audio threads read it.
        let target = peer.filter(|_| linked);
        if *board.net.target.read().unwrap() != target {
            *board.net.target.write().unwrap() = target;
        }
        if let Some(to) = peer
            && (now - last_hello > HELLO_NS || lines != last_lines)
        {
            board.net.send(&hello.encode(), to);
            last_hello = now;
            last_lines = lines;
        }
        let pause = if linked { 10_000_000_000 } else { 2_000_000_000 };
        if last_look.is_none_or(|t| now - t > pause) {
            let beacon = board.link.lock().unwrap().beacon(false).encode();
            let (on, port) = (board.listen_on, board.config().port);
            let sent = everywhere(on, port).into_iter().filter(|a| board.net.send(&beacon, *a)).count();
            // Before the socket is open nothing goes out; then try again at once.
            if sent > 0 {
                last_look = Some(now);
            }
        }
    }
    board.net.send_bye(board);
}

#[cfg(test)]
mod tests {
    use super::*;
    use shackpatch::engine::receiver;

    #[test]
    fn a_cord_gets_only_its_own_line_and_only_from_the_other_pc() {
        let net = Net::default();
        let peer = SocketAddr::from(([10, 0, 0, 1], 1));
        let patch = Patch { from: Source::Line("Mic".into()), to: super::super::config::Dest::Silent };
        let flow = Arc::new(Flow::default());
        let intake = receiver(48_000, 40.0, flow.playout.clone()).0;
        net.add_feed(Feed { patch: patch.clone(), intake, flow: flow.clone() });
        let lines = vec![(5, "Mic".into(), Arc::default()), (6, "Radio".into(), Arc::default())];
        *net.routes.lock().unwrap() = Routes { from: Some(peer), lines };

        let (mut feeds, mut routes) = (vec![], Routes::default());
        {
            // Somebody is busy: come back later instead of waiting.
            let _busy = net.routes.lock().unwrap();
            net.catch_up(&mut feeds, &mut routes);
            assert!(feeds.is_empty());
        }
        net.catch_up(&mut feeds, &mut routes);
        let mut send = |stream, from| {
            let mut z = shackpatch::packetizer::Packetizer::new(stream, 480, 0.0);
            (0..480).for_each(|_| z.push(0.5, |p| on_audio(&mut feeds, &routes, *p, from, 0)));
            flow.received.load(Relaxed)
        };
        assert_eq!(send(5, SocketAddr::from(([10, 0, 0, 9], 1))), 0);
        assert_eq!(send(6, peer), 0);
        assert_eq!(send(5, peer), 1);
        net.remove_feed(&patch);
        net.catch_up(&mut feeds, &mut routes);
        assert!(feeds.is_empty());
    }
}
