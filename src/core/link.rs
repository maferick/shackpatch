//! The link between two PCs: who is on the network, which one is chosen, whether both sides hear
//! each other, and which lines the other side offers. Pure bookkeeping; the caller owns the
//! socket and passes the time in.

use std::collections::BTreeMap;
use std::net::SocketAddr;

use crate::control::{Line, Message, REVISION};

const LOST_AFTER_NS: u64 = 3_000_000_000;
const FORGET_AFTER_NS: u64 = 25_000_000_000;

#[derive(Clone, Debug, PartialEq)]
pub struct Peer {
    /// Unknown for an address typed by hand until that PC answers.
    pub id: Option<String>,
    pub name: Option<String>,
    pub addr: SocketAddr,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub id: String,
    pub name: String,
    pub addr: SocketAddr,
    last_ns: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    NoPeer,
    /// Nothing heard from the chosen PC.
    Looking,
    /// The chosen PC is running but is not linked to this one.
    NotLinkedBack,
    /// It talks to this PC but reports hearing nothing back.
    CannotHearUs,
    Linked,
}

#[derive(Debug, PartialEq)]
pub enum Event {
    /// Send this straight back to where the message came from.
    Reply(Message),
    /// The chosen peer is new, or its name or address changed; worth saving.
    PeerChanged,
    /// The other side pulled these lines on purpose.
    LinesPulled(Vec<String>),
    /// The chosen PC closed ShackPatch or unlinked.
    Left,
}

pub struct Link {
    pub id: String,
    pub name: String,
    /// With no peer chosen, link to the first PC that chooses this one.
    pub auto_accept: bool,
    peer: Option<Peer>,
    found: BTreeMap<String, Found>,
    hello_ns: Option<u64>,
    alive_ns: Option<u64>,
    hears_us: bool,
    lines: Vec<Line>,
    /// Labels the other PC still has on one of its boards, but not on the one in use.
    resting: Vec<String>,
}

impl Link {
    pub fn new(id: String, name: String, peer: Option<Peer>, auto_accept: bool) -> Self {
        Link {
            id,
            name,
            auto_accept,
            peer,
            found: BTreeMap::new(),
            hello_ns: None,
            alive_ns: None,
            hears_us: false,
            lines: vec![],
            resting: vec![],
        }
    }

    pub fn peer(&self) -> Option<&Peer> {
        self.peer.as_ref()
    }

    pub fn set_peer(&mut self, peer: Option<Peer>) {
        self.peer = peer;
        self.hello_ns = None;
        self.alive_ns = None;
        self.hears_us = false;
        self.lines.clear();
        self.resting.clear();
    }

    pub fn found(&self) -> impl Iterator<Item = &Found> {
        self.found.values()
    }

    fn fresh(at: Option<u64>, now: u64) -> bool {
        at.is_some_and(|t| now.saturating_sub(t) < LOST_AFTER_NS)
    }

    pub fn status(&self, now: u64) -> Status {
        if self.peer.is_none() {
            Status::NoPeer
        } else if Self::fresh(self.hello_ns, now) {
            if self.hears_us { Status::Linked } else { Status::CannotHearUs }
        } else if Self::fresh(self.alive_ns, now) {
            Status::NotLinkedBack
        } else {
            Status::Looking
        }
    }

    /// Lines the other PC offers right now.
    pub fn lines(&self, now: u64) -> &[Line] {
        if Self::fresh(self.hello_ns, now) { &self.lines } else { &[] }
    }

    pub fn resting(&self) -> &[String] {
        &self.resting
    }

    /// The lines it last offered, also when its messages have stopped for a moment.
    pub fn last_lines(&self) -> &[Line] {
        &self.lines
    }

    pub fn hello(&self, lines: Vec<Line>, resting: Vec<String>, now: u64) -> Message {
        let hears = self.peer.as_ref().filter(|_| Self::fresh(self.hello_ns, now));
        Message::Hello {
            id: self.id.clone(),
            name: self.name.clone(),
            hears: hears.and_then(|p| p.id.clone()),
            lines,
            resting,
            rev: REVISION,
        }
    }

    pub fn beacon(&self, reply: bool) -> Message {
        Message::Beacon { id: self.id.clone(), name: self.name.clone(), reply }
    }

