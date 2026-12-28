//! The station as seen from this PC: its members, a protected session with each of them, what each
//! of them offers, and who else is seen nearby. The caller owns the socket and passes the time in.
//!
//! All members link to each other directly, and what goes on with one has no effect on the others.
//! Version 0.2 showed only one other PC at a time. It says so in its messages, see
//! `Status::ShowsAnother`, and is otherwise treated like any member.
//!
//! A member is known by its id, and only by what arrives through a session. Beacons, which anyone
//! can forge, fill the list of PCs seen nearby and nothing else. The one use made of that list is
//! that a member which moved to another address is also greeted there, with a message that only a
//! holder of the station key can answer.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::Arc;

use crate::control::{Goodbye, Line, Message};
use crate::pairing::SavedMember;
use crate::secure::{OVERHEAD, SESSION_LASTS_NS, Session, Sessions, StationKey};
use crate::shared::{Shared, knows_boards};
use crate::wire::{Age, Beacon, Kind, good_id};

const LOST_AFTER_NS: u64 = 3_000_000_000;
/// A member that has been silent for so long is gone, whatever it does next.
const GONE_AFTER_NS: u64 = SESSION_LASTS_NS;
const FORGET_AFTER_NS: u64 = 25_000_000_000;
const GREET_EVERY_NS: u64 = 2_000_000_000;
/// A linking takes a moment; before this there is no reason to worry anybody.
const PATIENCE_NS: u64 = 5_000_000_000;
const MAX_FOUND: usize = 64;
/// How many PCs a station can have, this one included.
pub const MAX_PCS: usize = 6;

/// A PC seen nearby. Nothing here is certain.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub id: String,
    pub name: String,
    pub addr: SocketAddr,
    pub age: Age,
    pub adding: bool,
    first_ns: u64,
    last_ns: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// It is not in the station.
    NotAMember,
    /// Nothing heard from that PC.
    Looking,
    /// A PC with that id is on, but it does not answer to this station's key.
    OtherKey,
    /// It talks to this PC but reports hearing nothing back.
    CannotHearUs,
    /// It is linked, but shows another member on its board. Only version 0.2 does that.
    ShowsAnother,
    Linked,
}

#[derive(Debug, PartialEq)]
pub enum Event {
    Send(SocketAddr, Vec<u8>),
    /// The members or their names or addresses changed; worth saving.
    Changed,
    /// What a member knows about the boards of the station. Comes with every hello.
    Boards(Shared),
    /// The member with this id pulled these lines on purpose.
    LinesPulled(String, Vec<String>),
    /// The member with this id closed ShackPatch, is no longer with us, or has been silent for long.
    Gone(String),
    /// This member left the station.
    MemberLeft(String),
    /// This member has a new station key.
    NewKey(String),
    /// A PC with this name has the key, but the station is full.
    Full(String),
}

/// What this PC offers to one member.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Offer {
    pub lines: Vec<Line>,
    /// Labels it has on one of its boards, but not on the one in use.
    pub resting: Vec<String>,
}

#[derive(Default)]
struct Member {
    name: String,
    addr: Option<SocketAddr>,
    greeted_ns: Option<u64>,
    /// When it last greeted us with the right key.
    knocked_ns: Option<u64>,
    hello_ns: Option<u64>,
    /// Its silence has been told.
    gone: bool,
    hears_us: bool,
    shows_us: bool,
    /// Which ShackPatch it runs; empty if it did not say.
    version: String,
    offer: Offer,
}

pub struct Link {
    pub id: String,
    pub name: String,
    sessions: Option<Sessions>,
    members: BTreeMap<String, Member>,
    /// The PC that was last turned away because the station is full.
    turned_away: Option<String>,
    found: BTreeMap<String, Found>,
    /// A hello is due now, because something is new.
    pub hurry: bool,
}

fn fresh(at: Option<u64>, now: u64, for_ns: u64) -> bool {
    at.is_some_and(|t| now.saturating_sub(t) < for_ns)
}

pub fn seal(session: &Session, m: &Message) -> Option<Vec<u8>> {
    let plain = m.encode();
    let mut out = vec![0; plain.len() + OVERHEAD];
    session.seal(&plain, &mut out)?;
    Some(out)
}

impl Link {
    pub fn new(id: String, name: String) -> Self {
        Link {
            id,
            name,
            sessions: None,
            members: BTreeMap::new(),
            turned_away: None,
            found: BTreeMap::new(),
            hurry: false,
        }
    }

    /// Becomes a member of the station with this key, in place of any other.
    pub fn enter(&mut self, key: StationKey, members: Vec<SavedMember>) {
        self.leave();
        self.sessions = Some(Sessions::new(key, self.id.clone()));
        for m in members.into_iter().filter(|m| m.id != self.id && good_id(&m.id)) {
            self.members.insert(m.id, Member { name: m.name, addr: m.address, ..Member::default() });
        }
    }

    pub fn leave(&mut self) {
        self.sessions = None;
        self.members.clear();
        self.turned_away = None;
    }

    /// Takes a member off the list. If it is still in the station, it comes back by itself.
    pub fn forget(&mut self, id: &str) {
        self.members.remove(id);
        self.found.remove(id);
        if let Some(s) = &mut self.sessions {
            s.forget(id);
        }
    }

