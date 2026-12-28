//! How a new PC gets the station key by typing a short code.
//!
//! A code of six digits is far too weak to encrypt with: whoever records the messages could try all
//! million of them at home. So the code goes through SPAKE2 (the `spake2` crate), a password
//! authenticated key exchange. Both sides come out with the same strong key if they used the same
//! code, and all that an eavesdropper or impostor gets is one guess per exchange. That key is the
//! pre-shared key of a Noise handshake, which does the rest: its first message proves to the member
//! that the new PC knew the code, its second proves the same the other way round and carries the
//! station key.
//!
//! | message | from | body after the head and the 16-byte number of the exchange          |
//! |---------|------|---------------------------------------------------------------------|
//! | Ask     | new  | SPAKE2 message (33 bytes), id of the new PC                         |
//! | Answer  | host | SPAKE2 message (33 bytes)                                           |
//! | Prove   | new  | Noise message 1, with the name of the new PC                        |
//! | Welcome | host | Noise message 2, with the station key, its name and the members     |
//! | No      | host | one byte: why not. Not protected, it only decides what a user reads |

use std::net::SocketAddr;

use serde::{Deserialize, Serialize};
use snow::HandshakeState;
use spake2::{Ed25519Group, Identity, Password, Spake2};
use zeroize::Zeroizing;

use crate::link::MAX_PCS;
use crate::secure::{StationKey, noise, random_bytes, read, write};
use crate::wire::{self, Kind, good_id, tidy};

pub const CODE_LASTS_NS: u64 = 120_000_000_000;
pub const TRIES: u8 = 3;
const MAX_RUNS: usize = 8;
const REPEAT_NS: u64 = 400_000_000;
const GIVE_UP_NS: u64 = 6_000_000_000;
const NUMBER: usize = 16;
const SPAKE: usize = 33;

type Strong = Zeroizing<[u8; 32]>;

fn message(kind: Kind, number: &[u8; NUMBER], body: &[u8]) -> Vec<u8> {
    wire::message(kind, &[number, body])
}

fn split(body: &[u8]) -> Option<(&[u8; NUMBER], &[u8])> {
    body.split_first_chunk()
}

/// Everything said so far, so that both sides agree on it or fail.
fn prologue(number: &[u8; NUMBER], ask: &[u8], answer: &[u8]) -> Vec<u8> {
    [b"ShackPatch 2 pairing", &number[..], ask, answer].concat()
}

fn identities(new: &str, host: &str) -> (Identity, Identity) {
    (Identity::new(format!("new {new}").as_bytes()), Identity::new(format!("member {host}").as_bytes()))
}

fn finish(s: Spake2<Ed25519Group>, theirs: &[u8]) -> Option<Strong> {
    let key = Zeroizing::new(s.finish(theirs).ok()?);
    Some(Zeroizing::new(key.as_slice().try_into().ok()?))
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedMember {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub address: Option<SocketAddr>,
}

/// What a new PC receives.
#[derive(Clone)]
pub struct Welcome {
    pub key: StationKey,
    pub station: String,
    /// All members, the one that let the new PC in first; that one has no address in it.
    pub members: Vec<SavedMember>,
}

#[derive(Serialize, Deserialize)]
struct Details {
    station: String,
    members: Vec<SavedMember>,
}

impl Welcome {
    fn encode(&self) -> Zeroizing<Vec<u8>> {
        let details = Details { station: self.station.clone(), members: self.members.clone() };
        let json = serde_json::to_vec(&details).expect("writing to memory");
        Zeroizing::new([self.key.bytes(), &json[..]].concat())
    }

    fn decode(b: &[u8]) -> Option<Welcome> {
        let (key, json) = b.split_at_checked(32)?;
        let Details { mut station, mut members } = serde_json::from_slice(json).ok()?;
        tidy(&mut station);
        members.retain(|m| good_id(&m.id));
        members.iter_mut().for_each(|m| tidy(&mut m.name));
        Some(Welcome { key: StationKey::from_bytes(key)?, station, members })
    }
}

/// Why a code did not work. The numbers travel in a No.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Refusal {
    Wrong = 1,
    /// Too many wrong tries.
    Dead = 2,
    /// Too old, used, or there never was one.
    Over = 3,
    NoAnswer = 4,
    /// The station has as many PCs as it can have.
    Full = 5,
}

