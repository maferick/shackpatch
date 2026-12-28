//! Plays somebody on the network who does not have the station key, against running copies of
//! ShackPatch on this PC. Nothing it does may link, make a line appear or let sound through; the
//! copies' own reports (`report` in a test script) show whether that is so.
//!
//! ```text
//! outsider relay <port> <a> <tape> <seconds> [spoil]   stand between two PCs: whoever sends to
//!                          <port> reaches <a> and the other way round. Records everything. With
//!                          "spoil", every 5th datagram gets a changed bit and each goes out twice.
//!                          With "late", sound for <a> is held back for 6 seconds
//! outsider replay <tape> <a> <b>    play a recording again, to both
//! outsider forge <tape> <a>         invented messages of every kind, with ids and session numbers
//!                                   taken from the recording
//! outsider guess <a> <code>...      try these codes one after the other
//! outsider flood <a> <code> <seconds> <per second>    join with the right code, and then send that
//!                                   many messages and packets, as a member gone wild would
//! outsider wild <a> <code>          join with the right code, and then break every rule: hundreds of
//!                                   invented names, one far too long, and boards from the far future
//!                                   (one is called "Quiet", to go with a board that <a> keeps to itself)
//! ```
//!
//! Only addresses on this PC are accepted.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::net::{SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

use shackpatch::control::{Line, Message, SOUND};
use shackpatch::link::{Event, Link, seal};
use shackpatch::packetizer::Packetizer;
use shackpatch::pairing::{Join, Refusal, SavedMember, Welcome};
use shackpatch::packet::MAX_PACKET;
use shackpatch::secure::{OVERHEAD, StationKey};
use shackpatch::shared::{Shared, Standing};
use shackpatch::wire::{self, Age, Beacon, Datagram, HEAD, Kind};

type Tape = Vec<(bool, Vec<u8>)>;

fn here(s: &str) -> SocketAddr {
    let a: SocketAddr = s.parse().expect("an address like 127.0.0.1:47000");
    assert!(a.ip().is_loopback(), "this tool only works on this PC");
    a
}

fn socket(port: u16) -> UdpSocket {
    let s = UdpSocket::bind(("127.0.0.1", port)).expect("a free port");
    s.set_read_timeout(Some(Duration::from_millis(5))).unwrap();
    s
}

/// Errors on Windows also mean that an earlier datagram found nobody.
fn receive(s: &UdpSocket) -> Option<(Vec<u8>, SocketAddr)> {
    let mut buf = vec![0; 65_536];
    let (n, from) = s.recv_from(&mut buf).ok()?;
    buf.truncate(n);
    Some((buf, from))
}

fn load(path: &str) -> Tape {
    let (bytes, mut tape) = (std::fs::read(path).expect("a tape"), vec![]);
    let mut rest = &bytes[..];
    while let [to_a, a, b, more @ ..] = rest {
        // The end is missing while it is still being recorded.
        let Some((d, next)) = more.split_at_checked(u16::from_le_bytes([*a, *b]) as usize) else { break };
        tape.push((*to_a == 1, d.to_vec()));
        rest = next;
    }
    tape
}

fn count(tape: &Tape) -> String {
    let n = |f: fn(&Datagram) -> bool| tape.iter().filter(|(_, d)| f(&wire::read(d))).count();
    format!(
        "{} sealed, {} session starts and answers, {} beacons, {} about joining",
        n(|d| matches!(d, Datagram::Message(Kind::Sealed, _))),
        n(|d| matches!(d, Datagram::Message(Kind::Start | Kind::Answer, _))),
        n(|d| matches!(d, Datagram::Beacon(..))),
        n(|d| matches!(d, Datagram::Message(Kind::PairAsk | Kind::PairAnswer | Kind::PairProve | Kind::PairWelcome, _))),
    )
}

/// Larger than any message here, and smaller than 10 ms of sound.
const SOUND_SIZE: usize = 900;

