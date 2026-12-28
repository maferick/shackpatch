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
use shackpatch::link::{Event, MAX_PCS};
use shackpatch::packet::{MAX_PACKET, Packet};
use shackpatch::secure::{OVERHEAD, Session, open};
use shackpatch::wire::{self, Datagram, Kind};

use super::board::Board;
use super::config::{DEFAULT_PORT, Patch, Source, random};
use super::patching::{Flow, Peak};
use super::stalls::Stalls;
use super::{fault, now_ns, use_audio_priority};

/// A local destination that wants the audio of one incoming line.
pub struct Feed {
    pub patch: Patch,
    pub intake: Intake,
    pub flow: Arc<Flow>,
}

enum Change {
    Add(Box<Feed>),
    Remove(Patch),
}

/// What may come in, and which incoming stream is which line.
#[derive(Clone, Default)]
struct Routes {
    sessions: Vec<Arc<Session>>,
    /// Ids of the PCs that are on the list. Others with the key may have a session too, for a moment.
    members: Vec<String>,
    lines: Vec<Route>,
}

#[derive(Clone)]
struct Route {
    /// Id of the PC that sends it.
    pc: String,
    stream: u32,
    label: String,
    peak: Arc<Peak>,
}

/// Where sound for one PC goes, and how it is protected on the way.
type Target = (Arc<Session>, SocketAddr);

/// The receive thread must never wait for another thread: one that holds a lock may itself be
/// waiting for a processor, and the sound would stop for that long. So it keeps its own copies,
/// and picks up news only when nobody is busy with it.
#[derive(Default)]
pub struct Net {
    /// Shared and not cloned: programs that this one starts would inherit a clone, and an update
    /// could then never open the port again.
    socket: RwLock<Option<Arc<UdpSocket>>>,
    /// The linked PCs, by id.
    targets: RwLock<BTreeMap<String, Target>>,
    /// For the receive thread, which owns the feeds.
    changes: Mutex<Vec<Change>>,
    routes: Mutex<Routes>,
    /// Set when there is something new in `changes` or `routes`.
    news: AtomicBool,
    /// The port to listen on; 0 until known.
    pub port: AtomicU16,
    /// How loud each incoming line is, by PC and label, also when no cord takes it anywhere.
    pub line_peaks: Mutex<BTreeMap<(String, String), Arc<Peak>>>,
    /// Datagrams dropped because they were forged, repeated or not for us.
    pub refused: AtomicU64,
    /// For tests: how many of ten thousand datagrams to lose on purpose, and how many that were.
    lose: u64,
    pub lost: AtomicU64,
}

impl Net {
    pub fn losing(percent: f64) -> Net {
        Net { lose: (percent.clamp(0.0, 100.0) * 100.0) as u64, ..Net::default() }
    }

    /// Sends one audio packet to another PC. False if it could not be sent.
    pub fn send_audio(&self, pc: &str, p: &Packet) -> bool {
        let (mut plain, mut sealed) = ([SOUND; 1 + MAX_PACKET], [0; 1 + MAX_PACKET + OVERHEAD]);
        let n = p.encode((&mut plain[1..]).try_into().expect("the size of a packet"));
        let targets = self.targets.read().unwrap();
        let Some((session, to)) = targets.get(pc) else { return false };
        session.seal(&plain[..1 + n], &mut sealed).is_some_and(|n| self.send(&sealed[..n], *to))
    }

    pub fn add_feed(&self, f: Feed) {
        self.tell(Change::Add(Box::new(f)));
    }

    pub fn remove_feed(&self, p: &Patch) {
        self.tell(Change::Remove(p.clone()));
    }

    fn tell(&self, c: Change) {
        self.changes.lock().unwrap().push(c);
        self.news.store(true, Release);
    }

