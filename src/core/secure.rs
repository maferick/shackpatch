//! Protected sessions between two members of a station.
//!
//! All the cryptography is the Noise protocol, by the `snow` crate. Two members that hold the same
//! station key run `Noise_NNpsk0_25519_ChaChaPoly_SHA256`: one message each way, with the station
//! key as pre-shared key. The first message can only be made with the station key, so strangers are
//! turned away before anything else happens. Both sides add a fresh random key pair, so every
//! session has its own keys, and the station key alone does not open recorded traffic.
//!
//! After that, each datagram carries its own counter, which is the Noise nonce. That is Noise's
//! documented way for transports that lose and reorder. A counter starts at 0 with a session's
//! new keys and only goes up, so a nonce is never used twice, also not after a restart.
//!
//! A sealed datagram, after the head:
//!
//! | offset | type | field                                                          |
//! |--------|------|----------------------------------------------------------------|
//! | 6      | u32  | number of the session, chosen by the receiver                  |
//! | 10     | u64  | counter                                                        |
//! | 18     |      | ciphertext, then a 16-byte tag that also covers bytes 0 to 17  |

use std::collections::{BTreeMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use snow::{Builder, HandshakeState, StatelessTransportState};
use zeroize::Zeroizing;

use crate::control::CONTROL;
use crate::wire::{self, HEAD, Kind};

const PATTERN: &str = "Noise_NNpsk0_25519_ChaChaPoly_SHA256";
const PROLOGUE: &[u8] = b"ShackPatch 2 session";
const SEALED_HEAD: usize = HEAD + 12;
/// What sealing adds to a message.
pub const OVERHEAD: usize = SEALED_HEAD + 16;
const ATTEMPT_LASTS_NS: u64 = 10_000_000_000;
const MAX_WAITING: usize = 4;
const MAX_CONFIRMED: usize = 2;
const MAX_REMEMBERED: usize = 65_536;
/// How many PCs that are not on the list of members may have sessions. A new one needs a moment to get
/// on it.
const MAX_UNKNOWN: usize = 4;
/// A session through which no message has come for so long is over. Members send two a second.
pub const SESSION_LASTS_NS: u64 = 10_000_000_000;
/// Sound that was made before a message that came this long ago was held back on purpose.
const HELD_BACK_NS: u64 = 2_000_000_000;

pub fn random_bytes<const N: usize>() -> [u8; N] {
    let mut b = [0; N];
    getrandom::fill(&mut b).expect("Windows gives random numbers");
    b
}

/// The secret that makes a PC a member. Cleared from memory when dropped.
#[derive(Clone)]
pub struct StationKey(Zeroizing<[u8; 32]>);

impl StationKey {
    pub fn new_random() -> Self {
        StationKey(Zeroizing::new(random_bytes()))
    }

    pub fn from_bytes(b: &[u8]) -> Option<Self> {
        Some(StationKey(Zeroizing::new(b.try_into().ok()?)))
    }

    pub fn bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

pub(crate) fn noise<'a>(psk: &'a [u8; 32], prologue: &'a [u8]) -> Builder<'a> {
    let b = Builder::new(PATTERN.parse().expect("a valid pattern"));
    b.psk(0, psk).and_then(|b| b.prologue(prologue)).expect("each is set once")
}

/// None if it does not fit in a datagram.
pub(crate) fn write(state: &mut HandshakeState, payload: &[u8]) -> Option<Vec<u8>> {
    let mut out = vec![0; payload.len() + 48];
    let n = state.write_message(payload, &mut out).ok()?;
    out.truncate(n);
    Some(out)
}

/// None, with the state unchanged, if this was not made with the right key.
pub(crate) fn read(state: &mut HandshakeState, message: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
    let mut out = Zeroizing::new(vec![0; message.len()]);
    let n = state.read_message(message, &mut out).ok()?;
    out.truncate(n);
    Some(out)
}

const WORDS: usize = 64;

/// Remembers which counters have been used, for the last 4032 or more. Older ones are refused.
struct Window {
    /// One past the highest counter accepted.
    next: u64,
    /// One bit per counter, used as a ring of words.
    bits: [u64; WORDS],
    /// Sound with a lower counter is too old to play.
    floor: u64,
    /// The counter of a message, and when it came. Some time later it becomes the floor.
    mark: (u64, u64),
}

impl Default for Window {
    fn default() -> Self {
        Window { next: 0, bits: [0; WORDS], floor: 0, mark: (0, 0) }
    }
}

impl Window {
    fn place(counter: u64) -> (usize, u64) {
        ((counter / 64) as usize % WORDS, 1 << (counter % 64))
    }

    fn is_new(&self, counter: u64) -> bool {
        if counter >= self.next {
            return true;
        }
        // The word that holds the newest counter wipes the oldest word, so one fewer counts.
        let newest_word = (self.next - 1) / 64;
        let (word, bit) = Self::place(counter);
        newest_word - counter / 64 < WORDS as u64 && self.bits[word] & bit == 0
    }

    fn accept(&mut self, counter: u64) {
        if counter >= self.next {
            let first = self.next.div_ceil(64);
            for w in (first..=counter / 64).rev().take(WORDS) {
                self.bits[w as usize % WORDS] = 0;
            }
            self.next = counter + 1;
        }
        let (word, bit) = Self::place(counter);
        self.bits[word] |= bit;
    }

    /// A message came, which nobody can have made earlier than the sound with lower counters. On a
    /// normal network the sound is there long before the time is up.
    fn message(&mut self, counter: u64, now: u64) {
        if now.saturating_sub(self.mark.1) >= HELD_BACK_NS {
            self.floor = self.floor.max(self.mark.0);
            self.mark = (counter, now);
        }
    }
}

/// One set of keys shared with one member.
pub struct Session {
    pub member: String,
    /// What the other side writes in the datagrams it sends here.
    number: u32,
    theirs: u32,
    state: StatelessTransportState,
    next: AtomicU64,
    /// Only the receiving thread uses it, so nobody ever waits for this lock.
    window: Mutex<Window>,
}

impl Session {
    fn new(member: String, number: u32, theirs: u32, state: HandshakeState) -> Option<Arc<Session>> {
        let state = state.into_stateless_transport_mode().ok()?;
        Some(Arc::new(Session { member, number, theirs, state, next: AtomicU64::new(0), window: Mutex::default() }))
    }

    /// Writes the protected datagram to `out` and returns its length. None if it does not fit.
    /// Several threads may call this at once; each call takes the next counter.
    pub fn seal(&self, plain: &[u8], out: &mut [u8]) -> Option<usize> {
        let counter = self.next.fetch_add(1, Relaxed);
        let (head, body) = out.split_at_mut_checked(SEALED_HEAD)?;
        head[..HEAD].copy_from_slice(&wire::head(Kind::Sealed));
        head[HEAD..HEAD + 4].copy_from_slice(&self.theirs.to_le_bytes());
        head[HEAD + 4..].copy_from_slice(&counter.to_le_bytes());
        let n = self.state.write_message_with_additional_data(counter, head, plain, body).ok()?;
        Some(SEALED_HEAD + n)
    }

    /// Opens a datagram that `find` matched to this session. None if it was tampered with, made by
    /// somebody else, or seen before.
    fn open(&self, datagram: &[u8], out: &mut [u8], now: u64) -> Option<usize> {
        let (head, body) = datagram.split_at_checked(SEALED_HEAD)?;
        let counter = u64::from_le_bytes(head[HEAD + 4..].try_into().ok()?);
        let mut window = self.window.lock().unwrap();
        if !window.is_new(counter) {
            return None;
        }
        let n = self.state.read_message_with_additional_data(counter, head, body, out).ok()?;
        window.accept(counter);
        if out[..n].first() == Some(&CONTROL) {
            window.message(counter, now);
        } else if counter < window.floor {
            return None;
        }
        Some(n)
    }
}

/// Opens a sealed datagram with whichever session it belongs to.
pub fn open<'a>(sessions: &'a [Arc<Session>], datagram: &[u8], out: &mut [u8], now: u64) -> Option<(&'a Arc<Session>, usize)> {
    let number = u32::from_le_bytes(datagram.get(HEAD..HEAD + 4)?.try_into().ok()?);
    let s = sessions.iter().find(|s| s.number == number)?;
    Some((s, s.open(datagram, out, now)?))
}

/// The protected part of the first message.
#[derive(Serialize, Deserialize)]
struct Start {
    from: String,
    to: String,
    number: u32,
}

/// The protected part of the second.
#[derive(Serialize, Deserialize)]
struct Answer {
    from: String,
    number: u32,
}

struct Attempt {
    number: u32,
    to: String,
    state: HandshakeState,
    at: u64,
}

struct Held {
    session: Arc<Session>,
    /// The other side has shown that it is there now, so this was not started by a recording.
    confirmed: bool,
    /// When it was made, or when a message last came through it.
    heard_ns: u64,
}

/// All sessions of this PC, and the ones being set up.
pub struct Sessions {
    key: StationKey,
    me: String,
    attempts: Vec<Attempt>,
    /// The one-time keys of first messages seen in this run. A recording gets no second answer.
    answered: HashSet<[u8; 32]>,
    held: BTreeMap<String, Vec<Held>>,
}

impl Sessions {
    pub fn new(key: StationKey, me: String) -> Self {
        Sessions { key, me, attempts: vec![], answered: HashSet::new(), held: BTreeMap::new() }
    }

    pub fn key(&self) -> &StationKey {
        &self.key
    }

    fn free_number(&self) -> u32 {
        loop {
            let n = u32::from_le_bytes(random_bytes());
            let held = self.held.values().flatten().any(|h| h.session.number == n);
            if !held && !self.attempts.iter().any(|a| a.number == n) {
                return n;
            }
        }
    }

    /// The first message of a new session with this member.
    pub fn start(&mut self, to: &str, now: u64) -> Option<Vec<u8>> {
        self.attempts.retain(|a| now.saturating_sub(a.at) < ATTEMPT_LASTS_NS);
        let number = self.free_number();
        let mut state = noise(self.key.bytes(), PROLOGUE).build_initiator().expect("a complete builder");
        let hello = Start { from: self.me.clone(), to: to.into(), number };
        let m = write(&mut state, &serde_json::to_vec(&hello).expect("writing to memory"))?;
        self.attempts.push(Attempt { number, to: to.into(), state, at: now });
        Some(wire::message(Kind::Start, &[&m]))
    }

    /// Somebody's first message. If it was made with our station key and is not a repeat, gives the
    /// id of the member and the answer. The session counts once that member uses it. `known` tells who
    /// is on the list of members.
    pub fn on_start(&mut self, body: &[u8], now: u64, known: impl Fn(&str) -> bool) -> Option<(String, Vec<u8>)> {
        let mut state = noise(self.key.bytes(), PROLOGUE).build_responder().ok()?;
        let hello: Start = serde_json::from_slice(&read(&mut state, body)?).ok()?;
        let one_time: [u8; 32] = body[..32].try_into().ok()?;
        if hello.to != self.me || hello.from == self.me || !wire::good_id(&hello.from) || self.answered.contains(&one_time) {
            return None;
        }
        if self.answered.len() >= MAX_REMEMBERED {
            self.answered.clear();
        }
        self.answered.insert(one_time);
        let number = self.free_number();
        let answer = Answer { from: self.me.clone(), number };
        let m = write(&mut state, &serde_json::to_vec(&answer).expect("writing to memory"))?;
        let session = Session::new(hello.from.clone(), number, hello.number, state)?;
        if !known(&hello.from) && !self.held.contains_key(&hello.from) {
            self.make_room(known);
        }
        self.hold(session, false, now);
        Some((hello.from, wire::message(Kind::Answer, &[&hello.number.to_le_bytes(), &m])))
    }

    /// The answer to our first message. Gives the id of the member that is now linked.
    pub fn on_answer(&mut self, body: &[u8], now: u64) -> Option<String> {
        let (number, m) = body.split_at_checked(4)?;
        let number = u32::from_le_bytes(number.try_into().ok()?);
        let i = self.attempts.iter().position(|a| a.number == number)?;
        // A forged answer leaves the attempt as it was, so the real one can still come.
        let answer: Answer = serde_json::from_slice(&read(&mut self.attempts[i].state, m)?).ok()?;
        let a = self.attempts.swap_remove(i);
        if answer.from != a.to {
            return None;
        }
        // Enough to be sure: nobody without the station key can answer a one-time key of ours.
        self.hold(Session::new(a.to.clone(), number, answer.number, a.state)?, true, now);
        Some(a.to)
    }

    /// One key holder can call itself by any number of names. Only the latest few that are not on the
    /// list keep their sessions, and members never lose theirs to them.
    fn make_room(&mut self, known: impl Fn(&str) -> bool) {
        let heard = |held: &[Held]| held.iter().map(|h| h.heard_ns).max();
        let mut unknown: Vec<_> = self.held.iter().filter(|(id, _)| !known(id)).map(|(id, h)| (heard(h), id.clone())).collect();
        unknown.sort();
        for (_, id) in unknown.iter().take((unknown.len() + 1).saturating_sub(MAX_UNKNOWN)) {
            self.held.remove(id);
        }
    }

    /// Ends the sessions that nobody uses any more.
    pub fn expire(&mut self, now: u64) {
        self.held.retain(|_, held| {
            held.retain(|h| now.saturating_sub(h.heard_ns) < SESSION_LASTS_NS);
            !held.is_empty()
        });
    }

    fn hold(&mut self, session: Arc<Session>, confirmed: bool, now: u64) {
        let held = self.held.entry(session.member.clone()).or_default();
        held.push(Held { session, confirmed, heard_ns: now });
        // The oldest go. The one before the newest stays, because both PCs may have started one
        // at the same moment.
        for (kind, max) in [(false, MAX_WAITING), (true, MAX_CONFIRMED)] {
            while held.iter().filter(|h| h.confirmed == kind).count() > max {
                let oldest = held.iter().position(|h| h.confirmed == kind).expect("counted");
                held.remove(oldest);
            }
        }
    }

    /// Something arrived through this session, so it is real. False if it was dropped meanwhile.
    pub fn confirm(&mut self, session: &Arc<Session>, now: u64) -> bool {
        let Some(held) = self.held.get_mut(&session.member) else { return false };
        let Some(i) = held.iter().position(|h| Arc::ptr_eq(&h.session, session)) else { return false };
        held[i].heard_ns = now;
        if !held[i].confirmed {
            let h = held.remove(i);
            self.hold(h.session, true, now);
        }
        true
    }

    /// The session to send through.
    pub fn current(&self, member: &str) -> Option<&Arc<Session>> {
        self.held.get(member)?.iter().rfind(|h| h.confirmed).map(|h| &h.session)
    }

    /// Every session that may be received through.
    pub fn all(&self) -> Vec<Arc<Session>> {
        self.held.values().flatten().map(|h| h.session.clone()).collect()
    }

    pub fn forget(&mut self, member: &str) {
        self.held.remove(member);
        self.attempts.retain(|a| a.to != member);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pc(id: &str, key: &StationKey) -> Sessions {
        Sessions::new(key.clone(), id.into())
    }

    fn nobody(_: &str) -> bool {
        false
    }

    fn body(datagram: &[u8]) -> &[u8] {
        &datagram[HEAD..]
    }

    /// Runs the two messages and returns them.
    fn link(a: &mut Sessions, b: &mut Sessions) -> [Vec<u8>; 2] {
        let first = a.start(&b.me, 0).unwrap();
        let (from, second) = b.on_start(body(&first), 0, nobody).unwrap();
        assert_eq!(from, a.me);
        assert_eq!(a.on_answer(body(&second), 0), Some(b.me.clone()));
        [first, second]
    }

    fn seal(from: &Sessions, to: &Sessions, text: &str) -> Vec<u8> {
        let mut out = vec![0; 200];
        let n = from.current(&to.me).unwrap().seal(text.as_bytes(), &mut out).unwrap();
        out.truncate(n);
        out
    }

    fn receive(at: &mut Sessions, datagram: &[u8]) -> Option<String> {
        let (all, mut out) = (at.all(), vec![0; 200]);
        let (s, n) = super::open(&all, datagram, &mut out, 0)?;
        assert!(at.confirm(s, 0));
        Some(String::from_utf8(out[..n].to_vec()).unwrap())
    }

    #[test]
    fn members_talk_both_ways_and_nothing_is_readable() {
        let key = StationKey::new_random();
        let (mut a, mut b) = (pc("a", &key), pc("b", &key));
        let [first, _] = link(&mut a, &mut b);
        assert!(!first.windows(4).any(|w| w == b"from"));
        // The answering side waits until it knows this is not a recording.
        assert!(b.current("a").is_none());
        let d = seal(&a, &b, "CQ CQ");
        assert!(!d.windows(2).any(|w| w == b"CQ"));
        assert_eq!(receive(&mut b, &d).as_deref(), Some("CQ CQ"));
        let d = seal(&b, &a, "QRZ?");
        assert_eq!(receive(&mut a, &d).as_deref(), Some("QRZ?"));
        // What a sent does not work as if b had sent it.
        let d = seal(&a, &b, "x");
        assert_eq!(receive(&mut a, &d), None);
    }

    #[test]
    fn another_key_gets_no_answer() {
        let (mut a, mut b) = (pc("a", &StationKey::new_random()), pc("b", &StationKey::new_random()));
        assert!(b.on_start(body(&a.start("b", 0).unwrap()), 0, nobody).is_none());
        assert!(b.all().is_empty());
        for junk in [&b""[..], &[0; 31], &[0; 32], &[7; 200]] {
            assert!(b.on_start(junk, 0, nobody).is_none() && a.on_answer(junk, 0).is_none());
        }
    }

    #[test]
    fn a_first_message_for_somebody_else_or_from_ourselves_is_ignored() {
        let key = StationKey::new_random();
        let (mut a, mut c) = (pc("a", &key), pc("c", &key));
        let first = a.start("b", 0).unwrap();
        assert!(c.on_start(body(&first), 0, nobody).is_none());
        assert!(a.on_start(body(&first), 0, nobody).is_none());
        let mut same = pc("a", &key);
        assert!(same.on_start(body(&a.start("a", 0).unwrap()), 0, nobody).is_none());
    }

    #[test]
    fn a_forged_answer_does_not_spoil_the_real_one() {
        let key = StationKey::new_random();
        let (mut a, mut b) = (pc("a", &key), pc("b", &key));
        let (_, answer) = b.on_start(body(&a.start("b", 0).unwrap()), 0, nobody).unwrap();
        for i in HEAD + 4..answer.len() {
            let mut bad = answer.clone();
            bad[i] ^= 1;
            assert_eq!(a.on_answer(body(&bad), 0), None);
        }
        assert_eq!(a.on_answer(body(&answer), 0), Some("b".into()));
        assert_eq!(a.on_answer(body(&answer), 0), None);
    }

    #[test]
    fn any_changed_byte_makes_a_datagram_worthless() {
        let key = StationKey::new_random();
        let (mut a, mut b) = (pc("a", &key), pc("b", &key));
        link(&mut a, &mut b);
        let d = seal(&a, &b, "tone");
        for i in 0..d.len() {
            let mut bad = d.clone();
            bad[i] ^= 0x10;
            assert_eq!(receive(&mut b, &bad), None, "byte {i}");
            assert_eq!(receive(&mut b, &d[..i]), None);
        }
        // The attempts did not use up its counter.
        assert!(receive(&mut b, &d).is_some());
        assert_eq!(receive(&mut b, &d), None);
    }

    #[test]
    fn loss_and_reordering_are_fine_and_repeats_are_not() {
        let key = StationKey::new_random();
        let (mut a, mut b) = (pc("a", &key), pc("b", &key));
        link(&mut a, &mut b);
        let all: Vec<_> = (0..500).map(|i| seal(&a, &b, &i.to_string())).collect();
        // One in seven is lost, and each group of ten arrives backwards.
        let mut kept: Vec<usize> = (0..500).filter(|i| i % 7 != 0).collect();
        kept.chunks_mut(10).for_each(|c| c.reverse());
        for i in &kept {
            assert_eq!(receive(&mut b, &all[*i]), Some(i.to_string()));
        }
        for i in &kept {
            assert_eq!(receive(&mut b, &all[*i]), None);
        }
        assert_eq!(receive(&mut b, &all[490]).is_some(), 490 % 7 == 0);
    }

    #[test]
    fn a_recorded_session_is_worthless_after_either_side_restarts() {
        let key = StationKey::new_random();
        let (mut a, mut b) = (pc("a", &key), pc("b", &key));
        let [first, second] = link(&mut a, &mut b);
        let to_b: Vec<_> = (0..5).map(|i| seal(&a, &b, &i.to_string())).collect();
        to_b.iter().for_each(|d| assert!(receive(&mut b, d).is_some()));
        let to_a = seal(&b, &a, "x");

        // b restarts. It cannot know the first message is a recording, but nothing follows from it.
        let mut b2 = pc("b", &key);
        let (_, new_answer) = b2.on_start(body(&first), 0, nobody).unwrap();
        assert!(to_b.iter().all(|d| receive(&mut b2, d).is_none()));
        assert!(b2.current("a").is_none());
        assert!(b2.on_start(body(&first), 0, nobody).is_none(), "and it is answered only once");
        // a restarts, or is still running: neither takes an answer to a question it did not ask.
        let mut a2 = pc("a", &key);
        for a in [&mut a, &mut a2] {
            assert!(a.on_answer(body(&second), 0).is_none() && a.on_answer(body(&new_answer), 0).is_none());
        }
        assert_eq!(receive(&mut a2, &to_a), None);
        // The real a gets in as if nothing had happened.
        link(&mut a2, &mut b2);
        let d = seal(&a2, &b2, "back");
        assert!(receive(&mut b2, &d).is_some());
        assert!(to_b.iter().all(|d| receive(&mut b2, d).is_none()));
    }

    #[test]
    fn no_nonce_is_used_twice_with_the_same_keys() {
        let key = StationKey::new_random();
        let mut seen = HashSet::new();
        // The same counters come back after a restart, but never with the same keys: the same
        // text under the same counter looks different each time.
        for _run in 0..20 {
            let (mut a, mut b) = (pc("a", &key), pc("b", &key));
            link(&mut a, &mut b);
            let mut counters = HashSet::new();
            let s = a.current("b").unwrap().clone();
            std::thread::scope(|t| {
                let jobs: Vec<_> = (0..4)
                    .map(|_| {
                        t.spawn(|| {
                            let mut out = [0; 64];
                            (0..100).map(|_| { s.seal(b"same", &mut out).unwrap(); out }).collect::<Vec<_>>()
                        })
                    })
                    .collect();
                for d in jobs.into_iter().flat_map(|j| j.join().unwrap()) {
                    let counter: [u8; 8] = d[HEAD + 4..SEALED_HEAD].try_into().unwrap();
                    assert!(counters.insert(counter));
                    assert!(seen.insert((counter, d[SEALED_HEAD..SEALED_HEAD + 20].to_vec())));
                }
            });
        }
    }

    #[test]
    fn both_starting_at_once_still_works() {
        let key = StationKey::new_random();
        let (mut a, mut b) = (pc("a", &key), pc("b", &key));
        let (fa, fb) = (a.start("b", 0).unwrap(), b.start("a", 0).unwrap());
        let (_, from_b) = b.on_start(body(&fa), 0, nobody).unwrap();
        let (_, from_a) = a.on_start(body(&fb), 0, nobody).unwrap();
        a.on_answer(body(&from_b), 0).unwrap();
        b.on_answer(body(&from_a), 0).unwrap();
        for _ in 0..5 {
            let d = seal(&a, &b, "a");
            assert!(receive(&mut b, &d).is_some());
            let d = seal(&b, &a, "b");
            assert!(receive(&mut a, &d).is_some());
        }
        // Many restarts later there is still only a handful of sessions.
        for _ in 0..50 {
            let mut a = pc("a", &key);
            link(&mut a, &mut b);
            let d = seal(&a, &b, "a");
            assert!(receive(&mut b, &d).is_some());
        }
        assert!(b.all().len() <= MAX_WAITING + MAX_CONFIRMED);
    }

    #[test]
    fn the_window_agrees_with_a_plain_list() {
        let (mut w, mut list, mut top) = (Window::default(), HashSet::new(), 0u64);
        for i in 0..200_000u64 {
            let r = u64::from_le_bytes(random_bytes());
            let c = match r % 100 {
                0 => top + r / 100 % 9000,
                1..=60 => top + 1,
                _ => top.saturating_sub(r / 100 % 5000),
            };
            let too_old = top / 64 >= c / 64 + WORDS as u64;
            assert_eq!(w.is_new(c), !too_old && !list.contains(&c), "step {i}: {c} after {top}");
            if w.is_new(c) {
                w.accept(c);
                list.insert(c);
                top = top.max(c);
            }
        }
    }

    #[test]
    fn an_id_that_is_far_too_long_gets_no_session() {
        let key = StationKey::new_random();
        let mut b = pc("b", &key);
        for id in ["x".repeat(60_000), "x".repeat(121), String::new(), "a\nb".into()] {
            let first = pc(&id, &key).start("b", 0).unwrap();
            assert!(b.on_start(body(&first), 0, nobody).is_none());
        }
        assert!(b.all().is_empty());
        // More than a datagram holds is an error, and no panic.
        assert!(pc(&"x".repeat(70_000), &key).start("b", 0).is_none());
        assert!(pc("a", &key).start(&"b".repeat(70_000), 0).is_none());
        assert!(b.on_start(body(&pc(&"x".repeat(120), &key).start("b", 0).unwrap()), 0, nobody).is_some());
    }

    #[test]
    fn many_invented_ids_keep_few_sessions_and_push_no_member_out() {
        let key = StationKey::new_random();
        let mut b = pc("b", &key);
        let members = ["m1", "m2", "m3", "m4", "m5"];
        let known = |id: &str| members.contains(&id);
        let mut greet = |id: &str, now: u64| b.on_start(body(&pc(id, &key).start("b", 0).unwrap()), now, known).is_some();
        members.iter().for_each(|m| assert!(greet(m, 0)));
        for i in 0..1000 {
            assert!(greet(&format!("x{i}"), i));
        }
        let mut ids: Vec<_> = b.held.keys().map(String::as_str).collect();
        ids.sort();
        assert_eq!(ids, ["m1", "m2", "m3", "m4", "m5", "x996", "x997", "x998", "x999"]);
        assert_eq!(b.all().len(), 9);
        b.expire(SESSION_LASTS_NS + 998);
        assert_eq!(b.held.keys().collect::<Vec<_>>(), ["x999"]);
    }

    #[test]
    fn a_session_ends_when_nothing_comes_through_it() {
        const S: u64 = 1_000_000_000;
        let key = StationKey::new_random();
        let (mut a, mut b) = (pc("a", &key), pc("b", &key));
        link(&mut a, &mut b);
        let s = a.current("b").unwrap().clone();
        for t in 1..60 {
            assert!(a.confirm(&s, t * S));
            a.expire(t * S + S / 2);
        }
        a.expire(68 * S);
        assert!(a.current("b").is_some());
        a.expire(69 * S);
        assert!(a.all().is_empty() && !a.confirm(&s, 69 * S));
    }

    #[test]
    fn sound_that_was_held_back_is_refused_once_later_messages_have_come() {
        const S: u64 = 1_000_000_000;
        let key = StationKey::new_random();
        let (mut a, mut b) = (pc("a", &key), pc("b", &key));
        link(&mut a, &mut b);
        let all = b.all();
        let open = |d: &[u8], now| super::open(&all, d, &mut [0; 200], now).is_some();
        // Sound and a message every half second. In order, however late, everything counts.
        let sound: Vec<_> = (0..40).map(|_| [seal(&a, &b, "\x02sound"), seal(&a, &b, "\x02more"), seal(&a, &b, "\x01message")]).collect();
        for (i, [first, _, message]) in (0..).zip(&sound) {
            let now = 5 * S + i * S / 2;
            assert!(open(first, now) && open(message, now));
            // A second late is a slow network, five seconds late is somebody who kept it.
            if i >= 2 && i % 2 == 0 {
                assert!(open(&sound[i as usize - 2][1], now), "{i}");
            } else if i >= 10 {
                assert!(!open(&sound[i as usize - 10][1], now), "{i}");
            }
        }
    }
}
