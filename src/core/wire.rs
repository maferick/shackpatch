//! The first bytes of every datagram: which protocol, which version, what kind of message.
//!
//! | offset | type | field           |
//! |--------|------|-----------------|
//! | 0      | [u8] | magic `SHPK`    |
//! | 4      | u8   | version, 2      |
//! | 5      | u8   | [`Kind`]        |
//!
//! ShackPatch 0.1 had no protection and used the magics `SHKC` and `SHKL`. Those messages are only
//! read to tell the user that an older version is around. A beacon keeps this shape in every later
//! version, so that this program can also recognise a newer one.

use serde::{Deserialize, Serialize};

const MAGIC: &[u8; 4] = b"SHPK";
pub const VERSION: u8 = 2;
pub const HEAD: usize = 6;
const MAX_TEXT: usize = 120;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Kind {
    /// "I exist." Not protected; see [`Beacon`].
    Beacon = 1,
    /// First and second message of a session between two members, see `secure`.
    Start,
    Answer,
    /// Everything that members tell each other, sound included.
    Sealed,
    /// Joining with a code, see `pairing`. Three from the new PC, two answers.
    PairAsk,
    PairAnswer,
    PairProve,
    PairWelcome,
    PairNo,
}

const KINDS: [Kind; 9] = [
    Kind::Beacon,
    Kind::Start,
    Kind::Answer,
    Kind::Sealed,
    Kind::PairAsk,
    Kind::PairAnswer,
    Kind::PairProve,
    Kind::PairWelcome,
    Kind::PairNo,
];

/// Sent to everybody now and then, and in answer to somebody else's. Anyone can read and forge
/// it, so all it ever does is list a PC as seen nearby.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Beacon {
    pub id: String,
    pub name: String,
    /// This is an answer; do not answer it again.
    #[serde(default)]
    pub reply: bool,
    /// This PC is showing a code for a new PC to join its station.
    #[serde(default)]
    pub adding: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Age {
    Same,
    Older,
    Newer,
}

#[derive(Debug, PartialEq)]
pub enum Datagram<'a> {
    Beacon(Beacon, Age),
    /// Any other message, without its head.
    Message(Kind, &'a [u8]),
    Foreign,
}

pub fn message(kind: Kind, body: &[&[u8]]) -> Vec<u8> {
    let mut out = head(kind).to_vec();
    body.iter().for_each(|b| out.extend_from_slice(b));
    out
}

pub fn head(kind: Kind) -> [u8; HEAD] {
    let [a, b, c, d] = *MAGIC;
    [a, b, c, d, VERSION, kind as u8]
}

/// Text from outside, made fit to show.
pub fn tidy(s: &mut String) {
    *s = s.chars().filter(|c| !c.is_control()).take(MAX_TEXT).collect();
}

/// Whether this can be the id of a PC. Everything that keeps ids for a while asks this first, because
/// a member can put anything there.
pub fn good_id(id: &str) -> bool {
    let mut fit = id.to_string();
    tidy(&mut fit);
    !id.is_empty() && fit == id
}

impl Beacon {
    pub fn encode(&self) -> Vec<u8> {
        message(Kind::Beacon, &[&serde_json::to_vec(self).expect("writing to memory")])
    }

    fn decode(json: &[u8], age: Age) -> Option<Datagram<'_>> {
        let mut b: Beacon = serde_json::from_slice(json).ok()?;
        tidy(&mut b.id);
        tidy(&mut b.name);
        Some(Datagram::Beacon(b, age))
    }
}

pub fn read(b: &[u8]) -> Datagram<'_> {
    let known = || match b {
        // Version 1 had beacons and hellos; both carry an id and a name.
        [b'S', b'H', b'K', b'C', 1, json @ ..] => Beacon::decode(json, Age::Older),
        [b'S', b'H', b'P', b'K', VERSION, kind, body @ ..] => {
            match KINDS.into_iter().find(|k| *k as u8 == *kind)? {
                Kind::Beacon => Beacon::decode(body, Age::Same),
                k => Some(Datagram::Message(k, body)),
            }
        }
        [b'S', b'H', b'P', b'K', v, 1, json @ ..] => {
            Beacon::decode(json, if *v > VERSION { Age::Newer } else { Age::Older })
        }
        _ => None,
    };
    known().unwrap_or(Datagram::Foreign)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_told_apart() {
        let b = Beacon { id: "a".into(), name: "A".into(), reply: false, adding: true };
        let mut bytes = b.encode();
        assert_eq!(read(&bytes), Datagram::Beacon(b.clone(), Age::Same));
        bytes[4] = 1;
        assert_eq!(read(&bytes), Datagram::Beacon(b.clone(), Age::Older));
        bytes[4] = 3;
        assert_eq!(read(&bytes), Datagram::Beacon(b, Age::Newer));
        bytes[5] = Kind::Start as u8;
        assert_eq!(read(&bytes), Datagram::Foreign);
        // Both kinds of message that 0.1.0 sends by itself.
        for old in [
            &b"SHKC\x01{\"type\":\"beacon\",\"id\":\"x\",\"name\":\"OLD\",\"reply\":false}"[..],
            b"SHKC\x01{\"type\":\"hello\",\"id\":\"x\",\"name\":\"OLD\",\"hears\":null,\"lines\":[]}",
        ] {
            let Datagram::Beacon(b, Age::Older) = read(old) else { panic!() };
            assert_eq!((b.name.as_str(), b.adding), ("OLD", false));
        }
        for junk in [&b""[..], b"SHPK", b"SHPK\x02", b"SHPK\x02\x63", b"SHPK\x02\x01{", b"SHKL_________"] {
            assert_eq!(read(junk), Datagram::Foreign);
        }
        assert_eq!(read(b"SHPK\x02\x04abc"), Datagram::Message(Kind::Sealed, b"abc"));
    }

    #[test]
    fn hostile_text_is_cleaned() {
        let b = Beacon { id: "x".into(), name: format!("a\nb{}", "c".repeat(9999)), reply: false, adding: false };
        let bytes = b.encode();
        let Datagram::Beacon(b, _) = read(&bytes) else { panic!() };
        assert!(b.name.starts_with("abc") && b.name.len() == MAX_TEXT);
    }
}