#[derive(Clone, Debug, PartialEq)]
pub enum HostState {
    Waiting { left_ns: u64, tries_left: u8 },
    Added(String),
    Dead,
    Expired,
}

struct Run {
    number: [u8; NUMBER],
    /// Resent if the new PC asks again.
    answer: Vec<u8>,
    /// Gone after one use: one exchange is one guess.
    ready: Option<(Strong, Vec<u8>)>,
    verdict: Option<Vec<u8>>,
}

/// The member that shows a code.
pub struct Host {
    me: String,
    code: Zeroizing<String>,
    until_ns: u64,
    tries_left: u8,
    added: Option<String>,
    runs: Vec<Run>,
}

/// Six digits, each code as likely as any other.
pub fn random_code() -> String {
    loop {
        let n = u32::from_le_bytes(random_bytes());
        // Above this the low numbers would come up a little more often.
        if n < 4_294_000_000 {
            return format!("{:06}", n % 1_000_000);
        }
    }
}

impl Host {
    pub fn new(me: String, code: String, lasts_ns: u64, now: u64) -> Self {
        let until_ns = now + lasts_ns;
        Host { me, code: Zeroizing::new(code), until_ns, tries_left: TRIES, added: None, runs: vec![] }
    }

    pub fn code(&self) -> &str {
        &self.code
    }

    pub fn state(&self, now: u64) -> HostState {
        if let Some(name) = &self.added {
            HostState::Added(name.clone())
        } else if self.tries_left == 0 {
            HostState::Dead
        } else if now >= self.until_ns {
            HostState::Expired
        } else {
            HostState::Waiting { left_ns: self.until_ns - now, tries_left: self.tries_left }
        }
    }

    pub fn waiting(&self, now: u64) -> bool {
        matches!(self.state(now), HostState::Waiting { .. })
    }

    /// Handles a message of a PC that wants to join, and gives what to send back.
    pub fn on_message(&mut self, kind: Kind, body: &[u8], welcome: &Welcome, now: u64) -> Option<Vec<u8>> {
        let (number, rest) = split(body)?;
        let refusal = match self.state(now) {
            HostState::Waiting { .. } => None,
            HostState::Dead => Some(Refusal::Dead),
            HostState::Added(_) | HostState::Expired => Some(Refusal::Over),
        };
        let run = self.runs.iter().position(|r| r.number == *number);
        match (kind, run) {
            // A repeat, because our answer got lost.
            (Kind::PairProve, Some(i)) if self.runs[i].verdict.is_some() => self.runs[i].verdict.clone(),
            (Kind::PairAsk | Kind::PairProve, _) if refusal.is_some() => {
                refusal.map(|r| message(Kind::PairNo, number, &[r as u8]))
            }
            (Kind::PairAsk, Some(i)) => Some(self.runs[i].answer.clone()),
            (Kind::PairAsk, None) => {
                let (theirs, id) = rest.split_at_checked(SPAKE)?;
                let id = std::str::from_utf8(id).ok().filter(|id| good_id(id))?;
                // Another member may have let one in since this code was made.
                if welcome.members.len() >= MAX_PCS && !welcome.members.iter().any(|m| m.id == id) {
                    return Some(message(Kind::PairNo, number, &[Refusal::Full as u8]));
                }
                let (a, b) = identities(id, &self.me);
                let (state, ours) =
                    Spake2::<Ed25519Group>::start_b(&Password::new(self.code.as_bytes()), &a, &b);
                let strong = finish(state, theirs)?;
                let answer = message(Kind::PairAnswer, number, &ours);
                if self.runs.len() == MAX_RUNS {
                    self.runs.remove(0);
                }
                let ready = Some((strong, prologue(number, rest, &ours)));
                self.runs.push(Run { number: *number, answer: answer.clone(), ready, verdict: None });
                Some(answer)
            }
            (Kind::PairProve, Some(i)) => {
                let (strong, prologue) = self.runs[i].ready.take()?;
                let mut state = noise(&strong, &prologue).build_responder().ok()?;
                let verdict = match read(&mut state, rest) {
                    Some(name) => {
                        let mut name = String::from_utf8_lossy(&name).into_owned();
                        tidy(&mut name);
                        let sealed = write(&mut state, &welcome.encode())?;
                        self.added = Some(name);
                        message(Kind::PairWelcome, number, &sealed)
                    }
                    None => {
                        self.tries_left -= 1;
                        let why = if self.tries_left == 0 { Refusal::Dead } else { Refusal::Wrong };
                        message(Kind::PairNo, number, &[why as u8])
                    }
                };
                self.runs[i].verdict = Some(verdict.clone());
                Some(verdict)
            }
            _ => None,
        }
    }
}