    /// There is no room for another PC.
    pub fn full(&self) -> bool {
        self.members.len() + 1 >= MAX_PCS
    }

    pub fn key(&self) -> Option<&StationKey> {
        self.sessions.as_ref().map(Sessions::key)
    }

    pub fn members(&self) -> Vec<SavedMember> {
        let saved = |(id, m): (&String, &Member)| SavedMember { id: id.clone(), name: m.name.clone(), address: m.addr };
        self.members.iter().map(saved).collect()
    }

    pub fn found(&self) -> impl Iterator<Item = &Found> {
        self.found.values()
    }

    pub fn status_of(&self, id: &str, now: u64) -> Status {
        let Some(m) = self.members.get(id) else { return Status::NotAMember };
        // A PC that just went off was seen until its last hello, which says nothing about its key.
        let after = m.hello_ns.map_or(0, |at| at + LOST_AFTER_NS);
        let on = |f: &&Found| f.last_ns - f.first_ns > PATIENCE_NS && f.age == Age::Same && f.last_ns >= after;
        if fresh(m.hello_ns, now, LOST_AFTER_NS) {
            match (m.hears_us, m.shows_us) {
                (false, _) => Status::CannotHearUs,
                (true, false) => Status::ShowsAnother,
                (true, true) => Status::Linked,
            }
        } else if fresh(m.knocked_ns, now, LOST_AFTER_NS) {
            Status::CannotHearUs
        } else if self.found.get(id).filter(on).is_some() {
            Status::OtherKey
        } else {
            Status::Looking
        }
    }

    /// Which ShackPatch a member runs, while it is on. Empty if it is too old to say.
    pub fn version_of(&self, id: &str, now: u64) -> Option<&str> {
        self.members.get(id).filter(|m| fresh(m.hello_ns, now, LOST_AFTER_NS)).map(|m| m.version.as_str())
    }

    /// Whether sound for this member goes out twice. Older versions would not mistake the second copy
    /// for new sound, but take its later arrival for a change in the timing.
    pub fn takes_twice(&self, id: &str) -> bool {
        self.members.get(id).is_some_and(|m| knows_boards(&m.version))
    }

    /// Whether a member that is not linked speaks an older or newer language than this program.
    pub fn age_of(&self, id: &str) -> Age {
        self.found.get(id).map_or(Age::Same, |f| f.age)
    }

    /// Lines a member offers right now.
    pub fn lines(&self, id: &str, now: u64) -> &[Line] {
        self.members.get(id).filter(|m| fresh(m.hello_ns, now, LOST_AFTER_NS)).map_or(&[], |m| &m.offer.lines)
    }

    /// Whether a member has this line on a board that it is not using now.
    pub fn is_resting(&self, id: &str, label: &str) -> bool {
        self.members.get(id).is_some_and(|m| m.offer.resting.iter().any(|r| r == label))
    }

    /// The lines that sound may come in for: those of the members that are on. Without a fresh hello
    /// there is no saying when it was made.
    pub fn open_lines(&self, now: u64) -> impl Iterator<Item = (&String, &Line)> {
        self.members.keys().flat_map(move |id| self.lines(id, now).iter().map(move |l| (id, l)))
    }

    pub fn is_member(&self, id: &str) -> bool {
        self.members.contains_key(id)
    }

    /// Where sound for each linked member goes.
    pub fn targets(&self, now: u64) -> BTreeMap<String, (Arc<Session>, SocketAddr)> {
        let Some(sessions) = &self.sessions else { return BTreeMap::new() };
        let linked = self.members.iter().filter(|(id, _)| self.status_of(id, now) == Status::Linked);
        linked.filter_map(|(id, m)| Some((id.clone(), (sessions.current(id)?.clone(), m.addr?)))).collect()
    }

    /// Every session that sound and messages may arrive through.
    pub fn sessions(&self) -> Vec<Arc<Session>> {
        self.sessions.as_ref().map_or(vec![], Sessions::all)
    }

    /// A hello for every member with a session, each with the lines that are for that member.
    pub fn hellos(&mut self, offers: &BTreeMap<String, Offer>, boards: &Shared, now: u64) -> Vec<(SocketAddr, Vec<u8>)> {
        self.hurry = false;
        let Some(sessions) = &self.sessions else { return vec![] };
        let hello = |(id, m): (&String, &Member)| {
            let Offer { lines, resting } = offers.get(id).cloned().unwrap_or_default();
            let message = Message::Hello {
                name: self.name.clone(),
                hears: fresh(m.hello_ns, now, LOST_AFTER_NS),
                shows: true,
                lines,
                resting,
                version: env!("CARGO_PKG_VERSION").into(),
                boards: boards.clone(),
            };
            Some((m.addr?, seal(sessions.current(id)?, &message)?))
        };
        self.members.iter().filter_map(hello).collect()
    }

    /// Goodbyes to every member with a session.
    pub fn byes(&self, why: Goodbye) -> Vec<(SocketAddr, Vec<u8>)> {
        let Some(sessions) = &self.sessions else { return vec![] };
        let bye = |(id, m): (&String, &Member)| Some((m.addr?, seal(sessions.current(id)?, &Message::Bye { why })?));
        self.members.iter().filter_map(bye).collect()
    }

    pub fn beacon(&self, reply: bool, adding: bool) -> Beacon {
        Beacon { id: self.id.clone(), name: self.name.clone(), reply, adding }
    }