    /// Tells the receive thread which sessions there are, and which lines arrive now.
    pub fn publish_routes(&self, board: &Board) {
        let (sessions, members, lines) = {
            let link = board.link.lock().unwrap();
            let lines: Vec<_> = link.open_lines(now_ns()).map(|(pc, l)| (pc.clone(), l.stream, l.label.clone())).collect();
            (link.sessions(), link.members().into_iter().map(|m| m.id).collect::<Vec<_>>(), lines)
        };
        let mut routes = self.routes.lock().unwrap();
        let same = routes.sessions.iter().map(Arc::as_ptr).eq(sessions.iter().map(Arc::as_ptr))
            && routes.members == members
            && routes.lines.iter().map(|r| (&r.pc, r.stream, &r.label)).eq(lines.iter().map(|(p, s, l)| (p, *s, l)));
        if !same {
            let mut peaks = self.line_peaks.lock().unwrap();
            let lines = lines.into_iter().map(|(pc, stream, label)| {
                let peak = peaks.entry((pc.clone(), label.clone())).or_default().clone();
                Route { pc, stream, label, peak }
            });
            let lines: Vec<_> = lines.collect();
            peaks.retain(|(pc, label), _| lines.iter().any(|r| r.pc == *pc && r.label == *label));
            *routes = Routes { sessions, members, lines };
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
                Change::Add(f) => feeds.push(*f),
                Change::Remove(p) => feeds.retain(|f| f.patch != p),
            }
        }
        routes.clone_from(&new);
    }

    fn send(&self, bytes: &[u8], to: SocketAddr) -> bool {
        if fault::down() {
            // To the others, this PC is off.
            return false;
        }
        if self.lose > 0 && random() % 10_000 < self.lose {
            self.lost.fetch_add(1, Relaxed);
            return true;
        }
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
    if let Err(e) = keep_waiting_packets(&s) {
        eprintln!("cannot enlarge the network buffer: {e}");
    }
    Ok(s)
}

/// Windows keeps 64 KB of packets that nobody has read yet, and drops the rest. With a few PCs that
/// send several lines, or one that sends far too much, a busy moment of this PC would fill that.
fn keep_waiting_packets(s: &UdpSocket) -> windows::core::Result<()> {
    use windows::Win32::Networking::WinSock::{SO_RCVBUF, SOCKET, SOL_SOCKET, WSAGetLastError, setsockopt};
    let socket = SOCKET(std::os::windows::io::AsRawSocket::as_raw_socket(s) as usize);
    // SAFETY: the socket is open for as long as the borrow lasts.
    match unsafe { setsockopt(socket, SOL_SOCKET, SO_RCVBUF, Some(&WAITING_BYTES.to_ne_bytes())) } {
        0 => Ok(()),
        // SAFETY: only reads the last error of this thread.
        _ => Err(windows::core::HRESULT::from_win32(unsafe { WSAGetLastError() }.0 as u32).into()),
    }
}

/// A second of what five PCs can send with two lines each, all of it twice.
const WAITING_BYTES: i32 = 1 << 21;

/// For the thread that handles everything except sound.
enum Post {
    /// Came through a session, so it is from a member. With the number of its messages that wait.
    Sealed(Arc<Session>, Message, Arc<AtomicUsize>),
    /// Anybody may have sent this.
    Open(Vec<u8>),
}