enum Step {
    Asked(Spake2<Ed25519Group>),
    Proved(Box<HandshakeState>),
}

/// The new PC, for one typed code.
pub struct Join {
    pub host: SocketAddr,
    number: [u8; NUMBER],
    name: String,
    /// The body of our Ask, without the number.
    ask: Vec<u8>,
    step: Option<Step>,
    /// Repeated until there is an answer.
    last: Vec<u8>,
    sent_ns: Option<u64>,
    began_ns: u64,
}

impl Join {
    /// `me` and `host_id` are the ids both PCs announce.
    pub fn new(code: &str, me: &str, name: &str, host_id: &str, host: SocketAddr, now: u64) -> Self {
        let (a, b) = identities(me, host_id);
        let (state, ours) = Spake2::<Ed25519Group>::start_a(&Password::new(code.as_bytes()), &a, &b);
        let (number, ask) = (random_bytes(), [&ours[..], me.as_bytes()].concat());
        let last = message(Kind::PairAsk, &number, &ask);
        let step = Some(Step::Asked(state));
        Join { host, number, name: name.into(), ask, step, last, sent_ns: None, began_ns: now }
    }

    /// Something to send now, or the news that nobody answers.
    pub fn tick(&mut self, now: u64) -> Result<Option<Vec<u8>>, Refusal> {
        if now.saturating_sub(self.began_ns) > GIVE_UP_NS {
            return Err(Refusal::NoAnswer);
        }
        let due = self.sent_ns.is_none_or(|t| now.saturating_sub(t) > REPEAT_NS);
        if due {
            self.sent_ns = Some(now);
        }
        Ok(due.then(|| self.last.clone()))
    }