    /// Members that went off without a goodbye, each told once: the power failed, the network went, or
    /// that PC or this one was asleep.
    pub fn silent(&mut self, now: u64) -> Vec<Event> {
        let silent = |m: &Member| !m.gone && m.hello_ns.is_some() && !fresh(m.hello_ns, now, GONE_AFTER_NS);
        let gone = self.members.iter_mut().filter(|(_, m)| silent(m));
        gone.map(|(id, m)| {
            m.gone = true;
            Event::Gone(id.clone())
        })
        .collect()
    }

    /// Forgets PCs that have been silent for a while, and greets members that are not linked.
    pub fn tick(&mut self, now: u64) -> Vec<(SocketAddr, Vec<u8>)> {
        self.found.retain(|_, f| now.saturating_sub(f.last_ns) < FORGET_AFTER_NS);
        let Some(sessions) = &mut self.sessions else { return vec![] };
        sessions.expire(now);
        let mut out = vec![];
        for (id, m) in &mut self.members {
            if fresh(m.hello_ns, now, LOST_AFTER_NS) || fresh(m.greeted_ns, now, GREET_EVERY_NS) {
                continue;
            }
            let nearby = self.found.get(id).map(|f| f.addr).filter(|a| Some(*a) != m.addr);
            for to in m.addr.into_iter().chain(nearby) {
                m.greeted_ns = Some(now);
                out.extend(sessions.start(id, now).map(|d| (to, d)));
            }
        }
        out
    }

    /// Anybody's beacon. True if it wants an answer.
    pub fn on_beacon(&mut self, b: Beacon, age: Age, from: SocketAddr, now: u64) -> bool {
        if b.id == self.id || (self.found.len() >= MAX_FOUND && !self.found.contains_key(&b.id)) {
            return false;
        }
        let answer = !b.reply && age == Age::Same;
        let first_ns = self.found.get(&b.id).map_or(now, |f| f.first_ns);
        let f = Found { id: b.id, name: b.name, addr: from, age, adding: b.adding, first_ns, last_ns: now };
        self.found.insert(f.id.clone(), f);
        answer
    }

    /// The two messages that start a session.
    pub fn on_greeting(&mut self, kind: Kind, body: &[u8], from: SocketAddr, now: u64) -> Vec<Event> {
        let Some(sessions) = &mut self.sessions else { return vec![] };
        match kind {
            Kind::Start => {
                let Some((id, answer)) = sessions.on_start(body, now, |id| self.members.contains_key(id)) else { return vec![] };
                if let Some(m) = self.members.get_mut(&id) {
                    m.knocked_ns = Some(now);
                }
                vec![Event::Send(from, answer)]
            }
            Kind::Answer => {
                if let Some(m) = sessions.on_answer(body, now).and_then(|id| self.members.get_mut(&id)) {
                    m.addr = Some(from);
                    self.hurry = true;
                }
                vec![]
            }
            _ => vec![],
        }
    }