    /// Drops PCs that have been silent for a while.
    pub fn tick(&mut self, now: u64) {
        self.found.retain(|_, f| now.saturating_sub(f.last_ns) < FORGET_AFTER_NS);
    }

    pub fn on_message(&mut self, msg: Message, from: SocketAddr, now: u64) -> Vec<Event> {
        let mut events = vec![];
        match msg {
            Message::Beacon { id, .. } | Message::Hello { id, .. } | Message::Bye { id }
                if id == self.id => {}
            Message::Beacon { id, name, reply } => {
                if !reply {
                    events.push(Event::Reply(self.beacon(true)));
                }
                if self.is_peer(&id, from) {
                    self.alive_ns = Some(now);
                    // While the hellos flow they say best where the other PC is.
                    if !Self::fresh(self.hello_ns, now) {
                        self.learn(&id, &name, from, &mut events);
                    }
                }
                self.found.insert(id.clone(), Found { id, name, addr: from, last_ns: now });
            }
            Message::Hello { id, name, hears, lines, resting, .. } => {
                let found = Found { id: id.clone(), name: name.clone(), addr: from, last_ns: now };
                self.found.insert(id.clone(), found);
                if self.peer.is_none() && self.auto_accept {
                    self.set_peer(Some(Peer {
                        id: Some(id.clone()),
                        name: Some(name.clone()),
                        addr: from,
                    }));
                    events.push(Event::PeerChanged);
                }
                if !self.is_peer(&id, from) {
                    // Shows the sender that this PC is on, just not linked to it.
                    events.push(Event::Reply(self.beacon(true)));
                    return events;
                }
                self.learn(&id, &name, from, &mut events);
                self.hello_ns = Some(now);
                self.hears_us = hears.as_ref() == Some(&self.id);
                let pulled: Vec<String> = self
                    .lines
                    .iter()
                    .map(|l| &l.label)
                    .filter(|old| !lines.iter().any(|l| l.label == **old) && !resting.contains(old))
                    .cloned()
                    .collect();
                if !pulled.is_empty() {
                    events.push(Event::LinesPulled(pulled));
                }
                self.lines = lines;
                self.resting = resting;
            }
            Message::Bye { id } => {
                self.found.remove(&id);
                if self.is_peer(&id, from) {
                    self.hello_ns = None;
                    self.alive_ns = None;
                    self.hears_us = false;
                    events.push(Event::Left);
                }
            }
        }
        events
    }

    fn is_peer(&self, id: &str, from: SocketAddr) -> bool {
        self.peer.as_ref().is_some_and(|p| match &p.id {
            Some(known) => known == id,
            None => p.addr == from,
        })
    }