/// How much may wait to be handled. Strangers together and each member get only a part of it, so
/// that a flood from one cannot crowd out the others or fill the memory. Whoever has the key but is
/// not on the list counts as a stranger, because it can take any number of names.
const MAX_POST: usize = 256;
const MAX_OPEN_POST: usize = 64;
const MAX_MEMBER_POST: usize = 32;
/// After so many errors in a row a socket is no good any more.
const MAX_ERRORS: u32 = 20;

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
    let mut members: BTreeMap<String, Arc<AtomicUsize>> = BTreeMap::new();
    let (b, waiting) = (board.clone(), strangers.clone());
    let handler = std::thread::spawn(move || {
        for (m, from, now) in messages {
            fault::here("network");
            match m {
                Post::Sealed(session, m, waiting) => {
                    waiting.fetch_sub(1, Relaxed);
                    on_member(&b, &session, m, from, now);
                }
                Post::Open(bytes) => {
                    waiting.fetch_sub(1, Relaxed);
                    on_stranger(&b, &bytes, from, now);
                }
            }
        }
    });
    let mut errors = 0;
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
        let (n, from) = match socket.recv_from(&mut buf) {
            Ok(r) => r,
            // Nothing came, or an earlier packet found nobody.
            Err(e) if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock | ErrorKind::ConnectionReset) => {
                errors = 0;
                continue;
            }
            Err(e) => {
                errors += 1;
                if errors == MAX_ERRORS {
                    eprintln!("opening the port again: {e}");
                    (current, errors) = (None, 0);
                }
                std::thread::sleep(Duration::from_millis(50));
                continue;
            }
        };
        errors = 0;
        let now = now_ns();
        stalls.start();
        let refuse = || board.net.refused.fetch_add(1, Relaxed);
        match wire::read(&buf[..n]) {
            Datagram::Message(Kind::Sealed, _) => {
                board.net.catch_up(&mut feeds, &mut routes);
                if let Some((session, n)) = open(&routes.sessions, &buf[..n], &mut plain, now) {
                    if let Some(sound) = plain[..n].strip_prefix(&[SOUND]) {
                        if let Ok(p) = Packet::decode(sound) {
                            on_audio(&mut feeds, &routes, p, &session.member, now);
                        }
                    } else {
                        let (waiting, most) = share(&mut members, &routes.members, &session.member, &strangers);
                        // Full: the next one comes in half a second.
                        if waiting.load(Relaxed) < most
                            && let Some(m) = Message::decode(&plain[..n])
                        {
                            waiting.fetch_add(1, Relaxed);
                            let post = Post::Sealed(session.clone(), m, waiting.clone());
                            if control.try_send((post, from, now)).is_err() {
                                waiting.fetch_sub(1, Relaxed);
                            }
                        }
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

/// Counts what waits from this PC, and how much of that there may be.
fn share<'a>(
    counts: &'a mut BTreeMap<String, Arc<AtomicUsize>>,
    members: &[String],
    from: &str,
    strangers: &'a Arc<AtomicUsize>,
) -> (&'a Arc<AtomicUsize>, usize) {
    if !members.iter().any(|m| m == from) {
        return (strangers, MAX_OPEN_POST);
    }
    if !counts.contains_key(from) {
        // Only here can there be one too many.
        counts.retain(|id, _| members.contains(id));
        counts.insert(from.into(), Arc::default());
    }
    (&counts[from], MAX_MEMBER_POST)
}

fn on_audio(feeds: &mut [Feed], routes: &Routes, p: Packet, from: &str, now: u64) {
    let Some(route) = routes.lines.iter().find(|r| r.stream == p.stream_id && r.pc == from) else { return };
    route.peak.note(p.peak());
    for f in feeds {
        if matches!(&f.patch.from, Source::Line(pc, l) if *pc == route.pc && *l == route.label) {
            f.flow.peak.note(p.peak());
            f.intake.on_packet(p, now);
            f.flow.received.store(f.intake.totals()[0], Relaxed);
            f.flow.lost.store(f.intake.lost_for_good(), Relaxed);
            f.flow.rescued.store(f.intake.rescued, Relaxed);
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
    let statuses = |board: &Board| {
        let link = board.link.lock().unwrap();
        link.members().iter().map(|m| (link.status_of(&m.id, now), m.id.clone())).collect::<Vec<_>>()
    };
    let before = statuses(board);
    let events = f(board);
    // First, so that the receiving thread knows a session before the other side uses it.
    board.net.publish_routes(board);
    for e in events {
        match e {
            Event::Send(to, bytes) => {
                board.net.send(&bytes, to);
            }
            Event::Changed => board.remember_station(),
            Event::Boards(boards) => board.hear_boards(&boards),
            Event::LinesPulled(pc, labels) => board.lines_pulled(&pc, &labels),
            Event::Gone(pc) => board.pc_gone(&pc),
            Event::Full(name) => board.tell(format!("{name} cannot join: a station can have {MAX_PCS} PCs, and this one has them all.")),
            Event::MemberLeft(name) => board.tell(format!("{name} left the station.")),
            Event::NewKey(name) => board.key_replaced_by(Some(name)),
        }
    }
    board.learn_lines();
    if before != statuses(board) {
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
    let mut last_told = Default::default();
    while !board.stopping() {
        std::thread::sleep(Duration::from_millis(50));
        let now = now_ns();
        let told = (board.offered(), board.config().shared.clone());
        let (out, targets, linked, silent) = {
            let mut link = board.link.lock().unwrap();
            let mut out = link.tick(now);
            if link.hurry || now - last_hello > HELLO_NS || told != last_told {
                out.extend(link.hellos(&told.0, &told.1, now));
                last_hello = now;
                last_told = told;
            }
            let targets = link.targets(now);
            let linked = !targets.is_empty() && targets.len() == link.members().len();
            (out, targets, linked, link.silent(now))
        };
        for e in silent {
            if let Event::Gone(pc) = e {
                board.pc_gone(&pc);
            }
        }
        board.net.publish_routes(board);
        // Only when it changes, because the audio threads read it.
        let same = |(a, b): ((&String, &Target), (&String, &Target))| a.0 == b.0 && Arc::ptr_eq(&a.1.0, &b.1.0) && a.1.1 == b.1.1;
        let changed = {
            let old = board.net.targets.read().unwrap();
            old.len() != targets.len() || !old.iter().zip(&targets).all(same)
        };
        if changed {
            *board.net.targets.write().unwrap() = targets;
        }
        board.net.send_all(out);
        board.pairing_step(now);

        // Somebody is standing at another PC, waiting for this one to show up there.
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
    fn packets_wait_while_this_pc_is_busy() {
        let here = listen(Ipv4Addr::LOCALHOST.into(), 0).unwrap();
        let there = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        for _ in 0..500 {
            there.send_to(&[0; 1000], here.local_addr().unwrap()).unwrap();
        }
        let mut buf = [0; 1500];
        let waiting = (0..500).filter(|_| here.recv_from(&mut buf).is_ok()).count();
        assert_eq!(waiting, 500);
    }

    #[test]
    fn invented_names_share_one_limit_and_fill_no_memory() {
        let strangers = Arc::new(AtomicUsize::new(0));
        let mut counts = BTreeMap::new();
        let members: Vec<String> = (1..MAX_PCS).map(|i| format!("m{i}")).collect();
        let mut taken = 0;
        for from in (0..10_000).map(|i| format!("x{i}")).chain(members.iter().cloned().cycle().take(1000)) {
            let (waiting, most) = share(&mut counts, &members, &from, &strangers);
            if waiting.load(Relaxed) < most {
                waiting.fetch_add(1, Relaxed);
                taken += 1;
            }
        }
        // Everybody at their limit still leaves room.
        assert_eq!(taken, MAX_OPEN_POST + (MAX_PCS - 1) * MAX_MEMBER_POST);
        assert!(taken < MAX_POST);
        assert_eq!(counts.len(), MAX_PCS - 1);
        // Members that went make room for new ones.
        share(&mut counts, &["new".into()], "new", &strangers);
        assert_eq!(counts.into_keys().collect::<Vec<_>>(), ["new"]);
    }

    #[test]
    fn a_cord_gets_only_its_own_line_and_only_from_its_own_pc() {
        let net = Net::default();
        let peer = "id1";
        let patch = Patch { from: Source::Line(peer.into(), "Mic".into()), to: super::super::config::Dest::Silent };
        let flow = Arc::new(Flow::default());
        let intake = receiver(48_000, 40.0, flow.playout.clone()).0;
        net.add_feed(Feed { patch: patch.clone(), intake, flow: flow.clone() });
        let route = |pc: &str, stream, label: &str| Route { pc: pc.into(), stream, label: label.into(), peak: Arc::default() };
        // Another PC may use the same number and the same name.
        let lines = vec![route("id2", 5, "Mic"), route(peer, 5, "Mic"), route(peer, 6, "Radio"), route("id2", 7, "Mic")];
        *net.routes.lock().unwrap() = Routes { lines, ..Routes::default() };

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
        assert_eq!((send(5, "id9"), send(5, "id2"), send(7, "id2")), (0, 0, 0));
        assert_eq!(send(6, peer), 0);
        assert_eq!(send(5, peer), 1);
        net.remove_feed(&patch);
        net.catch_up(&mut feeds, &mut routes);
        assert!(feeds.is_empty());
    }
}
