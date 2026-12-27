//! What is on the board: which rows there are, and what each one says.

use std::collections::BTreeSet;

use egui_phosphor::regular as icon;
use shackpatch::link::Status;
use shackpatch::wire::Age;

use super::Snapshot;
use crate::app::board::{State, Why};
use crate::app::config::{Dest, Patch, Source, split_name};

/// One row with a jack.
#[derive(Clone)]
pub struct Row<T> {
    pub what: T,
    pub title: String,
    pub subtitle: String,
    pub icon: &'static str,
    pub present: bool,
    pub pinned: bool,
    /// The subtitle tells of a problem.
    pub warn: bool,
}

/// The rows of one side: those on the board, and those folded away.
pub struct Side<T> {
    pub shown: Vec<Row<T>>,
    pub more: Vec<Row<T>>,
}

/// An outgoing line: a source with a cord to the other PC.
pub struct Outgoing {
    pub from: Source,
    pub title: String,
    pub subtitle: String,
    pub present: bool,
}

fn input_icon(name: &str) -> &'static str {
    let n = name.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| n.contains(w));
    if has(&["radio", "microham", "usb audio codec", "icom", "yaesu", "kenwood", "elecraft", "flex", "signalink"]) {
        icon::RADIO
    } else if has(&["webcam", "camera"]) {
        icon::WEBCAM
    } else if has(&["headset"]) {
        icon::HEADSET
    } else if has(&["cable", "voicemeeter"]) {
        icon::PLUGS
    } else {
        icon::MICROPHONE
    }
}

fn output_icon(name: &str) -> &'static str {
    let n = name.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| n.contains(w));
    if has(&["radio", "microham", "usb audio codec", "icom", "yaesu", "kenwood", "elecraft", "flex", "signalink"]) {
        icon::RADIO
    } else if has(&["head", "earphone"]) {
        icon::HEADPHONES
    } else if has(&["cable", "voicemeeter"]) {
        icon::PLUGS
    } else if has(&["nvidia", "display", "hdmi", "monitor"]) {
        icon::MONITOR
    } else {
        icon::SPEAKER_HIGH
    }
}

/// With the user's own name on top, the Windows name goes below it whole; otherwise its two parts
/// take a line each.
fn two_lines(alias: Option<String>, windows: &str, side: &str) -> (String, String) {
    let (head, tail) = split_name(windows);
    let (title, mut sub) = match alias {
        Some(a) => (a, windows.to_string()),
        None if side.is_empty() => (head, tail),
        None => (format!("{head} {side}"), tail),
    };
    if !side.is_empty() {
        sub = if sub.is_empty() { format!("{side} channel") } else { format!("{sub}, {side} channel") };
    }
    (title, sub)
}

impl Snapshot {
    pub fn has_cord(&self, s: &Source) -> bool {
        self.config.patches().iter().any(|p| p.from == *s)
    }

    pub fn fed(&self, d: &Dest) -> bool {
        self.config.patches().iter().any(|p| p.to == *d)
    }

    fn input(&self, s: Source, windows: &str, side: &str, icon: &'static str, present: bool) -> Row<Source> {
        let set = self.config.device(&s.key());
        // An unnamed half shows the name the device was given.
        let alias = set.alias.or_else(|| {
            let whole = self.config.device(&Source::Capture(windows.into()).key()).alias;
            whole.filter(|_| !side.is_empty()).map(|a| format!("{a} {side}"))
        });
        let (title, mut subtitle) = two_lines(alias, windows, side);
        if !present {
            subtitle = "Unplugged".into();
        }
        Row { what: s, title, subtitle, icon, present, pinned: set.pinned, warn: false }
    }

