//! The one UDP socket that carries audio, control messages and discovery.

use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::atomic::Ordering::{Acquire, Relaxed, Release};
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, AtomicUsize};
use std::sync::{Arc, Mutex, RwLock, mpsc};
use std::time::Duration;

use shackpatch::control::{Goodbye, Message, SOUND};
use shackpatch::engine::Intake;
use shackpatch::link::{Event, Status};
use shackpatch::packet::{MAX_PACKET, Packet};
use shackpatch::secure::{OVERHEAD, Session, open};
use shackpatch::wire::{self, Datagram, Kind};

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

/// What may come in, and which incoming stream is which line.
#[derive(Clone, Default)]
struct Routes {
    sessions: Vec<Arc<Session>>,
    /// Id of the member on the board.
    from: Option<String>,
    lines: Vec<(u32, String, Arc<Peak>)>,
}

/// The receive thread must never wait for another thread: one that holds a lock may itself be
/// waiting for a processor, and the sound would stop for that long. So it keeps its own copies,
/// and picks up news only when nobody is busy with it.
#[derive(Default)]
pub struct Net {
    /// Shared and not cloned: programs that this one starts would inherit a clone, and an update
    /// could then never open the port again.
    socket: RwLock<Option<Arc<UdpSocket>>>,
    /// Where audio goes, and how it is protected on the way. None while not linked.
    target: RwLock<Option<(Arc<Session>, SocketAddr)>>,
    /// For the receive thread, which owns the feeds.
    changes: Mutex<Vec<Change>>,
    routes: Mutex<Routes>,
    /// Set when there is something new in `changes` or `routes`.
    news: AtomicBool,
    /// The port to listen on; 0 until known.
    pub port: AtomicU16,
    /// How loud each incoming line is, by label, also when no cord takes it anywhere.
    pub line_peaks: Mutex<BTreeMap<String, Arc<Peak>>>,
    /// Datagrams dropped because they were forged, repeated or not for us.
    pub refused: AtomicU64,
}

