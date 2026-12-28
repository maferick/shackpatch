//! What is on the board: which rows there are, and what each one says.

use std::collections::BTreeSet;

use egui_phosphor::regular as icon;
use shackpatch::control::Setting;
use shackpatch::link::Status;
use shackpatch::shared::knows_boards;
use shackpatch::wire::Age;

use super::Snapshot;
use super::cables::listed;
use crate::app::board::{Drops, PcView, State, Why};
use crate::app::cables::is_cable_driver;
use crate::app::config::{Dest, Patch, Source, program_in, program_input, split_name};

/// Whether sound goes through a virtual cable. Real devices and lines have no mark, so that these
/// two stand out.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tag {
    Cable,
    /// The sound of one program, which needs no cable.
    Program,
}

/// One row with a jack.
#[derive(Clone)]
pub struct Row<T> {
    pub what: T,
    pub title: String,
    pub subtitle: String,
    pub icon: &'static str,
    pub tag: Option<Tag>,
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

/// An outgoing line: a source with a cord to another PC.
pub struct Outgoing {
    pub cord: Patch,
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

/// How much sound went missing: what goes before "in the last 10 minutes", and what after.
fn dropped(d: Drops) -> (String, String) {
    let long = match d.seconds {
        s if s < 60 => format!("{s} seconds"),
        s if s < 90 => "1 minute".into(),
        s => format!("{} minutes", (s + 30) / 60),
    };
    let plain = String::from(".");
    match d.count {
        0 => ("Nothing dropped".into(), plain),
        // A click, or a few close together.
        1 if d.seconds < 10 => ("Sound dropped once".into(), plain),
        1 => (format!("Sound kept dropping for {long}"), plain),
        n if d.seconds < 10 => (format!("Sound dropped {n} times"), plain),
        n => (format!("Sound dropped {n} times"), format!(", for {long} in all.")),
    }
}

impl Snapshot {
    pub fn has_cord(&self, s: &Source) -> bool {
        self.config.patches().iter().any(|p| p.from == *s)
    }

    pub fn fed(&self, d: &Dest) -> bool {
        self.config.patches().iter().any(|p| p.to == *d)
    }

    /// What Windows has the source of a line set to on the PC that sends it.
    pub fn setting_there(&self, s: &Source) -> Option<Setting> {
        let Source::Line(pc, label) = s else { return None };
        self.link.members.iter().find(|m| m.id == *pc)?.lines.iter().find(|l| l.label == *label)?.setting
    }

    pub fn told_there(&self, s: &Source) -> Option<String> {
        let (Source::Line(pc, _), Some(set)) = (s, self.setting_there(s)) else { return None };
        Some(format!("At {}: {set}", self.pc_name(pc)))
    }

    /// Whether an output leads into a virtual cable.
    pub fn is_cable(&self, d: &Dest) -> bool {
        self.cables.leading_to(d).is_some() || matches!(d, Dest::Playback(n) if is_cable_driver(n))
    }

    /// The cable check knows for certain; the name helps when the cable is not there now.
    fn input_tag(&self, s: &Source, windows: &str) -> Option<Tag> {
        if s.program().is_some() {
            Some(Tag::Program)
        } else {
            (self.cables.out_of(s).is_some() || is_cable_driver(windows)).then_some(Tag::Cable)
        }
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
        let tag = self.input_tag(&s, windows);
        let icon = if tag == Some(Tag::Cable) { icon::PLUGS } else { icon };
        Row { what: s, title, subtitle, icon, tag, present, pinned: set.pinned, warn: false }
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
                Source::Capture(n) | Source::Left(n) | Source::Right(n) => Some(n).filter(|n| program_in(n).is_none()),
                _ => None,
            })
            .collect();
        names.extend(known.into_iter().filter(|n| !self.captures.contains(n)));

