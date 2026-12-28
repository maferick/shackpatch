//! What two members tell each other: how the link is, and which lines they offer.
//!
//! Only ever sent sealed (see `secure`), in the same session as the sound. The first byte of what is
//! sealed says which of the two it is. The JSON lets later versions add fields.

use serde::{Deserialize, Serialize};

use crate::release::Version;
use crate::shared::Shared;
use crate::wire::tidy;

/// First byte of a sealed message.
pub const CONTROL: u8 = 1;
/// An audio packet follows, see `packet`.
pub const SOUND: u8 = 2;

const MAX_LINES: usize = 64;

/// What Windows has a sound device set to. ShackPatch carries everything at 48000 Hz whatever it says.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Setting {
    pub rate: u32,
    /// 0 if unknown.
    #[serde(default)]
    pub bits: u16,
    pub channels: u16,
}

impl Setting {
    /// Whether a real device can have this.
    pub fn is_likely(&self) -> bool {
        (1000..=1_000_000).contains(&self.rate) && self.bits <= 64 && (1..=256).contains(&self.channels)
    }
}

impl std::fmt::Display for Setting {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{} Hz", self.rate)?;
        if self.bits > 0 {
            write!(f, ", {} bit", self.bits)?;
        }
        write!(f, ", {} channel{}", self.channels, if self.channels == 1 { "" } else { "s" })
    }
}

/// One audio line offered to another PC.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Line {
    /// Tells the sender's lines apart; stays the same across restarts and renaming.
    pub label: String,
    /// Stream id of its audio packets.
    pub stream: u32,
    /// The user's own name for it.
    #[serde(default)]
    pub title: String,
    /// Number of a colour in the palette all PCs share.
    #[serde(default)]
    pub color: Option<u8>,
    /// What Windows has its device set to there. Versions before 0.6.2 do not know it, and a source
    /// that is no device has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setting: Option<Setting>,
}