    /// Everything on the input side. While the user is still choosing, all devices are shown.
    pub fn inputs(&self) -> Side<Source> {
        let c = &self.config;
        // Devices that are not there now but have a cord or a pin keep their row.
        let mut names = self.captures.clone();
        let known: BTreeSet<String> = c
            .patches()
            .iter()
            .map(|p| p.from.clone())
            .chain(c.devices.iter().filter(|(_, d)| d.pinned).filter_map(|(k, _)| Source::from_key(k)))
            .filter_map(|s| match s {
                Source::Capture(n) | Source::Left(n) | Source::Right(n) => Some(n),
                _ => None,
            })
            .collect();
        names.extend(known.into_iter().filter(|n| !self.captures.contains(n)));

        let mut rows = vec![];
        for n in &names {
            let (there, icon) = (self.captures.contains(n), input_icon(n));
            let whole = Source::Capture(n.clone());
            if c.device(&whole.key()).split {
                rows.push(self.input(Source::Left(n.clone()), n, "left", icon, there));
                rows.push(self.input(Source::Right(n.clone()), n, "right", icon, there));
            } else {
                rows.push(self.input(whole, n, "", icon, there));
            }
        }
        rows.iter_mut().for_each(|r| self.input_line(r));
        rows.retain(|r| r.present || r.pinned || self.has_cord(&r.what));
        let (mut shown, more): (Vec<_>, Vec<_>) =
            rows.into_iter().partition(|r| !c.chosen || r.pinned || self.has_cord(&r.what));
        shown.extend(self.sounds().into_iter().filter(|r| r.pinned || self.has_cord(&r.what)));
        Side { shown, more }
    }

    /// Computer sound and the test tone.
    pub fn sounds(&self) -> Vec<Row<Source>> {
        let tone = self.config.device(&Source::Tone.key());
        let mut out = vec![Row {
            what: Source::Tone,
            title: tone.alias.unwrap_or("Test tone".into()),
            subtitle: "Quiet 1000 Hz beep, to try a cord".into(),
            icon: icon::WAVE_SINE,
            present: true,
            pinned: tone.pinned,
            warn: false,
        }];
        let mut names = self.playbacks.clone();
        for p in self.config.patches() {
            if let Source::Loopback(n) = &p.from
                && !names.contains(n)
            {
                names.push(n.clone());
            }
        }
        for n in &names {
            let mut row =
                self.input(Source::Loopback(n.clone()), n, "", icon::WAVEFORM, self.playbacks.contains(n));
            if self.config.device(&row.what.key()).alias.is_none() {
                row.title = format!("Sound on {}", split_name(&self.config.dest_title(&Dest::Playback(n.clone()))).0);
            }
            out.push(row);
        }
        out
    }

    pub fn outputs(&self) -> Side<Dest> {
        let c = &self.config;
        let mut names = self.playbacks.clone();
        let known: BTreeSet<String> = c
            .patches()
            .iter()
            .map(|p| p.to.key())
            .chain(c.devices.iter().filter(|(_, d)| d.pinned || d.transmit).map(|(k, _)| k.clone()))
            .filter_map(|k| k.strip_prefix("out:").map(String::from))
            .collect();
        names.extend(known.into_iter().filter(|n| !self.playbacks.contains(n)));
        let mut rows: Vec<Row<Dest>> = names
            .iter()
            .map(|n| {
                let what = Dest::Playback(n.clone());
                let set = c.device(&what.key());
                let present = self.playbacks.contains(n);
                let (title, subtitle) = two_lines(set.alias, n, "");
                let subtitle = if present { subtitle } else { "Unplugged".into() };
                let icon = if set.transmit { icon::BROADCAST } else { output_icon(n) };
                let mut row = Row { what, title, subtitle, icon, present, pinned: set.pinned, warn: false };
                self.output_line(&mut row);
                row
            })
            .collect();
        if c.test.as_ref().is_some_and(|t| t.silent_destination) {
            rows.push(Row {
                what: Dest::Silent,
                title: "Silent test output".into(),
                subtitle: "Discards the sound".into(),
                icon: icon::SPEAKER_HIGH,
                present: true,
                pinned: true,
                warn: false,
            });
        }
        // A transmitter is never folded away.
        let (shown, more) = rows
            .into_iter()
            .partition(|r| !c.chosen || r.pinned || c.is_transmitter(&r.what) || self.fed(&r.what));
        Side { shown, more }
    }

