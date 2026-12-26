//! Control messages: who is out there, and which lines they offer.
//!
//! They share the UDP port with the audio. A message is the magic `SHKC`, one version byte, and
//! JSON, which lets later versions add fields that older ones ignore. The version byte only changes
//! when an older program could no longer make sense of the message.
//!
//! Revision 2 (`rev` in `Hello`) added each line's title and colour, and the resting lines.

use serde::{Deserialize, Serialize};

const MAGIC: &[u8; 4] = b"SHKC";
const VERSION: u8 = 1;
/// What this program adds to version 1.
pub const REVISION: u8 = 2;
const MAX_TEXT: usize = 120;
const MAX_LINES: usize = 64;

/// One audio line offered to the other PC.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Line {
    /// Tells the sender's lines apart; stays the same across restarts and renaming.
    pub label: String,
    /// Stream id of its audio packets.
    pub stream: u32,
    /// The user's own name for it. Empty from a revision 1 sender.
    #[serde(default)]
    pub title: String,
    /// Number of a colour in the palette both PCs share. None from a revision 1 sender.
    #[serde(default)]
    pub color: Option<u8>,
}

impl Line {
    /// The name to show.
    pub fn name(&self) -> &str {
        if self.title.is_empty() { &self.label } else { &self.title }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Message {
    /// "I exist." Broadcast now and then, and sent in answer to a broadcast.
    Beacon {
        id: String,
        name: String,
        /// This is an answer; do not answer it again.
        reply: bool,
    },
    /// Sent twice a second to the chosen PC. Always carries the complete state.
    Hello {
        id: String,
        name: String,
        /// Id of the PC the sender currently hears, so each side knows whether it is heard.
        hears: Option<String>,
        lines: Vec<Line>,
        /// Labels of lines that are only on hold, because the sender switched to another board.
        #[serde(default)]
        resting: Vec<String>,
        #[serde(default)]
        rev: u8,
    },
    /// The sender is closing or unlinking.
    Bye { id: String },
}

fn tidy(s: &mut String) {
    *s = s.chars().filter(|c| !c.is_control()).take(MAX_TEXT).collect();
}

impl Message {
    pub fn is_control(datagram: &[u8]) -> bool {
        datagram.starts_with(MAGIC)
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = MAGIC.to_vec();
        out.push(VERSION);
        serde_json::to_writer(&mut out, self).expect("writing to memory");
        out
    }

    /// None for anything malformed or from an incompatible version.
    pub fn decode(b: &[u8]) -> Option<Message> {
        let rest = b.strip_prefix(MAGIC)?.strip_prefix(&[VERSION])?;
        let mut m: Message = serde_json::from_slice(rest).ok()?;
        match &mut m {
            Message::Beacon { id, name, .. } => {
                tidy(id);
                tidy(name);
            }
            Message::Hello { id, name, lines, resting, .. } => {
                tidy(id);
                tidy(name);
                lines.truncate(MAX_LINES);
                for l in lines {
                    tidy(&mut l.label);
                    tidy(&mut l.title);
                }
                resting.truncate(MAX_LINES);
                resting.iter_mut().for_each(tidy);
            }
            Message::Bye { id } => tidy(id),
        }
        Some(m)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let m = Message::Hello {
            id: "a1".into(),
            name: "RADIO-PC".into(),
            hears: Some("b2".into()),
            lines: vec![Line {
                label: "USB Audio CODEC".into(),
                stream: 7,
                title: "Radio receive".into(),
                color: Some(2),
            }],
            resting: vec!["Microphone".into()],
            rev: REVISION,
        };
        let b = m.encode();
        assert!(Message::is_control(&b));
        assert_eq!(Message::decode(&b), Some(m));
    }

    #[test]
    fn other_versions_and_garbage_are_ignored_and_new_fields_are_not() {
        let mut b = Message::Bye { id: "x".into() }.encode();
        assert!(Message::decode(&b[..b.len() - 1]).is_none());
        b[4] = 2;
        assert!(Message::decode(&b).is_none());
        assert!(Message::decode(b"SHKL").is_none());
        let newer = b"SHKC\x01{\"type\":\"bye\",\"id\":\"x\",\"extra\":5}";
        assert_eq!(Message::decode(newer), Some(Message::Bye { id: "x".into() }));
    }

    #[test]
    fn a_revision_1_hello_still_works() {
        let old = br#"SHKC_{"type":"hello","id":"a","name":"A","hears":null,"lines":[{"label":"Mic","stream":3}]}"#;
        let mut old = old.to_vec();
        old[4] = VERSION;
        let Some(Message::Hello { lines, rev, .. }) = Message::decode(&old) else { panic!() };
        assert_eq!((lines[0].name(), lines[0].color, rev), ("Mic", None, 0));
    }

    #[test]
    fn hostile_text_is_cleaned() {
        let m = Message::Beacon { id: "x".into(), name: format!("a\nb{}", "c".repeat(9999)), reply: false };
        let Some(Message::Beacon { name, .. }) = Message::decode(&m.encode()) else { panic!() };
        assert!(name.starts_with("abc") && name.len() == MAX_TEXT);
    }
}