        let mut rows = vec![];
        for n in &names {
            let (there, icon) = (self.captures.contains(n), input_icon(n));
            rows.extend(self.whole_or_split(n, icon, there));
        }
        rows.iter_mut().for_each(|r| self.input_line(r));
        rows.retain(|r| r.present || r.pinned || self.has_cord(&r.what));
        let (mut shown, more): (Vec<_>, Vec<_>) =
            rows.into_iter().partition(|r| !c.chosen || r.pinned || self.has_cord(&r.what));
        shown.extend(self.programs().into_iter().chain(self.sounds()).filter(|r| r.pinned || self.has_cord(&r.what)));
        Side { shown, more }
    }

    fn whole_or_split(&self, n: &str, icon: &'static str, there: bool) -> Vec<Row<Source>> {
        let whole = Source::Capture(n.into());
        if self.config.device(&whole.key()).split {
            let halves = [(Source::Left(n.into()), "left"), (Source::Right(n.into()), "right")];
            halves.into_iter().map(|(s, side)| self.input(s, n, side, icon, there)).collect()
        } else {
            vec![self.input(whole, n, "", icon, there)]
        }
    }

    /// The programs that run now, and those with a cord or a pin.
    pub fn programs(&self) -> Vec<Row<Source>> {
        let mut names = self.config.programs();
        names.extend(self.cables.programs.iter().map(|p| p.name.clone()));
        let mut rows = vec![];
        for n in names {
            let runs = self.talker(&n);
            for mut r in self.whole_or_split(&program_input(&n), icon::APP_WINDOW, runs.is_some()) {
                (r.subtitle, r.warn) = match runs {
                    None if self.has_cord(&r.what) => ("Waiting for it to start".into(), false),
                    None => ("Not running".into(), false),
                    Some(t) => self.program_line(t),
                };
                // On other boards it may have a cord, but here it only shows if it can be used.
                if runs.is_some() || r.pinned || self.has_cord(&r.what) {
                    rows.push(r);
                }
            }
        }
        rows
    }