    pub fn incoming(&self) -> Vec<Row<Source>> {
        let peer = self.peer_name();
        let mut labels: Vec<String> = self.link.lines.iter().map(|l| l.label.clone()).collect();
        for p in self.config.patches() {
            if let Source::Line(l) = &p.from
                && !labels.contains(l)
            {
                labels.push(l.clone());
            }
        }
        let row = |l: String| {
            let line = self.link.lines.iter().find(|x| x.label == l);
            let what = Source::Line(l);
            let title = line.map_or_else(|| self.config.title(&what), |x| x.name().into());
            let elsewhere = self.patches.iter().any(|(p, v)| p.from == what && v.state == State::Waiting(Why::OtherBoard));
            let subtitle = match line {
                Some(_) => format!("Arrives from {peer}"),
                None if elsewhere => format!("On another board of {peer}"),
                None => format!("Waits for {peer}"),
            };
            Row { what, title, subtitle, icon: icon::ARROW_DOWN_LEFT, present: line.is_some(), pinned: false, warn: false }
        };
        labels.into_iter().map(row).collect()
    }

    pub fn outgoing(&self) -> Vec<Outgoing> {
        let peer = self.peer_name();
        let sent = self.config.patches().iter().filter(|p| p.to == Dest::Peer);
        sent.map(|p| {
            let (present, subtitle) = match self.patches.get(p).map(|v| &v.state) {
                Some(State::Live) => (true, format!("Goes to {peer}")),
                Some(State::Waiting(Why::SourceUnplugged)) => (false, "Its input is unplugged".into()),
                Some(State::Failed(_)) => (false, "Its input does not work".into()),
                _ => (false, format!("Waits for {peer}")),
            };
            Outgoing { from: p.from.clone(), title: self.config.title(&p.from), subtitle, present }
        })
        .collect()
    }

    pub fn color_of(&self, s: &Source) -> Option<u8> {
        let line = |l: &String| self.link.lines.iter().find(|x| x.label == *l).and_then(|x| x.color);
        match s {
            Source::Line(l) => line(l).or_else(|| self.config.color(s)),
            _ => self.config.color(s),
        }
    }

    pub fn short_title(&self, s: &Source) -> String {
        split_name(&self.config.title(s)).0
    }

    pub fn dest_name(&self, d: &Dest) -> String {
        match d {
            Dest::Peer => self.peer_name(),
            _ => split_name(&self.config.dest_title(d)).0,
        }
    }

    pub fn health(&self, p: &Patch) -> Health {
        let Some(v) = self.patches.get(p) else { return Health::idle("starting", "Starting") };
        let held = self.config.is_transmitter(&p.to) && !self.armed.contains(&p.to);
        match &v.state {
            State::Live if held => Health::idle("safe", "Held back: the transmitter is safe. Arm it to let sound through."),
            State::Live if v.trouble => Health { short: "choppy", text: "Choppy: some of the sound is getting lost.".into(), mood: Mood::Bad },
            State::Live => Health { short: "", text: "Working".into(), mood: Mood::Good },
            State::Failed(e) => Health { short: "problem", text: format!("Not working: {e}"), mood: Mood::Bad },
            State::Waiting(w) => match w {
                Why::OtherPc => Health::idle("waiting", &format!("Waiting for {}", self.peer_name())),
                Why::OtherBoard => {
                    Health::idle("waiting", &format!("{0} uses another board now. This cord works again when {0} switches back.", self.peer_name()))
                }
                Why::SourceUnplugged => Health::idle("unplugged", &format!("{} is unplugged", self.short_title(&p.from))),
                Why::DestUnplugged => Health::idle("unplugged", &format!("{} is unplugged", self.dest_name(&p.to))),
                Why::Starting => Health::idle("starting", "Starting"),
            },
        }
    }