    /// A message that arrived through a session, so it is really from that member, and new.
    pub fn on_message(&mut self, session: &Arc<Session>, m: Message, from: SocketAddr, now: u64) -> Vec<Event> {
        let mut events = vec![];
        let id = &session.member;
        if !self.sessions.as_mut().is_some_and(|s| s.confirm(session, now)) {
            return events;
        }
        match m {
            Message::Hello { name, hears, shows, lines, resting, version, boards } => {
                // Whoever has the station key is a member, also when another member let it in.
                let new = !self.members.contains_key(id);
                if new && self.full() {
                    // Once is enough: it keeps trying.
                    if self.turned_away.as_ref() != Some(id) {
                        self.turned_away = Some(id.clone());
                        events.push(Event::Full(name));
                    }
                    return events;
                }
                let m = self.members.entry(id.clone()).or_default();
                if new || m.name != name || m.addr != Some(from) {
                    (m.name, m.addr) = (name, Some(from));
                    events.push(Event::Changed);
                }
                if !fresh(m.hello_ns, now, LOST_AFTER_NS) {
                    self.hurry = true;
                }
                (m.hello_ns, m.gone) = (Some(now), false);
                m.version = version;
                (m.hears_us, m.shows_us) = (hears, shows);
                let kept = |old: &String| lines.iter().any(|l| l.label == *old) || resting.contains(old);
                let pulled: Vec<String> = m.offer.lines.iter().map(|l| &l.label).filter(|l| !kept(l)).cloned().collect();
                m.offer = Offer { lines, resting };
                // Before the pulled lines: if a board went, the cords on it go with it, unharmed.
                if !boards.is_empty() {
                    events.push(Event::Boards(boards));
                }
                // While version 0.2 shows another PC, it offers us nothing, but it pulled nothing.
                if shows && !pulled.is_empty() {
                    events.push(Event::LinesPulled(id.clone(), pulled));
                }
            }
            Message::Bye { why } => {
                if self.members.contains_key(id) {
                    events.push(Event::Gone(id.clone()));
                }
                if let Some(m) = self.members.get_mut(id) {
                    (m.hello_ns, m.knocked_ns, m.hears_us) = (None, None, false);
                    // A greeting would only bounce off the closing program.
                    m.greeted_ns = Some(now);
                }
                self.found.remove(id);
                if why != Goodbye::Closing
                    && let Some(name) = self.members.remove(id).map(|m| m.name)
                {
                    events.push(if why == Goodbye::NewKey { Event::NewKey(name) } else { Event::MemberLeft(name) });
                    events.push(Event::Changed);
                }
                if let Some(s) = &mut self.sessions {
                    s.forget(id);
                }
            }
        }
        events
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secure::open;
    use crate::wire::{Datagram, read};

    const S: u64 = 1_000_000_000;

    fn addr(n: u8) -> SocketAddr {
        SocketAddr::from(([10, 0, 0, n], 47000))
    }

    fn line(label: &str, stream: u32) -> Line {
        Line { label: label.into(), stream, ..Line::default() }
    }

    fn saved(n: u8) -> SavedMember {
        SavedMember { id: format!("id{n}"), name: format!("PC{n}"), address: Some(addr(n)) }
    }

    /// A PC on a make-believe network.
    struct Pc {
        n: u8,
        link: Link,
        /// What it offers to all others.
        lines: Vec<Line>,
        resting: Vec<String>,
        /// What it offers to one of them instead.
        only: BTreeMap<String, Offer>,
        boards: Shared,
        /// As version 0.2 behaves with this member on its board.
        shows: Option<String>,
        events: Vec<Event>,
    }

    fn pc(n: u8, key: &StationKey, others: &[u8]) -> Pc {
        let mut link = Link::new(format!("id{n}"), format!("PC{n}"));
        link.enter(key.clone(), others.iter().map(|o| saved(*o)).collect());
        Pc { n, link, lines: vec![], resting: vec![], only: BTreeMap::new(), boards: Shared::default(), shows: None, events: vec![] }
    }

    impl Pc {
        fn hellos(&mut self, now: u64) -> Vec<(SocketAddr, Vec<u8>)> {
            let offer = Offer { lines: self.lines.clone(), resting: self.resting.clone() };
            if let Some(on_board) = &self.shows {
                self.link.hurry = false;
                let hello = |m: SavedMember| {
                    let shows = m.id == *on_board;
                    let Offer { lines, resting } = if shows { offer.clone() } else { Offer::default() };
                    let hears = fresh(self.link.members[&m.id].hello_ns, now, LOST_AFTER_NS);
                    let name = self.link.name.clone();
                    let hello = Message::Hello { name, hears, shows, lines, resting, version: "0.2.0".into(), boards: Shared::default() };
                    Some((m.address?, seal(self.link.sessions.as_ref()?.current(&m.id)?, &hello)?))
                };
                return self.link.members().into_iter().filter_map(hello).collect();
            }
            let offers = (1..=9).map(|n| format!("id{n}")).map(|id| {
                let o = self.only.get(&id).unwrap_or(&offer).clone();
                (id, o)
            });
            self.link.hellos(&offers.collect(), &self.boards.clone(), now)
        }

        fn status(&self, n: u8, now: u64) -> Status {
            self.link.status_of(&format!("id{n}"), now)
        }

        fn lines(&self, n: u8, now: u64) -> &[Line] {
            self.link.lines(&format!("id{n}"), now)
        }

        fn receive(&mut self, d: &[u8], from: SocketAddr, now: u64) -> Vec<(SocketAddr, Vec<u8>)> {
            let events = match read(d) {
                Datagram::Beacon(b, age) => {
                    let wants = self.link.on_beacon(b, age, from, now);
                    return wants.then(|| (from, self.link.beacon(true, false).encode())).into_iter().collect();
                }
                Datagram::Message(Kind::Sealed, _) => {
                    let (all, mut out) = (self.link.sessions(), vec![0; d.len()]);
                    let Some((s, n)) = open(&all, d, &mut out, now) else { return vec![] };
                    self.link.on_message(s, Message::decode(&out[..n]).unwrap(), from, now)
                }
                Datagram::Message(k, body) => self.link.on_greeting(k, body, from, now),
                Datagram::Foreign => vec![],
            };
            let mut out = vec![];
            for e in events {
                match e {
                    Event::Send(to, d) => out.push((to, d)),
                    Event::Boards(b) => {
                        self.boards.merge(&b, 1000);
                    }
                    e => self.events.push(e),
                }
            }
            out
        }
    }

    /// Everything that travelled: when, from, to, what.
    type Tape = Vec<(u64, SocketAddr, SocketAddr, Vec<u8>)>;

    /// Lets the PCs run, in steps of 50 ms, with `pass` deciding what gets through.
    fn run(pcs: &mut [&mut Pc], from_ns: u64, to_ns: u64, pass: impl Fn(u8, u8) -> bool) -> Tape {
        let mut tape = vec![];
        let mut now = from_ns;
        while now < to_ns {
            let mut air: Vec<(SocketAddr, SocketAddr, Vec<u8>)> = vec![];
            for p in pcs.iter_mut() {
                let mut out = p.link.tick(now);
                if now.is_multiple_of(S / 2) || p.link.hurry {
                    out.extend(p.hellos(now));
                }
                air.extend(out.into_iter().map(|(to, d)| (addr(p.n), to, d)));
            }
            while !air.is_empty() {
                let mut next = vec![];
                for (from, to, d) in air {
                    tape.push((now, from, to, d.clone()));
                    if let Some(p) = pcs.iter_mut().find(|p| addr(p.n) == to)
                        && let SocketAddr::V4(a) = from
                        && pass(a.ip().octets()[3], p.n)
                    {
                        next.extend(p.receive(&d, from, now).into_iter().map(|(back, d)| (to, back, d)));
                    }
                }
                air = next;
            }
            now += S / 20;
        }
        tape
    }

    fn all(_: u8, _: u8) -> bool {
        true
    }

    #[test]
    fn members_tell_which_version_they_run_while_they_are_on() {
        let key = StationKey::new_random();
        let (mut a, mut b) = (pc(1, &key, &[2]), pc(2, &key, &[1]));
        assert_eq!(a.link.version_of("id2", 0), None);
        run(&mut [&mut a, &mut b], 0, 3 * S, |_, _| true);
        assert_eq!(a.link.version_of("id2", 3 * S), Some(env!("CARGO_PKG_VERSION")));
        run(&mut [&mut a], 3 * S, 8 * S, |_, _| true);
        assert_eq!(a.link.version_of("id2", 8 * S), None);
        // After an update it speaks a language we do not know.
        let beacon = b.link.beacon(true, false);
        a.link.on_beacon(beacon, Age::Newer, addr(2), 8 * S);
        assert_eq!((a.status(2, 8 * S), a.link.age_of("id2")), (Status::Looking, Age::Newer));
    }

    #[test]
    fn boards_reach_members_only() {
        use crate::shared::Standing;
        let key = StationKey::new_random();
        let (mut a, mut b, mut c) = (pc(1, &key, &[2, 3]), pc(2, &key, &[1, 3]), pc(3, &key, &[1, 2]));
        let mut out = pc(4, &StationKey::new_random(), &[1, 2, 3]);
        a.boards.set("x", "Contest", Standing::InUse, 1);
        a.boards.pick_board("x", "id1", 1);
        out.boards.set("y", "Evil", Standing::InUse, 900);
        out.boards.pick_board("y", "id4", 900);
        // c cannot reach a, and hears it from b.
        run(&mut [&mut a, &mut b, &mut c, &mut out], 0, 3 * S, |f, t| (f, t) != (1, 3) && (f, t) != (3, 1));
        assert_eq!((&b.boards, &c.boards), (&a.boards, &a.boards));
        assert_eq!(a.boards.current().unwrap().name, "Contest");
        assert_eq!((out.boards.boards().count(), a.boards.boards().count()), (1, 1));
        assert!(b.link.takes_twice("id1") && !b.link.takes_twice("id4"));

        // b is taken off the list by a. What was made with the old session no longer counts.
        let session = b.link.sessions.as_ref().unwrap().current("id1").unwrap().clone();
        b.boards.pick_board("none", "id2", 5000);
        let hello = |boards: &Shared| Message::Hello { name: "PC2".into(), hears: true, shows: true, lines: vec![], resting: vec![], version: String::new(), boards: boards.clone() };
        let late = seal(&session, &hello(&b.boards)).unwrap();
        a.link.forget("id2");
        assert!(a.receive(&late, addr(2), 3 * S).is_empty() && a.boards.current().is_some());
        // Neither does anything after a new key.
        a.link.enter(StationKey::new_random(), vec![]);
        run(&mut [&mut a, &mut b], 3 * S, 9 * S, all);
        assert_eq!(a.boards.current().unwrap().name, "Contest");
    }

    #[test]
    fn members_link_by_themselves_and_lines_appear() {
        let key = StationKey::new_random();
        // Only one of them knows the other; that is how it is right after joining.
        let (mut a, mut b) = (pc(1, &key, &[2]), pc(2, &key, &[]));
        a.lines = vec![line("Radio", 5)];
        assert_eq!((a.status(2, 0), b.status(1, 0)), (Status::Looking, Status::NotAMember));
        run(&mut [&mut a, &mut b], 0, S, all);
        assert_eq!((a.status(2, S), b.status(1, S)), (Status::Linked, Status::Linked));
        assert_eq!(b.lines(1, S), [line("Radio", 5)]);
        assert_eq!(b.events, [Event::Changed]);
        assert_eq!(b.link.members(), [saved(1)]);
        assert!(a.link.targets(S)["id2"].1 == addr(2));
    }

    #[test]
    fn different_stations_ignore_each_other() {
        let (mut a, mut b) = (pc(1, &StationKey::new_random(), &[2]), pc(2, &StationKey::new_random(), &[1]));
        a.lines = vec![line("Evil", 5)];
        run(&mut [&mut a, &mut b], 0, 10 * S, all);
        for (p, other) in [(&a, 2), (&b, 1)] {
            assert_eq!(p.status(other, 10 * S), Status::Looking);
            assert!(p.link.sessions().is_empty() && p.events.is_empty() && p.link.targets(10 * S).is_empty());
        }
        // They do see each other's beacons, which gives a better hint than "looking".
        for t in [10 * S, 16 * S] {
            let d = b.link.beacon(true, false).encode();
            a.receive(&d, addr(2), t);
        }
        assert_eq!(a.status(2, 16 * S), Status::OtherKey);
    }

    #[test]
    fn a_member_that_goes_off_is_not_called_a_stranger() {
        let key = StationKey::new_random();
        let (mut a, mut b) = (pc(1, &key, &[2]), pc(2, &key, &[1]));
        run(&mut [&mut a, &mut b], 0, 2 * S, all);
        let beacon = b.link.beacon(true, false).encode();
        a.receive(&beacon, addr(2), 2 * S);
        run(&mut [&mut a, &mut b], 2 * S, 10 * S, all);
        a.receive(&beacon, addr(2), 10 * S);
        assert_eq!(a.status(2, 10 * S), Status::Linked);
        assert_eq!(a.status(2, 16 * S), Status::Looking);
    }

    #[test]
    fn pulled_line_is_reported_but_silence_and_resting_are_not() {
        let key = StationKey::new_random();
        let (mut a, mut b) = (pc(1, &key, &[2]), pc(2, &key, &[1]));
        a.lines = vec![line("Radio", 5), line("Tone", 6), line("Mic", 7)];
        run(&mut [&mut a, &mut b], 0, S, all);
        a.lines = vec![line("Tone", 6)];
        a.resting = vec!["Mic".into()];
        run(&mut [&mut a, &mut b], S, 2 * S, all);
        assert_eq!(b.events, [Event::LinesPulled("id1".into(), vec!["Radio".into()])]);
        assert!(b.link.is_resting("id1", "Mic") && !b.link.is_resting("id1", "Radio"));
        // The other PC vanishes: its lines are gone, but nothing was pulled.
        b.events.clear();
        run(&mut [&mut b], 2 * S, 9 * S, all);
        assert_eq!((b.lines(1, 9 * S), b.status(1, 9 * S)), (&[][..], Status::Looking));
        assert_eq!(b.link.open_lines(4 * S).count(), 1);
        // Sound that somebody kept and sends now does not count.
        assert_eq!(b.link.open_lines(6 * S).count(), 0);
        assert!(!b.link.sessions().is_empty());
        run(&mut [&mut b], 9 * S, 16 * S, all);
        assert!(b.link.sessions().is_empty());
        // It restarts with a new stream id: same line, nothing pulled, new keys, no help needed.
        let mut a = pc(1, &key, &[2]);
        (a.lines, a.resting) = (vec![line("Tone", 9)], vec!["Mic".into()]);
        run(&mut [&mut a, &mut b], 16 * S, 19 * S, all);
        assert_eq!((b.lines(1, 19 * S), b.events.len()), (&[line("Tone", 9)][..], 0));
        assert_eq!(a.status(2, 19 * S), Status::Linked);
    }

    #[test]
    fn a_whole_recording_played_later_changes_nothing() {
        let key = StationKey::new_random();
        let (mut a, mut b) = (pc(1, &key, &[2]), pc(2, &key, &[1]));
        a.lines = vec![line("Radio", 5)];
        let tape = run(&mut [&mut a, &mut b], 0, 3 * S, all);
        assert!(tape.len() > 10);
        // Against both PCs as they run, and against both after a restart.
        let (mut a2, mut b2) = (pc(1, &key, &[2]), pc(2, &key, &[1]));
        for (now, from, to, d) in &tape {
            for p in [&mut a, &mut b, &mut a2, &mut b2].into_iter().filter(|p| addr(p.n) == *to) {
                p.receive(d, *from, 20 * S + now);
            }
        }
        for (p, other) in [(&a, 2), (&b, 1), (&a2, 2), (&b2, 1)] {
            assert!(!matches!(p.status(other, 23 * S), Status::Linked | Status::ShowsAnother));
            assert!(p.lines(other, 23 * S).is_empty() && p.events.is_empty() && p.link.targets(23 * S).is_empty());
        }
        assert_eq!(b.link.open_lines(23 * S).count(), 0);
        // And the real ones still find each other.
        run(&mut [&mut a2, &mut b], 23 * S, 27 * S, all);
        assert_eq!(b.status(1, 27 * S), Status::Linked);
    }

    #[test]
    fn a_member_that_goes_silent_is_gone_once() {
        let key = StationKey::new_random();
        let (mut a, mut b, mut c) = (pc(1, &key, &[2, 3]), pc(2, &key, &[1, 3]), pc(3, &key, &[1, 2]));
        run(&mut [&mut a, &mut b, &mut c], 0, 2 * S, all);
        // One that never was on cannot go.
        a.link.members.insert("id9".into(), Member::default());
        run(&mut [&mut a, &mut c], 2 * S, 11 * S, all);
        assert_eq!(a.link.silent(11 * S), []);
        // A short break is none.
        run(&mut [&mut a, &mut b, &mut c], 11 * S, 14 * S, all);
        assert_eq!(a.status(2, 14 * S), Status::Linked);
        run(&mut [&mut a, &mut c], 14 * S, 25 * S, all);
        assert_eq!(a.link.silent(25 * S), [Event::Gone("id2".into())]);
        assert_eq!(a.link.silent(26 * S), []);
        // It comes back, and says goodbye this time.
        run(&mut [&mut a, &mut b, &mut c], 25 * S, 28 * S, all);
        for (to, d) in b.link.byes(Goodbye::Closing) {
            if to == addr(1) {
                a.receive(&d, addr(2), 28 * S);
            }
        }
        assert_eq!(a.events.pop(), Some(Event::Gone("id2".into())));
        // This PC slept for eight hours: everybody else is gone, for all it knows.
        let night = 28 * S + 8 * 3600 * S;
        assert_eq!(a.link.silent(night), [Event::Gone("id3".into())]);
        assert!(a.link.open_lines(night).next().is_none() && a.link.targets(night).is_empty());
        run(&mut [&mut a, &mut b, &mut c], night, night + 3 * S, all);
        assert!([2, 3].iter().all(|n| a.status(*n, night + 3 * S) == Status::Linked));
    }

    #[test]
    fn a_member_with_an_endless_id_is_none() {
        let key = StationKey::new_random();
        let (mut a, mut b) = (pc(1, &key, &[]), pc(2, &key, &[1]));
        b.link.id = "x".repeat(60_000);
        b.link.enter(StationKey::from_bytes(key.bytes()).unwrap(), vec![saved(1)]);
        run(&mut [&mut a, &mut b], 0, 3 * S, all);
        assert!(a.link.members().is_empty() && a.link.sessions().is_empty() && a.events.is_empty());
        // Nor if an older version put it in the settings.
        a.link.enter(key, vec![SavedMember { id: "x".repeat(121), name: "X".into(), address: None }, saved(3)]);
        assert_eq!(a.link.members(), [saved(3)]);
    }

    #[test]
    fn closing_leaving_and_a_new_key() {
        let key = StationKey::new_random();
        for why in [Goodbye::Closing, Goodbye::Leaving, Goodbye::NewKey] {
            let (mut a, mut b) = (pc(1, &key, &[2]), pc(2, &key, &[1]));
            run(&mut [&mut a, &mut b], 0, S, all);
            for (_, d) in a.link.byes(why) {
                b.receive(&d, addr(1), S);
            }
            assert_eq!(b.events[0], Event::Gone("id1".into()));
            assert!(b.link.sessions().is_empty() && b.link.key().is_some());
            match why {
                Goodbye::Closing => assert_eq!((b.status(1, S), b.events.len()), (Status::Looking, 1)),
                Goodbye::Leaving => assert_eq!(b.events[1], Event::MemberLeft("PC1".into())),
                Goodbye::NewKey => assert_eq!(b.events[1], Event::NewKey("PC1".into())),
            }
            assert_eq!(b.link.members().is_empty(), why != Goodbye::Closing);
        }
    }

    #[test]
    fn one_way_network_is_recognised() {
        let key = StationKey::new_random();
        let (mut a, mut b) = (pc(1, &key, &[2]), pc(2, &key, &[1]));
        // b's messages reach a, a's do not reach b: there can be no session.
        run(&mut [&mut a, &mut b], 0, 5 * S, |from, _| from == 2);
        assert_eq!((a.status(2, 5 * S), b.status(1, 5 * S)), (Status::CannotHearUs, Status::Looking));
        run(&mut [&mut a, &mut b], 5 * S, 8 * S, all);
        assert_eq!((a.status(2, 8 * S), b.status(1, 8 * S)), (Status::Linked, Status::Linked));
    }

    #[test]
    fn four_pcs_link_each_with_each_and_every_pair_has_its_own_lines() {
        let key = StationKey::new_random();
        // They only know the first one.
        let mut pcs = [pc(1, &key, &[]), pc(2, &key, &[1]), pc(3, &key, &[1, 2]), pc(4, &key, &[1, 2, 3])];
        for p in &mut pcs {
            for other in 1..=4 {
                let own = Offer { lines: vec![line("Mic", p.n as u32 * 10 + other)], resting: vec![] };
                p.only.insert(format!("id{other}"), own);
            }
        }
        run(&mut pcs.iter_mut().collect::<Vec<_>>(), 0, 5 * S, all);
        for p in &pcs {
            for other in (1..=4).filter(|o| *o != p.n) {
                assert_eq!(p.status(other, 5 * S), Status::Linked);
                assert_eq!(p.lines(other, 5 * S), [line("Mic", other as u32 * 10 + p.n as u32)]);
            }
            assert_eq!(p.link.targets(5 * S).len(), 3);
        }
        // One pulls its line to one other, one closes. Nobody else notices anything.
        pcs.iter_mut().for_each(|p| p.events.clear());
        pcs[0].only.insert("id2".into(), Offer::default());
        let [a, b, c, d] = &mut pcs;
        for (to, bytes) in d.link.byes(Goodbye::Closing) {
            let p = [&mut *a, b, c].into_iter().find(|p| addr(p.n) == to).unwrap();
            p.receive(&bytes, addr(4), 5 * S);
        }
        run(&mut [a, b, c], 5 * S, 9 * S, all);
        let gone = || Event::Gone("id4".into());
        assert_eq!((&a.events, &c.events), (&vec![gone()], &vec![gone()]));
        assert_eq!(b.events, [gone(), Event::LinesPulled("id1".into(), vec!["Mic".into()])]);
        for (p, other) in [(&a, 2), (&a, 3), (&b, 1), (&b, 3), (&c, 1), (&c, 2)] {
            assert_eq!((p.status(other, 9 * S), p.status(4, 9 * S)), (Status::Linked, Status::Looking));
        }
        // It comes back.
        let mut d = pc(4, &key, &[1, 2, 3]);
        run(&mut [a, b, c, &mut d], 9 * S, 12 * S, all);
        assert!([a, b, c].iter().all(|p| p.status(4, 12 * S) == Status::Linked && p.link.targets(12 * S).len() == 3));
    }

    #[test]
    fn a_seventh_pc_is_turned_away_and_the_six_do_not_notice() {
        let key = StationKey::new_random();
        let mut pcs: Vec<Pc> = (1..=6).map(|n| pc(n, &key, &(1..n).collect::<Vec<_>>())).collect();
        run(&mut pcs.iter_mut().collect::<Vec<_>>(), 0, 5 * S, all);
        assert!(pcs.iter().all(|p| p.link.full() && p.link.targets(5 * S).len() == 5));
        pcs.iter_mut().for_each(|p| p.events.clear());
        // Let in by a version that knows no limit.
        let mut late = pc(7, &key, &[1]);
        late.lines = vec![line("Seventh", 7)];
        run(&mut pcs.iter_mut().chain([&mut late]).collect::<Vec<_>>(), 5 * S, 20 * S, all);
        assert_eq!(pcs[0].events, [Event::Full("PC7".into())]);
        assert!(pcs.iter().all(|p| p.status(7, 20 * S) == Status::NotAMember && p.link.targets(20 * S).len() == 5));
        assert!(late.link.targets(20 * S).is_empty());
        // There is room again.
        pcs[0].link.forget("id6");
        assert!(!pcs[0].link.full());
    }

    #[test]
    fn version_0_2_works_with_the_one_pc_it_shows() {
        let key = StationKey::new_random();
        let (mut old, mut b, mut c) = (pc(1, &key, &[2, 3]), pc(2, &key, &[1, 3]), pc(3, &key, &[1, 2]));
        old.shows = Some("id2".into());
        old.lines = vec![line("Radio", 5)];
        b.lines = vec![line("Voice", 8)];
        c.lines = vec![line("Mic", 9)];
        run(&mut [&mut old, &mut b, &mut c], 0, 5 * S, all);
        assert_eq!((b.status(1, 5 * S), b.lines(1, 5 * S)), (Status::Linked, &[line("Radio", 5)][..]));
        assert_eq!((old.status(2, 5 * S), old.lines(2, 5 * S)), (Status::Linked, &[line("Voice", 8)][..]));
        // The third PC knows why nothing comes, and sends nothing in vain.
        assert_eq!((c.status(1, 5 * S), c.lines(1, 5 * S)), (Status::ShowsAnother, &[][..]));
        assert_eq!(c.link.targets(5 * S).keys().collect::<Vec<_>>(), ["id2"]);
        assert_eq!(c.link.version_of("id1", 5 * S), Some("0.2.0"));
        assert_eq!((b.status(3, 5 * S), c.status(2, 5 * S)), (Status::Linked, Status::Linked));
        // Showing the other one swaps, and pulls nobody's cords.
        old.shows = Some("id3".into());
        run(&mut [&mut old, &mut b, &mut c], 5 * S, 7 * S, all);
        assert_eq!((c.status(1, 7 * S), c.lines(1, 7 * S)), (Status::Linked, &[line("Radio", 5)][..]));
        assert_eq!(b.status(1, 7 * S), Status::ShowsAnother);
        assert!([&old, &b, &c].iter().all(|p| !p.events.iter().any(|e| matches!(e, Event::LinesPulled(..)))));
    }

    #[test]
    fn beacons_only_list_a_pc_and_help_to_find_a_member_that_moved() {
        let key = StationKey::new_random();
        let (mut a, mut b) = (pc(1, &key, &[2]), pc(2, &key, &[1]));
        let beacon = Beacon { id: "id2".into(), name: "FAKE".into(), reply: false, adding: true };
        assert_eq!(a.receive(&beacon.encode(), addr(9), 0).len(), 1);
        assert!(a.receive(&Beacon { reply: true, ..beacon }.encode(), addr(9), 0).is_empty());
        assert!(a.receive(&a.link.beacon(false, false).encode(), addr(1), 0).is_empty());
        assert_eq!(a.link.members(), [saved(2)]);
        assert!(a.events.is_empty() && a.link.found().next().unwrap().adding);
        run(&mut [&mut a, &mut b], 0, 2 * S, all);
        assert_eq!((a.status(2, 2 * S), a.link.members()[0].name.as_str()), (Status::Linked, "PC2"));

        // b gets another address and says so.
        b.n = 7;
        let d = b.link.beacon(false, false).encode();
        a.receive(&d, addr(7), 3 * S);
        run(&mut [&mut a, &mut b], 6 * S, 9 * S, all);
        assert_eq!(a.status(2, 9 * S), Status::Linked);
        assert_eq!(a.link.members()[0].address, Some(addr(7)));

        for i in 0..1000 {
            let b = Beacon { id: format!("x{i}"), name: "X".into(), reply: true, adding: false };
            a.link.on_beacon(b, Age::Same, addr(9), 9 * S);
        }
        assert!(a.link.found().count() <= MAX_FOUND);
        a.link.tick(60 * S);
        assert_eq!(a.link.found().count(), 0);
    }

    #[test]
    fn an_older_version_nearby_is_listed_and_not_answered() {
        let mut a = pc(1, &StationKey::new_random(), &[]);
        let old = b"SHKC\x01{\"type\":\"beacon\",\"id\":\"x\",\"name\":\"OLD\",\"reply\":false}";
        assert!(a.receive(old, addr(5), 0).is_empty());
        let f = a.link.found().next().unwrap();
        assert_eq!((f.name.as_str(), f.age), ("OLD", Age::Older));
    }
}