    /// None while it goes on.
    pub fn on_message(&mut self, kind: Kind, body: &[u8]) -> Option<Result<Welcome, Refusal>> {
        let (number, rest) = split(body)?;
        if *number != self.number {
            return None;
        }
        match (kind, self.step.take()) {
            (Kind::PairAnswer, Some(Step::Asked(state))) => {
                let Some(strong) = finish(state, rest) else { return Some(Err(Refusal::NoAnswer)) };
                let prologue = prologue(&self.number, &self.ask, rest);
                let mut state = noise(&strong, &prologue).build_initiator().ok()?;
                self.last = message(Kind::PairProve, &self.number, &write(&mut state, self.name.as_bytes())?);
                self.sent_ns = None;
                self.step = Some(Step::Proved(Box::new(state)));
                None
            }
            (Kind::PairWelcome, Some(Step::Proved(mut state))) => {
                let welcome = read(&mut state, rest).and_then(|b| Welcome::decode(&b));
                self.step = Some(Step::Proved(state));
                welcome.map(Ok)
            }
            (Kind::PairNo, step) => {
                self.step = step;
                Some(Err(match rest {
                    [1] => Refusal::Wrong,
                    [2] => Refusal::Dead,
                    [5] => Refusal::Full,
                    _ => Refusal::Over,
                }))
            }
            (_, step) => {
                self.step = step;
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::Datagram;

    const S: u64 = 1_000_000_000;

    fn welcome() -> Welcome {
        let host = SavedMember { id: "h".into(), name: "HOST".into(), address: None };
        Welcome { key: StationKey::from_bytes(&[9; 32]).unwrap(), station: "PI4XYZ".into(), members: vec![host] }
    }

    fn host() -> Host {
        Host::new("h".into(), "123456".into(), CODE_LASTS_NS, 0)
    }

    fn join(code: &str, now: u64) -> Join {
        Join::new(code, "n", "NEW", "h", ([10, 0, 0, 1], 1).into(), now)
    }

    fn parts(d: &[u8]) -> (Kind, &[u8]) {
        let Datagram::Message(k, b) = wire::read(d) else { panic!() };
        (k, b)
    }

    /// Plays both sides. `lose` says which messages, counted from 0, never arrive.
    fn play(h: &mut Host, j: &mut Join, mut now: u64, lose: impl Fn(usize) -> bool) -> Result<Welcome, Refusal> {
        let mut count = 0;
        let mut lost = || { count += 1; lose(count - 1) };
        loop {
            if let Some(d) = j.tick(now)?
                && !lost()
                && let (kind, body) = parts(&d)
                && let Some(back) = h.on_message(kind, body, &welcome(), now)
                && !lost()
                && let (kind, body) = parts(&back)
                && let Some(end) = j.on_message(kind, body)
            {
                return end;
            }
            now += S / 20;
        }
    }

    #[test]
    fn the_right_code_brings_the_station_key_also_when_messages_get_lost() {
        for lost in 0..16u32 {
            let (mut h, mut j) = (host(), join("123456", 0));
            let w = play(&mut h, &mut j, 0, |i| lost >> i & 1 == 1).ok().unwrap();
            assert_eq!((w.key.bytes(), w.station.as_str(), w.members[0].name.as_str()), (&[9; 32], "PI4XYZ", "HOST"));
            assert_eq!(h.state(S), HostState::Added("NEW".into()));
        }
        // The code is used up.
        let mut h = host();
        play(&mut h, &mut join("123456", 0), 0, |_| false).ok().unwrap();
        assert_eq!(play(&mut h, &mut join("123456", S), S, |_| false).err(), Some(Refusal::Over));
    }

    #[test]
    fn three_wrong_tries_kill_the_code() {
        let mut h = host();
        for left in [2, 1] {
            // Repeats of the same try, because answers got lost, count once.
            assert_eq!(play(&mut h, &mut join("123457", 0), 0, |i| i == 3 || i == 5).err(), Some(Refusal::Wrong));
            assert_eq!(h.state(S), HostState::Waiting { left_ns: CODE_LASTS_NS - S, tries_left: left });
        }
        assert_eq!(play(&mut h, &mut join("", 0), 0, |_| false).err(), Some(Refusal::Dead));
        assert_eq!(h.state(S), HostState::Dead);
        // Now even the right one is refused.
        assert_eq!(play(&mut h, &mut join("123456", 0), 0, |_| false).err(), Some(Refusal::Dead));
    }

    #[test]
    fn an_old_code_is_refused_also_halfway() {
        let mut h = host();
        let at = CODE_LASTS_NS;
        assert_eq!(play(&mut h, &mut join("123456", at), at, |_| false).err(), Some(Refusal::Over));
        assert_eq!(h.state(at), HostState::Expired);
        let (mut h, mut j) = (host(), join("123456", at - 1));
        let d = j.tick(at - 1).unwrap().unwrap();
        let (kind, body) = parts(&d);
        let back = h.on_message(kind, body, &welcome(), at - 1).unwrap();
        let (kind, body) = parts(&back);
        assert!(j.on_message(kind, body).is_none());
        assert_eq!(play(&mut h, &mut j, at, |_| false).err(), Some(Refusal::Over));
    }

    #[test]
    fn one_exchange_is_one_guess() {
        let mut h = host();
        let mut j = join("000000", 0);
        let d = j.tick(0).unwrap().unwrap();
        let answer = h.on_message(Kind::PairAsk, parts(&d).1, &welcome(), 0).unwrap();
        j.on_message(Kind::PairAnswer, parts(&answer).1);
        let wrong = j.tick(0).unwrap().unwrap();
        // Hammering on the same exchange gives the same answer and no new guess.
        for _ in 0..50 {
            let no = h.on_message(Kind::PairProve, parts(&wrong).1, &welcome(), 0).unwrap();
            assert_eq!(parts(&no).0, Kind::PairNo);
        }
        assert_eq!(h.state(0), HostState::Waiting { left_ns: CODE_LASTS_NS, tries_left: 2 });
        // Asking without ever proving gives nothing to test a guess with, and costs no try.
        for _ in 0..50 {
            let d = join("000000", 0).tick(0).unwrap().unwrap();
            h.on_message(Kind::PairAsk, parts(&d).1, &welcome(), 0).unwrap();
        }
        assert!(h.runs.len() <= MAX_RUNS && h.waiting(0));
    }

    #[test]
    fn an_impostor_and_silence_do_not_get_a_pc_in() {
        // Somebody else shows up as the host without knowing the code.
        let mut fake = Host::new("h".into(), "654321".into(), CODE_LASTS_NS, 0);
        let mut j = join("123456", 0);
        assert!(play(&mut fake, &mut j, 0, |_| false).is_err());
        // An invented welcome changes nothing.
        let mut j = join("123456", 0);
        let mut h = host();
        let d = j.tick(0).unwrap().unwrap();
        let answer = h.on_message(Kind::PairAsk, parts(&d).1, &welcome(), 0).unwrap();
        j.on_message(Kind::PairAnswer, parts(&answer).1);
        let forged = message(Kind::PairWelcome, &j.number, &[5; 200]);
        assert!(j.on_message(Kind::PairWelcome, parts(&forged).1).is_none());
        assert!(play(&mut h, &mut j, 0, |_| false).is_ok(), "and the real one still works");
        assert_eq!(play(&mut host(), &mut join("123456", 0), 0, |_| true).err(), Some(Refusal::NoAnswer));
        // Junk is harmless.
        for n in 0..80 {
            for kind in [Kind::PairAsk, Kind::PairAnswer, Kind::PairProve, Kind::PairWelcome] {
                h.on_message(kind, &vec![3; n], &welcome(), 0);
                j.on_message(kind, &vec![3; n]);
            }
        }
    }

    #[test]
    fn a_full_station_takes_no_new_pc_but_an_old_one_may_come_back() {
        let mut full = welcome();
        full.members = (0..MAX_PCS).map(|i| SavedMember { id: format!("m{i}"), name: String::new(), address: None }).collect();
        let ask = |h: &mut Host, j: &mut Join, w: &Welcome| {
            let answer = h.on_message(Kind::PairAsk, parts(&j.tick(0).unwrap().unwrap()).1, w, 0).unwrap();
            let (kind, body) = parts(&answer);
            (kind, j.on_message(kind, body).and_then(Result::err))
        };
        assert_eq!(ask(&mut host(), &mut join("123456", 0), &full), (Kind::PairNo, Some(Refusal::Full)));
        full.members[3].id = "n".into();
        assert_eq!(ask(&mut host(), &mut join("123456", 0), &full), (Kind::PairAnswer, None));
    }

    #[test]
    fn an_id_that_is_far_too_long_is_refused_and_harms_nobody() {
        let mut h = host();
        for id in ["n".repeat(60_000), String::new()] {
            let mut j = Join::new("123456", &id, "NEW", "h", ([10, 0, 0, 1], 1).into(), 0);
            assert!(h.on_message(Kind::PairAsk, parts(&j.tick(0).unwrap().unwrap()).1, &welcome(), 0).is_none());
        }
        // Even if one was on the list, there is no answer and no panic, and the code still works.
        let mut wild = welcome();
        wild.members.push(SavedMember { id: "x".repeat(66_000), name: "X".into(), address: None });
        let mut j = join("123456", 0);
        for _ in 0..2 {
            let d = j.tick(S).unwrap().unwrap();
            if let Some(answer) = h.on_message(parts(&d).0, parts(&d).1, &wild, 0) {
                assert!(j.on_message(parts(&answer).0, parts(&answer).1).is_none());
            }
        }
        assert!(h.waiting(0));
        assert!(play(&mut h, &mut join("123456", 0), 0, |_| false).is_ok());
    }

    #[test]
    fn codes_have_six_digits() {
        let codes: std::collections::HashSet<_> = (0..200).map(|_| random_code()).collect();
        assert!(codes.len() > 190 && codes.iter().all(|c| c.len() == 6 && c.parse::<u32>().is_ok()));
    }
}