    /// The one sentence at the bottom.
    pub fn summary(&self) -> (String, Mood) {
        let patches = self.config.patches();
        if patches.is_empty() {
            return ("No cords in use. Drag from the jack of an input to the jack of an output.".into(), Mood::Idle);
        }
        let count = |n: usize| if n == 1 { "1 cord".to_string() } else { format!("{n} cords") };
        let health: Vec<Health> = patches.iter().map(|p| self.health(p)).collect();
        let is = |w: &'static str| health.iter().filter(|h| h.short == w).count();
        let mut text = format!("{} in use.", count(patches.len()));
        let mut mood = Mood::Good;
        if let Some(i) = health.iter().position(|h| h.mood == Mood::Bad) {
            text += &format!(" {} is {}.", self.short_title(&patches[i].from), if health[i].short == "choppy" { "choppy now" } else { "not working" });
            mood = Mood::Bad;
        }
        if is("waiting") > 0 {
            text += &format!(" {} waiting for {}.", is("waiting"), self.peer_name());
        }
        if is("unplugged") > 0 {
            text += &format!(" {} waiting for a device.", is("unplugged"));
        }
        if is("safe") > 0 {
            text += &format!(" {} held back by a safe transmitter.", is("safe"));
        }
        let since = if self.minutes_up >= 10 { "in the last 10 minutes" } else { "since the start" };
        text += &match self.drops {
            0 => format!(" Nothing dropped {since}."),
            1 => format!(" Sound dropped once {since}."),
            n => format!(" Sound dropped {n} times {since}."),
        };
        (text, mood)
    }

    /// The sentence on the strip.
    pub fn line_text(&self) -> (String, Mood) {
        let peer = self.peer_name();
        let network = |p: &&Patch| p.to == Dest::Peer || matches!(p.from, Source::Line(_));
        match self.link.status {
            Status::Linked if self.config.patches().iter().filter(network).any(|p| self.patches.get(p).is_some_and(|v| v.trouble)) => {
                ("Linked, but some of the sound is getting lost".into(), Mood::Bad)
            }
            Status::Linked => ("Linked, network steady".into(), Mood::Good),
            Status::NoPeer if self.link.station.is_none() => ("Not paired yet".into(), Mood::Bad),
            Status::NoPeer => ("No other PC in this station yet".into(), Mood::Bad),
            Status::Looking | Status::OtherKey if self.link.other_age == Age::Newer => {
                (format!("{peer} runs a newer ShackPatch than this PC"), Mood::Bad)
            }
            Status::Looking | Status::OtherKey if self.link.other_age == Age::Older => {
                (format!("{peer} runs an older ShackPatch than this PC"), Mood::Bad)
            }
            Status::Looking => (format!("Looking for {peer}…"), Mood::Bad),
            Status::OtherKey => (format!("{peer} is on, but not in this station"), Mood::Bad),
            Status::ShowsAnother => (format!("{peer} is linked, but has another PC on its board"), Mood::Bad),
            Status::CannotHearUs => (format!("{peer} cannot hear this PC. Check the firewall there"), Mood::Bad),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mood {
    Good,
    Bad,
    Idle,
}

/// How a cord is doing, in plain words.
pub struct Health {
    /// For the tag on the cord. Empty when all is well.
    pub short: &'static str,
    pub text: String,
    pub mood: Mood,
}

impl Health {
    fn idle(short: &'static str, text: &str) -> Health {
        Health { short, text: text.into(), mood: Mood::Idle }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_take_two_lines() {
        let t = |a: Option<&str>, w, side| two_lines(a.map(String::from), w, side);
        let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(t(None, "Line (USB Audio CODEC)", ""), pair("Line", "USB Audio CODEC"));
        assert_eq!(t(None, "Line (USB Audio CODEC)", "left"), pair("Line left", "USB Audio CODEC, left channel"));
        assert_eq!(t(Some("Radio"), "Line (USB)", ""), pair("Radio", "Line (USB)"));
        assert_eq!(t(None, "Plain", ""), pair("Plain", ""));
    }
}