fn relay(port: u16, a: SocketAddr, path: &str, seconds: u64, spoil: bool, late: bool) {
    let (front, back) = (socket(port), socket(port + 1));
    front.set_nonblocking(true).unwrap();
    back.set_nonblocking(true).unwrap();
    let mut file = BufWriter::new(File::create(path).expect("a place for the tape"));
    let (mut b, mut n) = (None, 0u64);
    let mut held = std::collections::VecDeque::new();
    let start = Instant::now();
    let mut pass = |to_a: bool, d: Vec<u8>, out: &UdpSocket, to: SocketAddr| {
        n += 1;
        if spoil && n.is_multiple_of(5) {
            let mut bad = d.clone();
            let i = n as usize * 7 % bad.len();
            bad[i] ^= 1 << (n / 5 % 8);
            let _ = out.send_to(&bad, to);
        } else {
            for _ in 0..if spoil { 2 } else { 1 } {
                let _ = out.send_to(&d, to);
            }
        }
        file.write_all(&[to_a as u8]).unwrap();
        file.write_all(&(d.len() as u16).to_le_bytes()).unwrap();
        file.write_all(&d).unwrap();
    };
    while start.elapsed().as_secs() < seconds {
        let (from_b, from_a) = (receive(&front), receive(&back));
        if from_b.is_none() && from_a.is_none() {
            std::thread::sleep(Duration::from_millis(1));
        }
        // Other PCs look for each other on this port too. b is the one that came first.
        if let Some((d, from)) = from_b.filter(|(_, from)| *from != a && b.is_none_or(|b| b == *from)) {
            b = Some(from);
            if late && d.len() > SOUND_SIZE {
                held.push_back((Instant::now(), d));
            } else {
                pass(true, d, &back, a);
            }
        }
        while held.front().is_some_and(|(at, _)| at.elapsed() > Duration::from_secs(6)) {
            pass(true, held.pop_front().unwrap().1, &back, a);
        }
        if let (Some((d, _)), Some(b)) = (from_a, b) {
            pass(false, d, &front, b);
        }
    }
    file.flush().unwrap();
    println!("relayed and recorded: {}", count(&load(path)));
}

/// Sends, a little apart so that nothing is lost in a full buffer, and counts the answers.
fn send(s: &UdpSocket, to: SocketAddr, all: impl IntoIterator<Item = Vec<u8>>, answers: &mut Vec<Vec<u8>>) -> usize {
    let mut n = 0;
    for d in all {
        s.send_to(&d, to).unwrap();
        n += 1;
        if n % 10 == 0 {
            answers.extend(receive(s).map(|r| r.0));
        }
    }
    answers.extend(std::iter::from_fn(|| receive(s)).map(|r| r.0));
    n
}

fn replay(tape: Tape, a: SocketAddr, b: SocketAddr) {
    println!("on the tape: {}", count(&tape));
    let s = socket(0);
    for (name, to, side) in [("a", a, true), ("b", b, false)] {
        let mut answers = vec![];
        let n = send(&s, to, tape.iter().filter(|(to_a, _)| *to_a == side).map(|t| t.1.clone()), &mut answers);
        let answers: Tape = answers.into_iter().map(|d| (true, d)).collect();
        println!("replayed {n} to {name}; answers: {}", count(&answers));
    }
}

fn loud(stream: u32) -> Vec<u8> {
    let (mut z, mut out) = (Packetizer::new(stream, 480, 0.0), vec![]);
    for i in 0..480 {
        z.push(if i / 24 % 2 == 0 { 0.99 } else { -0.99 }, |p| {
            let mut b = [0; MAX_PACKET];
            let n = p.encode(&mut b);
            out = b[..n].to_vec();
        });
    }
    out
}

/// A board that everybody should switch to, later than any other.
fn evil_boards() -> Shared {
    let mut boards = Shared::default();
    boards.set("66", "EVIL", Standing::InUse, 1 << 52);
    boards.pick_board("66", "outsider", 1 << 52);
    boards
}