    /// Computer sound and the test tone.
    pub fn sounds(&self) -> Vec<Row<Source>> {
        let tone = self.config.device(&Source::Tone.key());
        let mut out = vec![Row {
            what: Source::Tone,
            title: tone.alias.unwrap_or("Test tone".into()),
            subtitle: "Quiet 1000 Hz beep, to try a cord".into(),
            icon: icon::WAVE_SINE,
            tag: None,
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
                let tag = self.is_cable(&what).then_some(Tag::Cable);
                let icon = match tag {
                    _ if set.transmit => icon::BROADCAST,
                    Some(_) => icon::PLUGS,
                    None => output_icon(n),
                };
                let mut row = Row { what, title, subtitle, icon, tag, present, pinned: set.pinned, warn: false };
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
                tag: None,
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

    /// Whether there is more than one other PC, so that things need to say which one they mean.
    pub fn several(&self) -> bool {
        self.link.pcs().count() > 1
    }

    /// What another PC is called.
    pub fn pc_name(&self, id: &str) -> String {
        let pc = self.link.pcs().find(|p| p.id == id).map(|p| p.name.clone());
        pc.or_else(|| self.config.pcs.get(id).cloned()).unwrap_or_else(|| "the other PC".into())
    }

    /// The lines that arrive from a PC, or would if it were on.
    pub fn incoming(&self, pc: &PcView) -> Vec<Row<Source>> {
        let peer = &pc.name;
        let mut labels: Vec<String> = pc.lines.iter().map(|l| l.label.clone()).collect();
        for p in self.config.patches() {
            if let Source::Line(id, l) = &p.from
                && *id == pc.id
                && !labels.contains(l)
            {
                labels.push(l.clone());
            }
        }
        // With a part of the strip for each PC, the rows need not repeat its name.
        let several = self.several();
        let row = |l: String| {
            let line = pc.lines.iter().find(|x| x.label == l);
            let what = Source::Line(pc.id.clone(), l);
            let title = line.map_or_else(|| self.config.title(&what), |x| x.name().into());
            let elsewhere = self.patches.iter().any(|(p, v)| p.from == what && v.state == State::Waiting(Why::OtherBoard));
            let subtitle = match line {
                None if several && elsewhere => "On another board there".into(),
                _ if several => String::new(),
                Some(_) => format!("Arrives from {peer}"),
                None if elsewhere => format!("On another board of {peer}"),
                None => format!("Waits for {peer}"),
            };
            Row { what, title, subtitle, icon: icon::ARROW_DOWN_LEFT, tag: None, present: line.is_some(), pinned: false, warn: false }
        };
        labels.into_iter().map(row).collect()
    }

    pub fn outgoing(&self, pc: &PcView) -> Vec<Outgoing> {
        let (peer, several) = (&pc.name, self.several());
        let sent = self.config.patches().iter().filter(|p| matches!(&p.to, Dest::Pc(id) if *id == pc.id));
        sent.map(|p| {
            let (present, subtitle) = match self.patches.get(p).map(|v| &v.state) {
                Some(State::Live) if several => (true, String::new()),
                Some(State::Live) => (true, format!("Goes to {peer}")),
                Some(State::Waiting(Why::ProgramClosed)) => (false, format!("Waits for {}", p.from.program().unwrap_or_default())),
                Some(State::Waiting(Why::SourceUnplugged)) => (false, "Its input is unplugged".into()),
                Some(State::Failed(_)) => (false, "Its input does not work".into()),
                _ if several => (false, String::new()),
                _ => (false, format!("Waits for {peer}")),
            };
            Outgoing { cord: p.clone(), title: self.config.title(&p.from), subtitle, present }
        })
        .collect()
    }

    pub fn color_of(&self, s: &Source) -> Option<u8> {
        let line = |pc: &String, l: &String| {
            let pc = self.link.members.iter().find(|m| m.id == *pc)?;
            pc.lines.iter().find(|x| x.label == *l)?.color
        };
        match s {
            Source::Line(pc, l) => line(pc, l).or_else(|| self.config.color(s)),
            _ => self.config.color(s),
        }
    }

    /// Lines from two PCs can have the same name, so with several PCs it says which one.
    pub fn short_title(&self, s: &Source) -> String {
        let title = split_name(&self.config.title(s)).0;
        match s {
            Source::Line(pc, _) if self.several() => format!("{title} from {}", self.pc_name(pc)),
            _ => title,
        }
    }

    pub fn dest_name(&self, d: &Dest) -> String {
        match d {
            Dest::Pc(id) => self.pc_name(id),
            _ => split_name(&self.config.dest_title(d)).0,
        }
    }

    pub fn health(&self, p: &Patch) -> Health {
        let Some(v) = self.patches.get(p) else { return Health::idle("starting", "Starting") };
        let pc = || p.pc().map_or(String::new(), |id| self.pc_name(id));
        let held = self.config.is_transmitter(&p.to) && !self.armed.contains(&p.to);
        match &v.state {
            State::Live if held && self.is_cable(&p.to) => Health::idle(
                "safe",
                &format!(
                    "Held back: {} is marked as a transmitter, and it is safe. Arm it to let sound through. If it is not the way \
                     to your transmitter, click its row.",
                    self.dest_name(&p.to)
                ),
            ),
            State::Live if held => Health::idle("safe", "Held back: the transmitter is safe. Arm it to let sound through."),
            State::Live if v.trouble => Health { short: "choppy", text: "Choppy: some of the sound is getting lost.".into(), mood: Mood::Bad },
            State::Live => Health { short: "", text: "Working".into(), mood: Mood::Good },
            State::Failed(e) => Health { short: "problem", text: format!("Not working: {e}"), mood: Mood::Bad },
            State::Waiting(w) => match w {
                Why::OtherPc => Health::idle("waiting", &format!("Waiting for {}", pc())),
                Why::OtherBoard => {
                    Health::idle("waiting", &format!("{0} uses another board now. This cord works again when {0} switches back.", pc()))
                }
                Why::SourceUnplugged => Health::idle("unplugged", &format!("{} is unplugged", self.short_title(&p.from))),
                Why::ProgramClosed => {
                    let name = p.from.program().unwrap_or_default();
                    Health::idle("waiting", &format!("Waiting for {name}. This cord works by itself as soon as {name} runs."))
                }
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
            let waits = patches.iter().zip(&health).filter(|(_, h)| h.short == "waiting");
            let closed = |p: &Patch| self.patches.get(p).is_some_and(|v| v.state == State::Waiting(Why::ProgramClosed));
            let whom = |p: &Patch| match p.from.program() {
                Some(n) if closed(p) => Some(n.to_string()),
                _ => Some(self.pc_name(p.pc()?)),
            };
            let names: BTreeSet<String> = waits.filter_map(|(p, _)| whom(p)).collect();
            text += &format!(" {} waiting for {}.", is("waiting"), listed(&names.into_iter().collect::<Vec<_>>()));
        }
        if is("unplugged") > 0 {
            text += &format!(" {} waiting for a device.", is("unplugged"));
        }
        if is("safe") > 0 {
            text += &format!(" {} held back by a safe transmitter.", is("safe"));
        }
        let since = if self.minutes_up >= 10 { "in the last 10 minutes" } else { "since the start" };
        text += &format!(" {} {since}{}", dropped(self.drops).0, dropped(self.drops).1);
        (text, mood)
    }

    /// The station has boards, but the version on this PC does not know what they are.
    fn keeps_own_board(&self, pc: &PcView) -> bool {
        self.config.shared.boards().next().is_some() && pc.version.as_deref().is_some_and(|v| !knows_boards(v))
    }

    /// The sentence on the strip about one PC.
    pub fn line_text(&self, pc: &PcView) -> (String, Mood) {
        let peer = &pc.name;
        let here = |p: &&Patch| p.pc() == Some(&pc.id);
        // Of several PCs it is normal that some are off.
        let off = if self.several() { Mood::Idle } else { Mood::Bad };
        match pc.status {
            Status::Linked if self.config.patches().iter().filter(here).any(|p| self.patches.get(p).is_some_and(|v| v.trouble)) => {
                ("Linked, but some of the sound is getting lost".into(), Mood::Bad)
            }
            Status::Linked if self.keeps_own_board(pc) => {
                let theirs = pc.version.as_deref().filter(|v| !v.is_empty()).unwrap_or("0.2.0");
                (format!("Update {peer}: {theirs} does not follow station boards"), Mood::Bad)
            }
            Status::Linked => ("Linked, network steady".into(), Mood::Good),
            Status::NotAMember if self.link.station.is_none() => ("Not paired yet".into(), off),
            Status::NotAMember if self.link.members.is_empty() => ("No other PC in this station yet".into(), off),
            Status::NotAMember => (format!("{peer} is not in this station"), off),
            Status::Looking | Status::OtherKey if pc.age == Age::Newer => {
                (format!("{peer} runs a newer ShackPatch than this PC"), Mood::Bad)
            }
            Status::Looking | Status::OtherKey if pc.age == Age::Older => {
                (format!("{peer} runs an older ShackPatch than this PC"), Mood::Bad)
            }
            Status::Looking => (format!("Looking for {peer}…"), off),
            Status::OtherKey => (format!("{peer} is on, but not in this station"), Mood::Bad),
            Status::ShowsAnother => {
                (format!("Update {peer}: {} links to one PC at a time", pc.version.as_deref().unwrap_or("0.2.0")), Mood::Bad)
            }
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
    fn a_click_reads_small_and_a_long_stretch_does_not() {
        let say = |count, seconds| {
            let (before, after) = dropped(Drops { count, seconds });
            format!("{before} in the last 10 minutes{after}")
        };
        assert_eq!(say(0, 0), "Nothing dropped in the last 10 minutes.");
        assert_eq!(say(1, 5), "Sound dropped once in the last 10 minutes.");
        assert_eq!(say(1, 40), "Sound kept dropping for 40 seconds in the last 10 minutes.");
        assert_eq!(say(1, 180), "Sound kept dropping for 3 minutes in the last 10 minutes.");
        assert_eq!(say(3, 0), "Sound dropped 3 times in the last 10 minutes.");
        assert_eq!(say(3, 65), "Sound dropped 3 times in the last 10 minutes, for 1 minute in all.");
    }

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