    fn learn(&mut self, id: &str, name: &str, addr: SocketAddr, events: &mut Vec<Event>) {
        let now = Peer { id: Some(id.into()), name: Some(name.into()), addr };
        if self.peer.as_ref() != Some(&now) {
            self.peer = Some(now);
            events.push(Event::PeerChanged);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: u64 = 1_000_000_000;

    fn addr(n: u8) -> SocketAddr {
        SocketAddr::from(([10, 0, 0, n], 47000))
    }

    fn link(n: u8, peer: Option<u8>) -> Link {
        let peer = peer.map(|p| Peer { id: None, name: None, addr: addr(p) });
        Link::new(format!("id{n}"), format!("PC{n}"), peer, true)
    }

    fn line(label: &str, stream: u32) -> Line {
        Line { label: label.into(), stream, ..Line::default() }
    }

    /// Both sides exchange hellos once.
    fn exchange(a: &mut Link, b: &mut Link, a_lines: &[Line], now: u64) -> Vec<Event> {
        let events = b.on_message(a.hello(a_lines.to_vec(), vec![], now), addr(1), now);
        if b.peer().is_some() {
            a.on_message(b.hello(vec![], vec![], now), addr(2), now);
        }
        events
    }

    #[test]
    fn choosing_on_one_side_links_both_and_lines_appear() {
        let (mut a, mut b) = (link(1, Some(2)), link(2, None));
        assert_eq!((a.status(0), b.status(0)), (Status::Looking, Status::NoPeer));
        exchange(&mut a, &mut b, &[line("Radio", 5)], S);
        exchange(&mut a, &mut b, &[line("Radio", 5)], S);
        assert_eq!((a.status(S), b.status(S)), (Status::Linked, Status::Linked));
        assert_eq!(b.lines(S), [line("Radio", 5)]);
        assert_eq!((b.last_lines()[0].stream, b.last_lines()[0].label.as_str()), (5, "Radio"));
        assert_eq!(a.peer().unwrap().name.as_deref(), Some("PC2"));
    }

    #[test]
    fn pulled_line_is_reported_but_silence_is_not() {
        let (mut a, mut b) = (link(1, Some(2)), link(2, None));
        exchange(&mut a, &mut b, &[line("Radio", 5), line("Tone", 6)], 0);
        let events = exchange(&mut a, &mut b, &[line("Tone", 6)], S);
        assert_eq!(events, [Event::LinesPulled(vec!["Radio".into()])]);
        // The other PC vanishes: its lines are gone, but nothing was pulled.
        assert_eq!(b.lines(9 * S), []);
        assert_eq!(b.status(9 * S), Status::Looking);
        // It restarts with a new stream id: same line, nothing pulled.
        assert!(exchange(&mut a, &mut b, &[line("Tone", 9)], 10 * S).is_empty());
        assert!(b.last_lines().iter().any(|l| l.stream == 9 && l.label == "Tone"));
    }

    #[test]
    fn a_resting_line_is_gone_but_not_pulled() {
        let (mut a, mut b) = (link(1, Some(2)), link(2, None));
        exchange(&mut a, &mut b, &[line("Radio", 5)], 0);
        let events = b.on_message(a.hello(vec![], vec!["Radio".into()], 1), addr(1), 1);
        assert_eq!(events, []);
        assert_eq!((b.lines(1), b.resting()), (&[][..], &["Radio".to_string()][..]));
    }

    #[test]
    fn bye_ends_the_link_at_once_but_keeps_the_choice() {
        let (mut a, mut b) = (link(1, Some(2)), link(2, None));
        exchange(&mut a, &mut b, &[], 0);
        let events = b.on_message(Message::Bye { id: "id1".into() }, addr(1), 1);
        assert_eq!(events, [Event::Left]);
        assert_eq!(b.status(1), Status::Looking);
        assert!(b.peer().is_some());
    }

    #[test]
    fn one_way_network_is_recognised() {
        let (mut a, mut b) = (link(1, Some(2)), link(2, Some(1)));
        // b's messages reach a, a's do not reach b.
        a.on_message(b.hello(vec![], vec![], 0), addr(2), 0);
        assert_eq!(a.status(0), Status::CannotHearUs);
        assert_eq!(b.status(0), Status::Looking);
        b.on_message(a.hello(vec![], vec![], 0), addr(1), 0);
        assert_eq!(b.status(0), Status::Linked);
    }

    #[test]
    fn a_third_pc_cannot_take_over() {
        let (mut a, mut b) = (link(1, Some(2)), link(2, None));
        exchange(&mut a, &mut b, &[line("Radio", 5)], 0);
        let mut c = link(3, Some(2));
        let events = b.on_message(c.hello(vec![line("Evil", 5)], vec![], 0), addr(3), 0);
        let [Event::Reply(reply)] = &events[..] else { panic!("{events:?}") };
        assert_eq!(b.lines(0), [line("Radio", 5)]);
        c.on_message(reply.clone(), addr(2), 0);
        assert_eq!(c.status(0), Status::NotLinkedBack);
    }

    #[test]
    fn beacons_are_answered_once_and_follow_a_changed_address() {
        let (a, mut b) = (link(1, None), link(2, Some(1)));
        let events = b.on_message(a.beacon(false), addr(1), 0);
        assert_eq!(events[0], Event::Reply(b.beacon(true)));
        assert!(b.on_message(a.beacon(true), addr(1), 0).is_empty());
        assert_eq!(b.found().count(), 1);
        assert_eq!(b.on_message(a.beacon(true), addr(9), S), [Event::PeerChanged]);
        assert_eq!(b.peer().unwrap().addr, addr(9));
        assert!(b.on_message(b.beacon(false), addr(2), 0).is_empty());
        b.tick(60 * S);
        assert_eq!(b.found().count(), 0);
    }

    #[test]
    fn unlinked_on_purpose_stays_unlinked() {
        let (mut a, mut b) = (link(1, Some(2)), link(2, None));
        b.auto_accept = false;
        exchange(&mut a, &mut b, &[], 0);
        assert_eq!(b.status(0), Status::NoPeer);
    }
}