impl Net {
    /// Sends one audio packet to the other PC. False if it could not be sent.
    pub fn send_audio(&self, p: &Packet) -> bool {
        let (mut plain, mut sealed) = ([SOUND; 1 + MAX_PACKET], [0; 1 + MAX_PACKET + OVERHEAD]);
        let n = p.encode((&mut plain[1..]).try_into().expect("the size of a packet"));
        let target = self.target.read().unwrap();
        let Some((session, to)) = target.as_ref() else { return false };
        session.seal(&plain[..1 + n], &mut sealed).is_some_and(|n| self.send(&sealed[..n], *to))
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

    /// Tells the receive thread which sessions there are, and which lines the other PC sends now.
    pub fn publish_routes(&self, board: &Board) {
        let (sessions, from, lines) = {
            let link = board.link.lock().unwrap();
            let lines: Vec<_> = link.last_lines().iter().map(|l| (l.stream, l.label.clone())).collect();
            (link.sessions(), link.other().cloned(), lines)
        };
        let mut routes = self.routes.lock().unwrap();
        let same = routes.from == from
            && routes.sessions.iter().map(Arc::as_ptr).eq(sessions.iter().map(Arc::as_ptr))
            && routes.lines.iter().map(|(s, l, _)| (*s, l)).eq(lines.iter().map(|(s, l)| (*s, l)));
        if !same {
            let mut peaks = self.line_peaks.lock().unwrap();
            let lines = lines.into_iter().map(|(s, l)| {
                let peak = peaks.entry(l.clone()).or_default().clone();
                (s, l, peak)
            });
            *routes = Routes { sessions, from, lines: lines.collect() };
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

    pub fn send_all(&self, out: Vec<(SocketAddr, Vec<u8>)>) {
        for (to, bytes) in out {
            self.send(&bytes, to);
        }
    }

    /// Leaves the port to whoever wants it next.
    pub fn close(&self) {
        *self.socket.write().unwrap() = None;
    }

    pub fn send_byes(&self, board: &Board, why: Goodbye) {
        let byes = board.link.lock().unwrap().byes(why);
        self.send_all(byes);
    }
}

fn listen(on: IpAddr, port: u16) -> std::io::Result<UdpSocket> {
    let s = UdpSocket::bind((on, port))?;
    s.set_broadcast(true)?;
    s.set_read_timeout(Some(Duration::from_millis(100)))?;
    Ok(s)
}

/// For the thread that handles everything except sound.
enum Post {
    /// Came through a session, so it is from a member.
    Sealed(Arc<Session>, Message),
    /// Anybody may have sent this.
    Open(Vec<u8>),
}

/// How much may wait to be handled. Strangers get only a part of it, so that a flood of theirs
/// cannot crowd out the members or fill the memory.
const MAX_POST: usize = 256;
const MAX_OPEN_POST: usize = 64;

/// Keeps the socket open on the chosen port and handles everything that arrives.
pub fn receive(board: &Arc<Board>) {
    use_audio_priority();
    let mut current: Option<(Arc<UdpSocket>, IpAddr, u16)> = None;
    let (mut buf, mut plain) = (vec![0u8; 65_536], vec![0u8; 65_536]);
    let mut stalls = Stalls::new("receive (time per packet)");
    let (mut feeds, mut routes) = (vec![], Routes::default());
    // Control messages change things that other threads look at, so another thread handles them.
    let (control, messages) = mpsc::sync_channel::<(Post, SocketAddr, u64)>(MAX_POST);
    let strangers = Arc::new(AtomicUsize::new(0));
    let (b, waiting) = (board.clone(), strangers.clone());
    let handler = std::thread::spawn(move || {
        for (m, from, now) in messages {
            match m {
                Post::Sealed(session, m) => on_member(&b, &session, m, from, now),
                Post::Open(bytes) => {
                    waiting.fetch_sub(1, Relaxed);
                    on_stranger(&b, &bytes, from, now);
                }
            }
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
            let error = match listen(on, port).map(Arc::new) {
                Ok(s) => {
                    *board.net.socket.write().unwrap() = Some(s.clone());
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
        let refuse = || board.net.refused.fetch_add(1, Relaxed);
        match wire::read(&buf[..n]) {
            Datagram::Message(Kind::Sealed, _) => {
                board.net.catch_up(&mut feeds, &mut routes);
                if let Some((session, n)) = open(&routes.sessions, &buf[..n], &mut plain) {
                    if let Some(sound) = plain[..n].strip_prefix(&[SOUND]) {
                        if let Ok(p) = Packet::decode(sound) {
                            on_audio(&mut feeds, &routes, p, &session.member, now);
                        }
                    } else if let Some(m) = Message::decode(&plain[..n]) {
                        // Full: the next one comes in half a second.
                        let _ = control.try_send((Post::Sealed(session.clone(), m), from, now));
                    }
                } else {
                    refuse();
                }
            }
            Datagram::Foreign => {
                refuse();
            }
            _ if strangers.load(Relaxed) < MAX_OPEN_POST => {
                strangers.fetch_add(1, Relaxed);
                if control.try_send((Post::Open(buf[..n].to_vec()), from, now)).is_err() {
                    strangers.fetch_sub(1, Relaxed);
                }
            }
            _ => {}
        }
        stalls.beat(0);
    }
    drop(control);
    let _ = handler.join();
}

fn on_audio(feeds: &mut [Feed], routes: &Routes, p: Packet, from: &str, now: u64) {
    if routes.from.as_deref() != Some(from) {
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

fn on_member(board: &Board, session: &Arc<Session>, m: Message, from: SocketAddr, now: u64) {
    then(board, now, |board| board.link.lock().unwrap().on_message(session, m, from, now));
}

/// Beacons, the start of a session, and joining with a code.
fn on_stranger(board: &Board, bytes: &[u8], from: SocketAddr, now: u64) {
    match wire::read(bytes) {
        Datagram::Beacon(b, age) => {
            let answer = board.link.lock().unwrap().on_beacon(b, age, from, now);
            if answer {
                let beacon = board.beacon(true);
                board.net.send(&beacon, from);
            }
        }
        Datagram::Message(kind @ (Kind::Start | Kind::Answer), body) => {
            then(board, now, |board| board.link.lock().unwrap().on_greeting(kind, body, from, now));
        }
        Datagram::Message(kind, body) => {
            if let Some(answer) = board.on_pairing(kind, body, from, now) {
                board.net.send(&answer, from);
            }
        }
        Datagram::Foreign => {}
    }
}

/// Lets the link handle something, and does what follows from it.
fn then(board: &Board, now: u64, f: impl FnOnce(&Board) -> Vec<Event>) {
    let before = board.link.lock().unwrap().status(now);
    let events = f(board);
    // First, so that the receiving thread knows a session before the other side uses it.
    board.net.publish_routes(board);
    for e in events {
        match e {
            Event::Send(to, bytes) => {
                board.net.send(&bytes, to);
            }
            Event::Changed => board.remember_station(),
            Event::LinesPulled(labels) => board.lines_pulled(&labels),
            Event::Gone => board.other_gone(),
            Event::MemberLeft(name) => board.tell(format!("{name} left the station.")),
            Event::NewKey(name) => board.key_replaced_by(name),
        }
    }
    board.learn_lines();
    if before != board.link.lock().unwrap().status(now) {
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

/// Tells the members twice a second how things are, greets those that are not linked, and looks
/// for PCs now and then.
pub fn announce(board: &Arc<Board>) {
    const HELLO_NS: u64 = 500_000_000;
    let mut last_hello = 0;
    let mut last_look: Option<(u64, bool)> = None;
    let mut last_lines = vec![];
    while !board.stopping() {
        std::thread::sleep(Duration::from_millis(50));
        let now = now_ns();
        let (lines, resting) = board.offered();
        let (out, target, linked) = {
            let mut link = board.link.lock().unwrap();
            let mut out = link.tick(now);
            if link.hurry || now - last_hello > HELLO_NS || lines != last_lines {
                out.extend(link.hellos(&lines, &resting, now));
                last_hello = now;
                last_lines = lines;
            }
            (out, link.target(now), link.status(now) == Status::Linked)
        };
        board.net.publish_routes(board);
        // Only when it changes, because the audio threads read it.
        let same = |a: &(Arc<Session>, SocketAddr), b: &(Arc<Session>, SocketAddr)| Arc::ptr_eq(&a.0, &b.0) && a.1 == b.1;
        let changed = match (&*board.net.target.read().unwrap(), &target) {
            (Some(a), Some(b)) => !same(a, b),
            (a, b) => a.is_some() != b.is_some(),
        };
        if changed {
            *board.net.target.write().unwrap() = target;
        }
        board.net.send_all(out);
        board.pairing_step(now);

        // Somebody is standing at the other PC, waiting for this one to show up there.
        let pairing = board.pairing_now();
        let pause = if pairing { 1 } else if linked { 10 } else { 2 } * 1_000_000_000;
        if last_look.is_none_or(|(t, p)| now - t > pause || p != pairing) {
            let beacon = board.beacon(false);
            let (on, port) = (board.listen_on, board.config().port);
            let extra = *board.look_at.lock().unwrap();
            let all = everywhere(on, port).into_iter().chain(extra);
            let sent = all.filter(|a| board.net.send(&beacon, *a)).count();
            // Before the socket is open nothing goes out; then try again at once.
            if sent > 0 {
                last_look = Some((now, pairing));
            }
        }
    }
    board.net.send_byes(board, Goodbye::Closing);
}

#[cfg(test)]
mod tests {
    use super::*;
    use shackpatch::engine::receiver;

    #[test]
    fn a_cord_gets_only_its_own_line_and_only_from_the_pc_on_the_board() {
        let net = Net::default();
        let peer = "id1";
        let patch = Patch { from: Source::Line("Mic".into()), to: super::super::config::Dest::Silent };
        let flow = Arc::new(Flow::default());
        let intake = receiver(48_000, 40.0, flow.playout.clone()).0;
        net.add_feed(Feed { patch: patch.clone(), intake, flow: flow.clone() });
        let lines = vec![(5, "Mic".into(), Arc::default()), (6, "Radio".into(), Arc::default())];
        *net.routes.lock().unwrap() = Routes { sessions: vec![], from: Some(peer.into()), lines };

        let (mut feeds, mut routes) = (vec![], Routes::default());
        {
            // Somebody is busy: come back later instead of waiting.
            let _busy = net.routes.lock().unwrap();
            net.catch_up(&mut feeds, &mut routes);
            assert!(feeds.is_empty());
        }
        net.catch_up(&mut feeds, &mut routes);
        let mut send = |stream, from: &str| {
            let mut z = shackpatch::packetizer::Packetizer::new(stream, 480, 0.0);
            (0..480).for_each(|_| z.push(0.5, |p| on_audio(&mut feeds, &routes, *p, from, 0)));
            flow.received.load(Relaxed)
        };
        assert_eq!(send(5, "id9"), 0);
        assert_eq!(send(6, peer), 0);
        assert_eq!(send(5, peer), 1);
        net.remove_feed(&patch);
        net.catch_up(&mut feeds, &mut routes);
        assert!(feeds.is_empty());
    }
}