impl Line {
    /// The name to show.
    pub fn name(&self) -> &str {
        if self.title.is_empty() { &self.label } else { &self.title }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Goodbye {
    /// ShackPatch is closing there.
    Closing,
    /// That PC leaves the station.
    Leaving,
    /// That PC started a new station key, so this one is no longer with it.
    NewKey,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Message {
    /// Sent twice a second to every member that is on. Always carries the complete state.
    Hello {
        name: String,
        /// The sender hears the receiver.
        hears: bool,
        /// The sender shows the receiver on its board. Only version 0.2 can have false here, because
        /// it shows one PC at a time; then there are no lines.
        shows: bool,
        lines: Vec<Line>,
        /// Labels of lines that are only on hold, because the sender switched to another board.
        #[serde(default)]
        resting: Vec<String>,
        /// Version of the program there. Empty if it is from before this field.
        #[serde(default)]
        version: String,
        /// The boards of the station. Versions before 0.4 do not know them and leave this out.
        #[serde(default, skip_serializing_if = "Shared::is_empty")]
        boards: Shared,
    },
    Bye { why: Goodbye },
}

impl Message {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = vec![CONTROL];
        serde_json::to_writer(&mut out, self).expect("writing to memory");
        out
    }

    pub fn decode(b: &[u8]) -> Option<Message> {
        let mut m: Message = serde_json::from_slice(b.strip_prefix(&[CONTROL])?).ok()?;
        if let Message::Hello { name, lines, resting, version, boards, .. } = &mut m {
            boards.clean();
            tidy(name);
            tidy(version);
            // Only a real version number gets shown.
            if Version::parse(version).is_none() {
                version.clear();
            }
            lines.truncate(MAX_LINES);
            for l in lines {
                tidy(&mut l.label);
                tidy(&mut l.title);
                l.setting.take_if(|s| !s.is_likely());
            }
            resting.truncate(MAX_LINES);
            resting.iter_mut().for_each(tidy);
        }
        Some(m)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_newer_fields() {
        let m = Message::Hello {
            name: "RADIO-PC".into(),
            hears: true,
            shows: true,
            lines: vec![Line {
                label: "USB Audio CODEC".into(),
                stream: 7,
                title: "Radio receive".into(),
                color: Some(2),
                setting: Some(Setting { rate: 44_100, bits: 24, channels: 2 }),
            }],
            resting: vec!["Microphone".into()],
            version: "0.2.0".into(),
            boards: Shared::default(),
        };
        assert_eq!(Message::decode(&m.encode()), Some(m));
        let newer = b"\x01{\"type\":\"bye\",\"why\":\"leaving\",\"extra\":5}";
        assert_eq!(Message::decode(newer), Some(Message::Bye { why: Goodbye::Leaving }));
        // From before the version was in it, and with a version that is none.
        for (extra, seen) in [("", ""), (",\"version\":\"0.10.1\"", "0.10.1"), (",\"version\":\"<b>1\"", "")] {
            let old = format!("\x01{{\"type\":\"hello\",\"name\":\"A\",\"hears\":true,\"shows\":false,\"lines\":[]{extra}}}");
            let Some(Message::Hello { version, name, .. }) = Message::decode(old.as_bytes()) else { panic!() };
            assert_eq!((name.as_str(), version.as_str()), ("A", seen));
        }
        // Boards travel along, cleaned. Versions before 0.4 skip what they do not know.
        let text = "\x01{\"type\":\"hello\",\"name\":\"A\",\"hears\":true,\"shows\":true,\"lines\":[],\"boards\":{\"list\":[{\"id\":\"1\",\"name\":\" FT8\\n\",\"at\":5},{\"id\":\"..\",\"name\":\"X\",\"at\":5}],\"pick\":{\"board\":\"1\",\"at\":6,\"by\":\"a\"},\"extra\":1}}";
        let Some(Message::Hello { boards, .. }) = Message::decode(text.as_bytes()) else { panic!() };
        assert_eq!((boards.current().unwrap().name.as_str(), boards.boards().count()), ("FT8", 1));
        #[derive(Deserialize)]
        #[serde(tag = "type", rename_all = "lowercase")]
        enum Of03 {
            Hello { lines: Vec<Line> },
        }
        let Of03::Hello { lines } = serde_json::from_str(&text[1..]).unwrap();
        assert!(lines.is_empty());
        assert!(Message::decode(b"\x02{}").is_none() && Message::decode(b"").is_none());
    }

    fn hello(lines: Vec<Line>) -> Message {
        Message::Hello { name: "A".into(), hears: true, shows: true, lines, resting: vec![], version: "0.6.2".into(), boards: Shared::default() }
    }

    /// A line as 0.6.0 and 0.6.1 know it, in their hello. Copied from there.
    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Line061 {
        label: String,
        stream: u32,
        #[serde(default)]
        title: String,
        #[serde(default)]
        color: Option<u8>,
    }

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    #[serde(tag = "type", rename_all = "lowercase")]
    enum Message061 {
        Hello {
            name: String,
            hears: bool,
            shows: bool,
            lines: Vec<Line061>,
            #[serde(default)]
            resting: Vec<String>,
            #[serde(default)]
            version: String,
            #[serde(default, skip_serializing_if = "Shared::is_empty")]
            boards: Shared,
        },
        Bye { why: Goodbye },
    }

    #[test]
    fn versions_without_the_windows_setting_understand_each_other() {
        let setting = Some(Setting { rate: 48_000, bits: 16, channels: 2 });
        let line = Line { label: "Line".into(), stream: 7, title: "Radio".into(), color: Some(1), setting };
        let sent = hello(vec![line.clone()]).encode();
        assert!(String::from_utf8_lossy(&sent).contains("\"setting\""));
        let Message061::Hello { lines, .. } = serde_json::from_slice(&sent[1..]).unwrap() else { panic!() };
        assert_eq!(lines, [Line061 { label: "Line".into(), stream: 7, title: "Radio".into(), color: Some(1) }]);

        // And what they send, here.
        let old = Message061::Hello {
            name: "OLD".into(),
            hears: true,
            shows: true,
            lines,
            resting: vec![],
            version: "0.6.1".into(),
            boards: Shared::default(),
        };
        let bytes = [&[CONTROL][..], &serde_json::to_vec(&old).unwrap()].concat();
        let Some(Message::Hello { lines, .. }) = Message::decode(&bytes) else { panic!() };
        assert_eq!(lines, [Line { setting: None, ..line.clone() }]);
        // Without a setting the bytes are the ones of 0.6.1.
        let Message061::Hello { lines, .. } = old else { panic!() };
        assert_eq!(serde_json::to_string(&lines[0]).unwrap(), serde_json::to_string(&Line { setting: None, ..line }).unwrap());
    }

    #[test]
    fn a_windows_setting_in_words_and_an_impossible_one() {
        let s = |rate, bits, channels| Setting { rate, bits, channels };
        assert_eq!(s(48_000, 24, 2).to_string(), "48000 Hz, 24 bit, 2 channels");
        assert_eq!(s(44_100, 0, 1).to_string(), "44100 Hz, 1 channel");
        for odd in [s(0, 16, 2), s(4_000_000_000, 16, 2), s(48_000, 16, 0), s(48_000, 9999, 2)] {
            let sent = hello(vec![Line { label: "L".into(), setting: Some(odd), ..Line::default() }]).encode();
            let Some(Message::Hello { lines, .. }) = Message::decode(&sent) else { panic!() };
            assert_eq!((lines.len(), lines[0].setting), (1, None));
        }
    }
}