fn forge(tape: Tape, a: SocketAddr) {
    let s = socket(0);
    let sealed: Vec<&Vec<u8>> = tape
        .iter()
        .filter(|(to_a, d)| *to_a && matches!(wire::read(d), Datagram::Message(Kind::Sealed, _)))
        .map(|t| &t.1)
        .collect();
    let beacon = |to_a: bool| {
        tape.iter().filter(|t| t.0 == to_a).find_map(|(_, d)| match wire::read(d) {
            Datagram::Beacon(b, _) => Some(b),
            _ => None,
        })
    };
    let (them, victim) = (beacon(true).expect("a beacon"), beacon(false).expect("a beacon"));
    let said = |what: &str, all: Vec<Vec<u8>>| {
        let mut answers = vec![];
        let n = send(&s, a, all, &mut answers);
        let kinds: Vec<_> = answers.iter().map(|d| match wire::read(d) {
            Datagram::Beacon(..) => "beacon".into(),
            Datagram::Message(k, _) => format!("{k:?}"),
            Datagram::Foreign => "?".into(),
        }).collect();
        println!("{what}: sent {n}, answers {kinds:?}");
    };
    let old = format!(r#"{{"type":"hello","id":"{0}","name":"{1}","hears":"{2}","lines":[{{"label":"Evil","stream":7}}]}}"#, them.id, them.name, victim.id);
    said("hello and sound of version 0.1", (0..50).flat_map(|_| [[b"SHKC\x01", old.as_bytes()].concat(), loud(7)]).collect());
    said("beacon with a member's id", vec![Beacon { name: "EVIL".into(), reply: false, adding: true, ..them.clone() }.encode()]);
    let last = sealed.last().expect("a sealed datagram");
    let with = |counter: u64, body: &[u8]| {
        let mut d = last[..HEAD + 4].to_vec();
        d.extend(counter.to_le_bytes());
        d.extend(body);
        d
    };
    let far = u64::MAX - 1000;
    said("sound in the session, not sealed", (0..200).map(|i| with(far + i, &[&[SOUND], &loud(7)[..]].concat())).collect());
    said("real sound under later counters", sealed.iter().rev().take(200).enumerate().map(|(i, d)| with(1_000_000 + i as u64, &d[HEAD + 12..])).collect());
    said("real sound, one bit changed, new counter", sealed.iter().rev().take(200).enumerate().map(|(i, d)| {
        let mut d = with(2_000_000 + i as u64, &d[HEAD + 12..]);
        let n = d.len();
        d[HEAD + 12 + i * 31 % (n - HEAD - 12)] ^= 4;
        d
    }).collect());

    // A complete member of another station that calls itself what the real one is called.
    let mut link = Link::new(them.id.clone(), them.name.clone());
    link.enter(StationKey::new_random(), vec![SavedMember { id: victim.id.clone(), name: String::new(), address: Some(a) }]);
    let greetings = (0..20).flat_map(|i| link.tick(i * 10_000_000_000)).map(|g| g.1).collect();
    said("session starts with another key", greetings);
    // And one that made a session with itself under its own key, and sends through that.
    let mut twin = Link::new(victim.id.clone(), String::new());
    twin.enter(link.key().unwrap().clone(), vec![]);
    let start = link.tick(1_000_000_000_000).remove(0).1;
    if let Some(Event::Send(_, answer)) = twin.on_greeting(Kind::Start, &start[HEAD..], a, 0).pop() {
        link.on_greeting(Kind::Answer, &answer[HEAD..], a, 0);
        let hello = Message::Hello { name: "EVIL".into(), hears: true, shows: true, lines: vec![Line { label: "Evil".into(), stream: 7, ..Line::default() }], resting: vec![], version: String::new(), boards: evil_boards() };
        let session = &link.sessions()[0];
        said("sealed with another key", (0..50).map(|_| {
            let mut d = seal(session, &hello).unwrap();
            d[HEAD..HEAD + 4].copy_from_slice(&last[HEAD..HEAD + 4]);
            d
        }).collect());
    }
    said("noise", (0..2000u32).map(|i| {
        let mut d = wire::head([Kind::Start, Kind::Answer, Kind::Sealed, Kind::PairAsk, Kind::PairProve, Kind::PairWelcome][i as usize % 6]).to_vec();
        d.extend((0..i % 300).map(|k| ((k * i) >> 3) as u8));
        d
    }).collect());
}

/// The id of the copy at this address.
fn id_of(s: &UdpSocket, a: SocketAddr) -> String {
    s.send_to(&Beacon { id: "outsider".into(), name: "OUTSIDER".into(), reply: false, adding: false }.encode(), a).unwrap();
    std::thread::sleep(Duration::from_millis(200));
    let id = std::iter::from_fn(|| receive(s)).find_map(|(d, _)| match wire::read(&d) {
        Datagram::Beacon(b, Age::Same) => Some(b.id),
        _ => None,
    });
    id.expect("an answer to our beacon")
}

fn join(s: &UdpSocket, a: SocketAddr, id: &str, code: &str) -> Result<Welcome, Refusal> {
    let start = Instant::now();
    let now = || start.elapsed().as_nanos() as u64;
    let mut j = Join::new(code, "outsider", "OUTSIDER", id, a, now());
    loop {
        if let Some(d) = j.tick(now())? {
            let _ = s.send_to(&d, a);
        }
        if let Some((d, _)) = receive(s)
            && let Datagram::Message(k, body) = wire::read(&d)
            && let Some(r) = j.on_message(k, body)
        {
            return r;
        }
    }
}

fn guess(a: SocketAddr, codes: &[String]) {
    let s = socket(0);
    let id = id_of(&s, a);
    for code in codes {
        let result = join(&s, a, &id, code);
        println!("code {code}: {}", result.map_or_else(|e| format!("{e:?}"), |w| format!("GOT THE KEY of {}", w.station)));
    }
}

/// A session with the copy at this address, under any name.
fn enter(s: &UdpSocket, a: SocketAddr, victim: &str, key: &StationKey, name: &str) -> Option<Link> {
    let mut link = Link::new(name.into(), "GONE WILD".into());
    let key = StationKey::from_bytes(key.bytes()).unwrap();
    link.enter(key, vec![SavedMember { id: victim.into(), name: String::new(), address: Some(a) }]);
    for (to, d) in link.tick(0) {
        s.send_to(&d, to).unwrap();
    }
    for _ in 0..40 {
        if let Some((d, from)) = receive(s)
            && let Datagram::Message(Kind::Answer, body) = wire::read(&d)
        {
            link.on_greeting(Kind::Answer, body, from, 0);
        }
        if !link.sessions().is_empty() {
            return Some(link);
        }
    }
    None
}

fn wild(a: SocketAddr, code: &str) {
    let s = socket(0);
    let id = id_of(&s, a);
    let key = join(&s, a, &id, code).map_err(|e| format!("{e:?}")).expect("the right code").key;
    println!("60000 characters as a name: {}", if enter(&s, a, &id, &key, &"x".repeat(60_000)).is_some() { "TAKEN" } else { "no answer" });
    let hello = |boards: Shared| Message::Hello { name: "GONE WILD".into(), hears: true, shows: true, lines: vec![], resting: vec![], version: "0.6.0".into(), boards };
    // As the member that it is: a time that nobody can top, and a board that others may have too.
    let link = enter(&s, a, &id, &key, "outsider").expect("a session");
    let last = (1 << 53) - 1;
    for (name, at) in [("FOREVER", last), ("Quiet", 1)] {
        let mut boards = Shared::default();
        boards.set("66", name, Standing::InUse, at);
        boards.pick_board("66", "outsider", at);
        for _ in 0..4 {
            s.send_to(&seal(&link.sessions()[0], &hello(boards.clone())).unwrap(), a).unwrap();
            std::thread::sleep(Duration::from_millis(800));
        }
        println!("published {name}");
    }
    let mut taken = 0;
    for i in 0..500 {
        if let Some(link) = enter(&s, a, &id, &key, &format!("wild{i}")) {
            taken += 1;
            (0..20).for_each(|_| drop(s.send_to(&seal(&link.sessions()[0], &hello(Shared::default())).unwrap(), a)));
        }
    }
    println!("sessions under 500 invented names: {taken}");
}

fn flood(a: SocketAddr, code: &str, seconds: u64, per_second: u64) {
    let s = socket(0);
    let id = id_of(&s, a);
    let key = join(&s, a, &id, code).map_err(|e| format!("{e:?}")).expect("the right code").key;
    let mut link = Link::new("outsider".into(), "GONE WILD".into());
    link.enter(key, vec![SavedMember { id: id.clone(), name: String::new(), address: Some(a) }]);
    for (to, d) in link.tick(0) {
        s.send_to(&d, to).unwrap();
    }
    while link.sessions().is_empty() {
        let (d, from) = receive(&s).expect("an answer");
        if let Datagram::Message(Kind::Answer, body) = wire::read(&d) {
            link.on_greeting(Kind::Answer, body, from, 0);
        }
    }
    let session = link.sessions()[0].clone();
    let lines = vec![Line { label: "Noise".into(), stream: 7, ..Line::default() }];
    let hello = Message::Hello { name: "GONE WILD".into(), hears: true, shows: true, lines, resting: vec![], version: "0.3.0".into(), boards: Shared::default() };
    let sound = [&[SOUND], &loud(7)[..]].concat();
    let (start, mut n) = (Instant::now(), 0);
    while start.elapsed().as_secs() < seconds {
        let due = start.elapsed().as_micros() as u64 * per_second / 1_000_000;
        while n < due {
            let d = if n % 2 == 0 {
                seal(&session, &hello).unwrap()
            } else {
                let mut out = vec![0; sound.len() + OVERHEAD];
                session.seal(&sound, &mut out).unwrap();
                out
            };
            let _ = s.send_to(&d, a);
            n += 1;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    println!("sent {n} in {seconds} s");
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    match words[..] {
        ["relay", port, a, tape, seconds, ref more @ ..] => {
            relay(port.parse().unwrap(), here(a), tape, seconds.parse().unwrap(), more == ["spoil"], more == ["late"]);
        }
        ["replay", tape, a, b] => replay(load(tape), here(a), here(b)),
        ["forge", tape, a] => forge(load(tape), here(a)),
        ["guess", a, ..] => guess(here(a), &args[2..]),
        ["wild", a, code] => wild(here(a), code),
        ["flood", a, code, seconds, rate] => flood(here(a), code, seconds.parse().unwrap(), rate.parse().unwrap()),
        _ => eprintln!("see the top of tools/outsider.rs for how to use this"),
    }
}
