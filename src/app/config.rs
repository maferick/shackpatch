//! Everything the app remembers, kept in `shackpatch.json` next to the program.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use shackpatch::control::Setting;
use shackpatch::pairing::SavedMember;
use shackpatch::shared::Shared;

pub const DEFAULT_PORT: u16 = 47_000;
const FIRST_BOARD: &str = "Default";

/// Windows names look like "Line (USB Audio CODEC)": what it is, then the device it is on.
pub fn split_name(name: &str) -> (String, String) {
    match name.split_once(" (").and_then(|(a, b)| Some((a, b.strip_suffix(')')?))) {
        Some((a, b)) => (a.into(), b.into()),
        None => (name.into(), String::new()),
    }
}

/// "Line left (USB Audio CODEC)"
fn with_side(name: &str, side: &str) -> String {
    match split_name(name) {
        (a, b) if b.is_empty() => format!("{a} {side}"),
        (a, b) => format!("{a} {side} ({b})"),
    }
}

/// The sound of one program is kept as an input device with a name that no real device has:
/// "Sound from WSJT-X (one program)". Versions before 0.5 then see an input that is unplugged, and
/// keep its cords, name and colour. With a kind of its own they would call the settings damaged.
const ONE_PROGRAM: (&str, &str) = ("Sound from ", " (one program)");

/// The program, if this is not a device but the sound of one program.
pub fn program_in(name: &str) -> Option<&str> {
    name.strip_prefix(ONE_PROGRAM.0)?.strip_suffix(ONE_PROGRAM.1)
}

/// The inverse of `program_in`.
pub fn program_input(program: &str) -> String {
    format!("{}{program}{}", ONE_PROGRAM.0, ONE_PROGRAM.1)
}

/// How a `Source` or `Dest` is written in the settings. Before version 0.3 there was one other PC,
/// so `pc` was missing; the rest is the same, so that 0.2 can still read the cords.
#[derive(Serialize, Deserialize)]
struct Jack {
    kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pc: Option<String>,
}

impl Jack {
    fn new(kind: &str, name: Option<String>, pc: Option<String>) -> Jack {
        Jack { kind: kind.into(), name, pc }
    }

    fn name(self) -> Result<String, String> {
        self.name.ok_or(format!("a {} without a name", self.kind))
    }
}

/// Something audio comes from. Devices are remembered by their Windows name.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "Jack", into = "Jack")]
pub enum Source {
    /// A line from another PC: the id of that PC, and the label it gave the line.
    Line(String, String),
    /// Also the sound of one program, see `program_in`.
    Capture(String),
    /// One channel of an input device that the user split in two.
    Left(String),
    Right(String),
    /// Whatever is playing on this playback device.
    Loopback(String),
    Tone,
}

impl From<Source> for Jack {
    fn from(s: Source) -> Jack {
        match s {
            Source::Line(pc, n) => Jack::new("line", Some(n), Some(pc)),
            Source::Capture(n) => Jack::new("capture", Some(n), None),
            Source::Left(n) => Jack::new("left", Some(n), None),
            Source::Right(n) => Jack::new("right", Some(n), None),
            Source::Loopback(n) => Jack::new("loopback", Some(n), None),
            Source::Tone => Jack::new("tone", None, None),
        }
    }
}

impl TryFrom<Jack> for Source {
    type Error = String;

    fn try_from(mut j: Jack) -> Result<Source, String> {
        let pc = j.pc.take().unwrap_or_default();
        Ok(match j.kind.as_str() {
            "line" => Source::Line(pc, j.name()?),
            "capture" => Source::Capture(j.name()?),
            "left" => Source::Left(j.name()?),
            "right" => Source::Right(j.name()?),
            "loopback" => Source::Loopback(j.name()?),
            "tone" => Source::Tone,
            k => return Err(format!("no source is called {k}")),
        })
    }
}

/// The name of an input as people read it.
fn plain(name: &str) -> &str {
    program_in(name).map_or(name, |_| name.strip_suffix(ONE_PROGRAM.1).unwrap_or(name))
}

impl Source {
    /// Name on this PC, and the label other PCs see.
    pub fn label(&self) -> String {
        match self {
            Source::Line(_, n) => n.clone(),
            Source::Capture(n) => plain(n).into(),
            Source::Left(n) => with_side(plain(n), "left"),
            Source::Right(n) => with_side(plain(n), "right"),
            Source::Loopback(n) => format!("Sound on {n}"),
            Source::Tone => "Test tone".into(),
        }
    }

    /// The program this is the sound of, if it is that kind of input.
    pub fn program(&self) -> Option<&str> {
        match self {
            Source::Capture(n) | Source::Left(n) | Source::Right(n) => program_in(n),
            _ => None,
        }
    }

    /// The inverse of `key`.
    pub fn from_key(key: &str) -> Option<Source> {
        let (kind, n) = key.split_once(':').unwrap_or((key, ""));
        Some(match kind {
            "line" => {
                let (pc, label) = n.split_once(':').unwrap_or(("", n));
                Source::Line(pc.into(), label.into())
            }
            "in" => Source::Capture(n.into()),
            "left" => Source::Left(n.into()),
            "right" => Source::Right(n.into()),
            "sound" => Source::Loopback(n.into()),
            "tone" => Source::Tone,
            _ => return None,
        })
    }

    /// Where its `DeviceSettings` are kept.
    pub fn key(&self) -> String {
        match self {
            Source::Line(pc, n) => format!("line:{pc}:{n}"),
            Source::Capture(n) => format!("in:{n}"),
            Source::Left(n) => format!("left:{n}"),
            Source::Right(n) => format!("right:{n}"),
            Source::Loopback(n) => format!("sound:{n}"),
            Source::Tone => "tone".into(),
        }
    }
}

/// Something audio goes to.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "Jack", into = "Jack")]
pub enum Dest {
    /// Another PC, by its id. An empty id is whichever PC joins the station first.
    Pc(String),
    Playback(String),
    /// Discards the audio. Only offered when `test.silent_destination` is set.
    Silent,
}

impl From<Dest> for Jack {
    fn from(d: Dest) -> Jack {
        match d {
            Dest::Pc(pc) => Jack::new("peer", None, Some(pc)),
            Dest::Playback(n) => Jack::new("playback", Some(n), None),
            Dest::Silent => Jack::new("silent", None, None),
        }
    }
}

impl TryFrom<Jack> for Dest {
    type Error = String;

    fn try_from(mut j: Jack) -> Result<Dest, String> {
        let pc = j.pc.take().unwrap_or_default();
        Ok(match j.kind.as_str() {
            "peer" => Dest::Pc(pc),
            "playback" => Dest::Playback(j.name()?),
            "silent" => Dest::Silent,
            k => return Err(format!("no destination is called {k}")),
        })
    }
}

impl Dest {
    /// Where its `DeviceSettings` are kept.
    pub fn key(&self) -> String {
        match self {
            Dest::Pc(id) => format!("pc:{id}"),
            Dest::Playback(n) => format!("out:{n}"),
            Dest::Silent => "silent".into(),
        }
    }

    pub fn device_name(&self) -> String {
        match self {
            Dest::Pc(_) => "Another PC".into(),
            Dest::Playback(n) => n.clone(),
            Dest::Silent => "Silent test output".into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Patch {
    pub from: Source,
    pub to: Dest,
}

impl Patch {
    /// The other PC this cord has to do with, if any.
    pub fn pc(&self) -> Option<&String> {
        match (&self.from, &self.to) {
            (_, Dest::Pc(id)) | (Source::Line(id, _), _) => Some(id),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    #[default]
    Both,
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SourceSettings {
    pub channel: Channel,
    pub gain_db: f32,
}

/// The one other PC of versions before 0.3.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct SavedPeer {
    id: Option<String>,
    name: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedStation {
    pub name: String,
    /// The station key, protected by Windows. See `secret`.
    pub key: String,
    #[serde(default)]
    pub members: Vec<SavedMember>,
    /// A member that has made a new station key since, so that this one no longer links to it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_key_by: Option<String>,
}

/// What the user decided about one device, or about one line from another PC.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DeviceSettings {
    /// The user's own name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
    /// Shown on the board even without a cord.
    #[serde(skip_serializing_if = "is_false")]
    pub pinned: bool,
    /// An input whose left and right channel are two sources.
    #[serde(skip_serializing_if = "is_false")]
    pub split: bool,
    /// An output that keys or feeds a transmitter. Whether it is armed is never saved.
    #[serde(skip_serializing_if = "is_false")]
    pub transmit: bool,
    /// Colour of the cords from this source, as a number in the palette.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<u8>,
}

fn is_false(b: &bool) -> bool {
    !b
}

/// A named set of cords, for one activity.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SavedBoard {
    pub name: String,
    pub patches: Vec<Patch>,
    /// The id it has in the station, if it is not for this PC only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub station: Option<String>,
    /// It came from the station and was never in use here. The first time, it takes the cords that are
    /// in at that moment, so that nothing starts or stops.
    #[serde(default, skip_serializing_if = "is_false")]
    pub unused: bool,
    /// The name of the station that it was of, before that got a new key or this PC left it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub was_of: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Look {
    /// Light or dark, whichever Windows uses.
    #[default]
    Windows,
    Light,
    Dark,
}

/// How many cord colours there are. Red is not among them: that means transmit.
pub const COLORS: u8 = 6;

/// A made-up input for tests: a tone, so that no real device is opened.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PretendInput {
    pub name: String,
    pub level_db: f32,
    pub hz: f64,
    /// How deep it swells and fades, like speech. A few dB gives a nearly steady lamp.
    pub swing_db: f32,
    /// Another tone on the right channel. Without it the device is mono.
    pub right_hz: Option<f64>,
}

impl Default for PretendInput {
    fn default() -> Self {
        PretendInput { name: String::new(), level_db: -30.0, hz: 1000.0, swing_db: 4.0, right_hz: None }
    }
}

/// Switches for automated tests; absent in normal use.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TestSettings {
    pub silent_destination: bool,
    /// Check the firewall even when only listening on this PC itself.
    pub check_firewall: bool,
    /// When either list has something in it, Windows devices are neither listed nor opened, and
    /// these stand in for them. Sound to a pretend output is measured and thrown away.
    pub pretend_inputs: Vec<PretendInput>,
    pub pretend_outputs: Vec<String>,
    /// Made-up programs, each with the pretend device it has open. An empty device: it runs, but
    /// without sound.
    ///
    /// "Web Radio>Helper" is the program Helper that is only a part of Web Radio.
    pub pretend_programs: Vec<(String, String)>,
    /// Those of them that have their devices open but play nothing.
    pub pretend_quiet: Vec<String>,
    /// What Windows would have the pretend devices set to.
    pub pretend_settings: BTreeMap<String, Setting>,
    /// The pretend output that Windows uses by default.
    pub pretend_default: Option<String>,
    /// Behave like a Windows that cannot take the sound of one program.
    pub no_program_sound: bool,
    /// Redraw as if the window were in front, or behind others, whatever it really is.
    pub in_front: Option<bool>,
    /// The code to show instead of a random one, so that a script can type it in another window.
    pub code: Option<String>,
    /// How long a code lasts, instead of two minutes.
    pub code_lasts_s: Option<f64>,
    /// A pretend GitHub on this PC, like http://127.0.0.1:8000. Without it, a test run never asks
    /// for newer versions.
    pub update_feed: Option<String>,
    /// How many percent of all datagrams to lose on purpose, at random.
    pub lose_percent: f64,
    /// Send sound twice to versions before 0.4 as well, to see what they make of it.
    pub twice_to_old: bool,
    /// Folder for a WAV file of what reaches each pretend output, one per cord.
    pub record_to: Option<PathBuf>,
}

impl TestSettings {
    pub fn pretending(&self) -> bool {
        !self.pretend_inputs.is_empty() || !self.pretend_outputs.is_empty()
    }

    /// The made-up programs: name, the part of it that has the device, and the device.
    pub fn programs(&self) -> impl Iterator<Item = (&str, Option<&str>, &String)> {
        self.pretend_programs.iter().map(|(p, d)| match p.split_once('>') {
            Some((name, part)) => (name, Some(part), d),
            None => (p.as_str(), None, d),
        })
    }
}

/// Looking for newer versions.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdateSettings {
    /// Once a day.
    pub check: bool,
    /// Seconds since 1970.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_check: Option<u64>,
    /// The newest version that was found, if it was newer than the program then.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub newest: Option<String>,
}

impl Default for UpdateSettings {
    fn default() -> Self {
        UpdateSettings { check: true, last_check: None, newest: None }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// None means the Windows computer name.
    pub name: Option<String>,
    /// Random; tells PCs apart even when they have the same name.
    pub id: String,
    /// Only read, to move the cords over.
    #[serde(skip_serializing)]
    peer: Option<SavedPeer>,
    /// Names of other PCs by id, so that cords to a PC that is not in the station now can still say
    /// which one they wait for.
    pub pcs: BTreeMap<String, String>,
    /// The other PC of a version without pairing, until this PC is in a station.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unpaired: Option<String>,
    /// Ids of the PCs whose part of the strip is folded.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub folded: BTreeSet<String>,
    /// The settings file is there, but could not be read. Then it is not written either.
    #[serde(skip)]
    pub hands_off: bool,
    /// The station this PC is a member of.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub station: Option<SavedStation>,
    pub port: u16,
    pub buffer_ms: u32,
    pub look: Look,
    /// Closing the window leaves the program running, as an icon by the clock.
    pub keep_running: bool,
    /// The user knows about that icon.
    pub told_tray: bool,
    /// The user has finished choosing which devices to show.
    pub chosen: bool,
    /// Never empty after `load` or `default`.
    pub boards: Vec<SavedBoard>,
    /// Index of the board in use.
    pub board: usize,
    /// Which boards the station has, and which one it uses.
    #[serde(skip_serializing_if = "Shared::is_empty")]
    pub shared: Shared,
    /// This PC's cords on boards that were removed from the station, in case one comes back.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub removed: Vec<SavedBoard>,
    /// Send all sound to other PCs twice, against losses on the way.
    pub send_twice: bool,
    /// The cords of a settings file from before there were boards.
    #[serde(skip_serializing)]
    patches: Vec<Patch>,
    /// By source label.
    pub sources: BTreeMap<String, SourceSettings>,
    /// By `Source::key` or `Dest::key`.
    pub devices: BTreeMap<String, DeviceSettings>,
    pub updates: UpdateSettings,
    #[serde(skip_serializing_if = "is_any_address")]
    pub listen_on: std::net::IpAddr,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub test: Option<TestSettings>,
}

fn any_address() -> std::net::IpAddr {
    std::net::Ipv4Addr::UNSPECIFIED.into()
}

fn is_any_address(a: &std::net::IpAddr) -> bool {
    *a == any_address()
}

impl Default for Config {
    fn default() -> Self {
        Config {
            hands_off: false,
            name: None,
            id: format!("{:016x}", random()),
            peer: None,
            pcs: BTreeMap::new(),
            unpaired: None,
            folded: BTreeSet::new(),
            station: None,
            port: DEFAULT_PORT,
            buffer_ms: 40,
            look: Look::Windows,
            keep_running: true,
            told_tray: false,
            chosen: false,
            boards: vec![SavedBoard { name: FIRST_BOARD.into(), ..SavedBoard::default() }],
            board: 0,
            shared: Shared::default(),
            removed: vec![],
            send_twice: true,
            patches: vec![],
            sources: BTreeMap::new(),
            devices: BTreeMap::new(),
            updates: UpdateSettings::default(),
            listen_on: any_address(),
            test: None,
        }
    }
}

/// Random enough to tell PCs and streams apart; not for secrets.
pub fn random() -> u64 {
    use std::hash::{BuildHasher, Hasher, RandomState};
    RandomState::new().build_hasher().finish()
}

pub fn computer_name() -> String {
    std::env::var("COMPUTERNAME").unwrap_or_else(|_| "This PC".into())
}

impl Config {
    /// The programs whose sound has a cord on any board, or a pin.
    pub fn programs(&self) -> BTreeSet<String> {
        let pinned = self.devices.iter().filter(|(_, d)| d.pinned).filter_map(|(k, _)| Source::from_key(k));
        let corded = self.boards.iter().flat_map(|b| &b.patches).map(|p| p.from.clone());
        corded.chain(pinned).filter_map(|s| s.program().map(String::from)).collect()
    }

    pub fn display_name(&self) -> String {
        self.name.clone().unwrap_or_else(computer_name)
    }

    /// The id sent to other PCs. It includes the computer name because the settings file may be
    /// copied to the second PC along with the program.
    pub fn network_id(&self) -> String {
        format!("{}-{}", self.id, computer_name())
    }

    /// Points everything that has to do with one PC to another: cords, names and colours.
    fn repoint(&mut self, old: impl Fn(&str) -> bool, new: &str) {
        for b in self.boards.iter_mut().chain(&mut self.removed) {
            let mut kept: Vec<Patch> = vec![];
            for mut p in b.patches.drain(..) {
                if let Source::Line(pc, _) = &mut p.from
                    && old(pc)
                {
                    *pc = new.into();
                }
                if let Dest::Pc(pc) = &mut p.to
                    && old(pc)
                {
                    *pc = new.into();
                }
                if !kept.contains(&p) {
                    kept.push(p);
                }
            }
            b.patches = kept;
        }
        for (key, d) in std::mem::take(&mut self.devices) {
            let key = match Source::from_key(&key) {
                Some(Source::Line(pc, l)) if old(&pc) => Source::Line(new.into(), l).key(),
                _ => key,
            };
            self.devices.entry(key).or_insert(d);
        }
    }

    /// Takes over the names of the members. Cords that wait for whichever PC comes go to the
    /// first one. Names of PCs that nothing here has to do with any more are forgotten.
    pub fn know(&mut self, members: &[SavedMember]) {
        if let Some(first) = members.first() {
            self.repoint(str::is_empty, &first.id);
        }
        for m in members {
            self.pcs.insert(m.id.clone(), m.name.clone());
        }
        let used: BTreeSet<&String> = self.boards.iter().flat_map(|b| &b.patches).filter_map(Patch::pc).collect();
        let current = |id: &String| used.contains(id) || members.iter().any(|m| m.id == *id);
        self.pcs.retain(|id, _| current(id));
        self.folded.retain(current);
    }

    pub fn settings_for(&self, source: &Source) -> SourceSettings {
        let mut s = self.sources.get(&source.label()).copied().unwrap_or(SourceSettings {
            channel: Channel::Both,
            // The tone generator makes -6 dBFS, which is far too loud for a surprise.
            gain_db: if *source == Source::Tone { -24.0 } else { 0.0 },
        });
        match source {
            Source::Left(_) => s.channel = Channel::Left,
            Source::Right(_) => s.channel = Channel::Right,
            _ => {}
        }
        s
    }

    pub fn default_path() -> Result<PathBuf> {
        Ok(std::env::current_exe()?.with_file_name("shackpatch.json"))
    }

    pub fn device(&self, key: &str) -> DeviceSettings {
        self.devices.get(key).cloned().unwrap_or_default()
    }

    pub fn is_transmitter(&self, d: &Dest) -> bool {
        self.devices.get(&d.key()).is_some_and(|d| d.transmit)
    }

    /// The user's name for a source, or else its Windows name.
    pub fn title(&self, s: &Source) -> String {
        if let Some(a) = self.device(&s.key()).alias {
            return a;
        }
        // A half without a name of its own borrows the device's.
        let device = |n: &String| self.device(&Source::Capture(n.clone()).key()).alias;
        match s {
            Source::Left(n) => device(n).map_or(s.label(), |a| with_side(&a, "left")),
            Source::Right(n) => device(n).map_or(s.label(), |a| with_side(&a, "right")),
            _ => s.label(),
        }
    }

    pub fn dest_title(&self, d: &Dest) -> String {
        self.device(&d.key()).alias.unwrap_or_else(|| d.device_name())
    }

    /// The cords of the board in use.
    pub fn patches(&self) -> &Vec<Patch> {
        &self.boards[self.board].patches
    }

    pub fn patches_mut(&mut self) -> &mut Vec<Patch> {
        &mut self.boards[self.board].patches
    }

    /// The colour of a source, if it has one yet.
    pub fn color(&self, s: &Source) -> Option<u8> {
        self.devices.get(&s.key()).and_then(|d| d.color).map(|c| c % COLORS)
    }

    /// Gives a source that is about to get a cord its own colour. `taken` are colours of lines
    /// from other PCs.
    pub fn give_color(&mut self, s: &Source, taken: &[u8]) {
        if self.color(s).is_some() {
            return;
        }
        let on_board = self.patches().iter().filter_map(|p| self.color(&p.from));
        let used: Vec<u8> = on_board.chain(taken.iter().map(|c| c % COLORS)).collect();
        let count = |c: &u8| used.iter().filter(|u| *u == c).count();
        let color = (0..COLORS).min_by_key(count).unwrap_or(0);
        self.devices.entry(s.key()).or_default().color = Some(color);
    }

    /// Changes what is kept about one device. Without anything special it is forgotten.
    pub fn set_device(&mut self, key: &str, f: impl FnOnce(&mut DeviceSettings)) {
        f(self.devices.entry(key.into()).or_default());
        self.devices.retain(|_, d| *d != DeviceSettings::default());
    }

    /// Reads the file. A missing file gives defaults; a damaged one is set aside, not overwritten,
    /// and described in the second value. One that cannot be read or set aside is left alone, also
    /// later. `listen_on` is the address given on the command line.
    pub fn load(path: &Path, listen_on: Option<std::net::IpAddr>, test: bool) -> (Config, Option<String>) {
        let without = |why: String| {
            let note = format!(
                "{why} The file is left as it is. ShackPatch started without your settings, and does not save anything now. \
                 Quit ShackPatch and start it again."
            );
            (Config { hands_off: true, ..Config::default() }, Some(note))
        };
        let bytes = match patiently(|| std::fs::read(path)) {
            Ok(b) => b,
            Err(e) if e.kind() == ErrorKind::NotFound => return (Config::default(), None),
            Err(e) => return without(format!("Your settings cannot be read: {}.", in_words(&e))),
        };
        let text = String::from_utf8(bytes).ok();
        let read = text.and_then(|t| Some((serde_json::from_str::<Config>(t.trim_start_matches('\u{feff}')).ok()?, t)));
        match read {
            Some((mut c, text)) => {
                // Stand-in devices never show up in normal use, whatever the file says.
                c.test.take_if(|_| !test);
                c.buffer_ms = c.buffer_ms.clamp(10, 500);
                c.port = c.port.max(1024);
                // An older program cannot use all of the newer form, so keep it a copy to go back to. If
                // that fails, saving the newer form most likely fails too, and that is told.
                if !text.contains("\"boards\"") {
                    let _ = std::fs::write(path.with_extension("before-boards.json"), &text);
                    c.boards = vec![SavedBoard { name: FIRST_BOARD.into(), patches: std::mem::take(&mut c.patches), ..SavedBoard::default() }];
                } else if text.contains("\"peer\":") {
                    let _ = std::fs::write(path.with_extension("before-0.3.json"), &text);
                } else if !text.contains("\"send_twice\"") {
                    // 0.3 can open the newer form too. It then has all cords, but no longer knows which
                    // boards are the station's.
                    let _ = std::fs::write(path.with_extension("before-0.4.json"), &text);
                }
                if text.contains("\"peer\":") {
                    c.move_to_several_pcs();
                }
                if !listen_on.unwrap_or(c.listen_on).is_loopback() {
                    c.forget_self();
                }
                c.tidy_boards();
                (c, None)
            }
            None => {
                let names = (1..).map(|n| if n == 1 { "damaged.json".into() } else { format!("damaged-{n}.json") });
                let aside = names.map(|n| path.with_extension(n)).find(|p| !p.exists()).expect("there are more numbers than files");
                if let Err(e) = patiently(|| std::fs::rename(path, &aside)) {
                    return without(format!("Your settings file is damaged, and cannot be set aside: {}.", in_words(&e)));
                }
                let note = format!(
                    "The settings file was damaged, so ShackPatch started fresh. The old file is kept as {}.",
                    aside.file_name().unwrap_or_default().to_string_lossy()
                );
                (Config::default(), Some(note))
            }
        }
    }

    /// Before 0.3 there was one other PC, "the peer", and cords did not say which it was.
    fn move_to_several_pcs(&mut self) {
        for (key, d) in std::mem::take(&mut self.devices) {
            let key = key.strip_prefix("line:").map_or(key.clone(), |l| Source::Line(String::new(), l.into()).key());
            self.devices.insert(key, d);
        }
        if self.station.is_none() {
            self.unpaired = self.peer.as_ref().map(|p| p.name.clone().unwrap_or_else(|| "the other PC".into()));
        }
        let (id, name) = self.peer.take().map_or((None, None), |p| (p.id, p.name));
        let members = self.station.as_ref().map_or(vec![], |s| s.members.clone());
        let id = id.or_else(|| members.first().map(|m| m.id.clone())).unwrap_or_default();
        self.repoint(str::is_empty, &id);
        self.pcs.extend(name.map(|n| (id, n)));
        // Also forgets the name again if no cord needs it. Without a station nobody is known yet,
        // but the name helps to pair the same two PCs.
        if self.station.is_some() {
            self.know(&members);
        }
    }

    /// Makes sure there is a board in use, and that every cord has a colour.
    fn tidy_boards(&mut self) {
        if self.boards.is_empty() {
            self.boards = Config::default().boards;
        }
        self.board = self.board.min(self.boards.len() - 1);
        self.shared.clean();
        self.shared.no_later_than(super::station_boards::now_ms());
        if self.station.is_none() {
            self.part_from_boards();
        }
        self.settle();
        // The window refuses to pass a line on, but the file may have been edited.
        self.boards.iter_mut().for_each(|b| b.patches.retain(|p| !matches!((&p.from, &p.to), (Source::Line(..), Dest::Pc(_)))));
        for p in self.patches().clone() {
            if !matches!(p.from, Source::Line(..)) {
                self.give_color(&p.from, &[]);
            }
        }
    }

    /// A settings file copied along to another PC names that very PC as another one.
    fn forget_self(&mut self) {
        let suffix = format!("-{}", computer_name());
        self.repoint(|id| id.ends_with(&suffix), "");
        self.pcs.retain(|id, _| !id.ends_with(&suffix));
        if let Some(s) = &mut self.station {
            s.members.retain(|m| !m.id.ends_with(&suffix));
        }
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if self.hands_off {
            return Ok(());
        }
        let part = path.with_extension("part");
        let text = serde_json::to_string_pretty(self)?;
        let write = || {
            let mut f = File::create(&part)?;
            f.write_all(text.as_bytes())?;
            // On the disk before it takes the place of the old one, also if the power goes.
            f.sync_all()?;
            drop(f);
            std::fs::rename(&part, path)
        };
        write().with_context(|| format!("cannot write {}", path.display()))
    }
}

fn in_words(e: &std::io::Error) -> String {
    match e.raw_os_error() {
        Some(32 | 33) => "another program has the file open".into(),
        _ => e.to_string(),
    }
}

/// A virus scanner or a backup may have a file open for a moment, above all right after Windows
/// started.
fn patiently<T>(f: impl Fn() -> std::io::Result<T>) -> std::io::Result<T> {
    let end = Instant::now() + if cfg!(test) { Duration::from_millis(300) } else { Duration::from_secs(5) };
    loop {
        match f() {
            Err(e) if e.kind() != ErrorKind::NotFound && Instant::now() < end => std::thread::sleep(Duration::from_millis(100)),
            r => return r,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_copied_to_the_other_pc_do_not_link_it_to_itself() {
        let mut c = Config::default();
        let me = format!("x-{}", computer_name());
        for id in [me.as_str(), "x-ELSEWHERE"] {
            c.pcs.insert(id.into(), "PC".into());
            c.patches_mut().push(Patch { from: Source::Tone, to: Dest::Pc(id.into()) });
        }
        c.forget_self();
        assert_eq!(c.pcs.keys().collect::<Vec<_>>(), ["x-ELSEWHERE"]);
        assert_eq!(c.patches().iter().map(|p| p.pc().unwrap().as_str()).collect::<Vec<_>>(), ["", "x-ELSEWHERE"]);
    }

    #[test]
    fn halves_of_a_device_have_names_and_a_fixed_channel() {
        let mut c = Config::default();
        let left = Source::Left("Line (USB Audio CODEC)".into());
        assert_eq!(c.title(&left), "Line left (USB Audio CODEC)");
        assert_eq!(c.settings_for(&left).channel, Channel::Left);
        c.devices.entry("in:Line (USB Audio CODEC)".into()).or_default().alias = Some("Radio".into());
        assert_eq!(c.title(&left), "Radio left");
        c.devices.entry(left.key()).or_default().alias = Some("Main receiver".into());
        assert_eq!(c.title(&left), "Main receiver");
        assert_eq!(split_name("Line (2- High (tm) Audio)").1, "2- High (tm) Audio");
        assert_eq!(split_name("Plain"), ("Plain".into(), String::new()));
    }

    #[test]
    fn survives_a_round_trip_and_older_files() {
        let mut c = Config::default();
        c.patches_mut().push(Patch { from: Source::Capture("Mic".into()), to: Dest::Pc("b".into()) });
        c.patches_mut().push(Patch { from: Source::Tone, to: Dest::Playback("Speakers".into()) });
        c.patches_mut().push(Patch { from: Source::Line("b".into(), "Voice: 2".into()), to: Dest::Silent });
        for s in [Source::Line("b".into(), "Voice: 2".into()), Source::Tone, Source::Left("Mic".into())] {
            assert_eq!(Source::from_key(&s.key()), Some(s));
        }
        c.sources.insert("Mic".into(), SourceSettings { channel: Channel::Left, gain_db: 3.0 });
        let text = serde_json::to_string(&c).unwrap();
        assert_eq!(serde_json::from_str::<Config>(&text).unwrap(), c);
        assert!(!text.contains("listen_on") && !text.contains("test\":"));
        let old: Config = serde_json::from_str("{\"port\": 5000}").unwrap();
        assert_eq!((old.port, old.buffer_ms, old.station, old.updates.check), (5000, 40, None, true));
    }

    #[test]
    fn cords_from_before_boards_become_the_default_board() {
        let dir = std::env::temp_dir().join(format!("shackpatch-test-{:x}", random()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("s.json");
        let old = r#"{"name":"RADIO-PC","id":"ab","port":47010,"buffer_ms":60,"show_computer_sound":true,
            "peer":{"id":"x","name":"SHACK","address":"10.0.0.2:47000"},
            "patches":[{"from":{"kind":"capture","name":"Mic"},"to":{"kind":"peer"}},
                       {"from":{"kind":"tone"},"to":{"kind":"playback","name":"Speakers"}}],
            "sources":{"Mic":{"channel":"left","gain_db":3.0}}}"#;
        std::fs::write(&path, old).unwrap();
        let (c, note) = Config::load(&path, None, true);
        assert_eq!(note, None);
        assert_eq!((c.boards.len(), c.boards[0].name.as_str(), c.patches().len()), (1, "Default", 2));
        assert_eq!(c.settings_for(&Source::Capture("Mic".into())), SourceSettings { channel: Channel::Left, gain_db: 3.0 });
        assert_eq!((c.port, c.buffer_ms), (47010, 60));
        let colors = [Source::Capture("Mic".into()), Source::Tone].map(|s| c.color(&s).unwrap());
        assert_ne!(colors[0], colors[1]);
        assert_eq!((c.patches()[0].to.clone(), c.unpaired.as_deref()), (Dest::Pc("x".into()), Some("SHACK")));
        // A second start reads the new form and leaves the copy of the old one alone.
        c.save(&path).unwrap();
        assert_eq!(Config::load(&path, None, true).0, c);
        assert_eq!(std::fs::read_to_string(dir.join("s.before-boards.json")).unwrap(), old);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_settings_file_that_cannot_be_read_is_never_written_over() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = std::env::temp_dir().join(format!("shackpatch-test-{:x}", random()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("s.json");
        std::fs::write(&path, r#"{"port":47010}"#).unwrap();
        let hold = |share| std::fs::OpenOptions::new().read(true).share_mode(share).open(&path).unwrap();
        // Somebody has it open and lets nobody else in, for longer than we wait.
        let held = hold(0);
        let (c, note) = Config::load(&path, None, false);
        assert!(c.hands_off && note.is_some_and(|n| n.contains("does not save anything") && n.contains("another program has")));
        drop(held);
        c.save(&path).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), br#"{"port":47010}"#);
        // For a moment only: nobody notices.
        let held = hold(0);
        let other = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(150));
            drop(held);
        });
        let (c, note) = Config::load(&path, None, false);
        assert_eq!((c.port, c.hands_off, note), (47010, false, None));
        other.join().unwrap();

        // Damaged, as text or as bytes: each is kept under a name of its own.
        for (bytes, kept) in [(&b"{\"port\":"[..], "s.damaged.json"), (b"\xff\xfe{}", "s.damaged-2.json")] {
            std::fs::write(&path, bytes).unwrap();
            let (c, note) = Config::load(&path, None, false);
            assert!(!c.hands_off && note.unwrap().contains(kept));
            assert!(!path.exists() && std::fs::read(dir.join(kept)).unwrap() == bytes);
        }
        // Damaged, and it cannot be renamed: it stays, also when the program saves.
        std::fs::write(&path, "junk").unwrap();
        let held = hold(1);
        let (c, note) = Config::load(&path, None, false);
        assert!(c.hands_off && note.unwrap().contains("cannot be set aside"));
        drop(held);
        c.save(&path).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"junk");
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// What 0.6.1 adds is left out unless it is needed, and 0.6.0 skips what it does not know.
    #[test]
    fn settings_of_0_6_1_have_nothing_that_0_6_0_stumbles_over() {
        #[derive(Deserialize)]
        struct Board060 {
            name: String,
            patches: Vec<Patch>,
            station: Option<String>,
        }
        let plain = serde_json::to_string(&Config::default()).unwrap();
        assert!(!["unused", "was_of", "hands_off"].iter().any(|n| plain.contains(n)));
        let b = SavedBoard { name: "FT8".into(), station: Some("7".into()), unused: true, was_of: Some("PI4XYZ".into()), ..SavedBoard::default() };
        let old: Board060 = serde_json::from_str(&serde_json::to_string(&b).unwrap()).unwrap();
        assert_eq!((old.name.as_str(), old.patches.len(), old.station.as_deref()), ("FT8", 0, Some("7")));
    }

    /// A settings file as version 0.2.0 writes it.
    fn of_0_2(peer: &str, members: &str) -> String {
        format!(r#"{{"name":null,"id":"ab","peer":{peer},"station":{{"name":"PI4XYZ","key":"00","members":[{members}]}},
            "port":47000,"buffer_ms":40,"look":"windows","chosen":true,
            "boards":[{{"name":"Default","patches":[
                {{"from":{{"kind":"capture","name":"Mic"}},"to":{{"kind":"peer"}}}},
                {{"from":{{"kind":"line","name":"Line: 1"}},"to":{{"kind":"playback","name":"Speakers"}}}}]}},
              {{"name":"FT8","patches":[{{"from":{{"kind":"tone"}},"to":{{"kind":"peer"}}}}]}}],
            "board":1,"sources":{{}},
            "devices":{{"line:Line: 1":{{"alias":"Radio","color":2}},"in:Mic":{{"alias":"Voice","pinned":true}},
                      "out:Speakers":{{"transmit":true}}}},
            "updates":{{"check":true}}}}"#)
    }

    fn load(text: &str) -> (Config, String) {
        let dir = std::env::temp_dir().join(format!("shackpatch-test-{:x}", random()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("s.json"), text).unwrap();
        let (c, note) = Config::load(&dir.join("s.json"), None, false);
        assert_eq!(note, None);
        c.save(&dir.join("s.json")).unwrap();
        assert_eq!(Config::load(&dir.join("s.json"), None, false).0, c);
        let kept = std::fs::read_to_string(dir.join("s.before-0.3.json")).unwrap_or_default();
        std::fs::remove_dir_all(dir).unwrap();
        (c, kept)
    }

    #[test]
    fn settings_of_0_2_move_over_to_the_pc_that_was_on_the_board() {
        let (b, d) = (r#"{"id":"b-B","name":"B","address":"10.0.0.2:47000"}"#, r#"{"id":"d-D","name":"D"}"#);
        let old = of_0_2(r#"{"id":"d-D","name":"D"}"#, &format!("{b},{d}"));
        let (c, kept) = load(&old);
        assert_eq!(kept, old);
        let line = Source::Line("d-D".into(), "Line: 1".into());
        assert_eq!((c.board, c.boards[1].name.as_str()), (1, "FT8"));
        assert_eq!(c.boards[0].patches, [
            Patch { from: Source::Capture("Mic".into()), to: Dest::Pc("d-D".into()) },
            Patch { from: line.clone(), to: Dest::Playback("Speakers".into()) },
        ]);
        assert_eq!(c.boards[1].patches, [Patch { from: Source::Tone, to: Dest::Pc("d-D".into()) }]);
        assert_eq!((c.title(&line), c.color(&line)), ("Radio".into(), Some(2)));
        assert_eq!((c.title(&Source::Capture("Mic".into())), c.device("in:Mic").pinned), ("Voice".into(), true));
        assert!(c.is_transmitter(&Dest::Playback("Speakers".into())) && c.unpaired.is_none());
        assert_eq!(c.pcs.len(), 2);

        // Nobody on the board: the cords wait for whoever comes first.
        let mut c = load(&of_0_2("null", "")).0;
        assert_eq!(c.boards[1].patches[0].to, Dest::Pc(String::new()));
        c.know(&[SavedMember { id: "b-B".into(), name: "B".into(), address: None }]);
        assert_eq!(c.boards[1].patches[0].to, Dest::Pc("b-B".into()));
        assert_eq!(c.title(&Source::Line("b-B".into(), "Line: 1".into())), "Radio");
        // B leaves, D comes: the cords stay with B, and so does its name.
        c.know(&[SavedMember { id: "d-D".into(), name: "D".into(), address: None }]);
        assert_eq!((c.boards[1].patches[0].to.clone(), c.pcs["b-B"].as_str()), (Dest::Pc("b-B".into()), "B"));
        c.boards.iter_mut().for_each(|b| b.patches.clear());
        c.know(&[]);
        assert!(c.pcs.is_empty());
    }

    /// The settings of 0.3.0 as it saves them, and of 0.4 as 0.3.0 reads and saves them again.
    #[test]
    fn settings_move_between_0_3_and_0_4_without_losing_cords() {
        let mut new = load(&of_0_2(r#"{"id":"d-D","name":"D"}"#, r#"{"id":"d-D","name":"D"}"#)).0;
        let as_0_3 = |c: &Config| {
            let mut v = serde_json::to_value(c).unwrap();
            for field in ["shared", "removed", "send_twice"] {
                v.as_object_mut().unwrap().remove(field);
            }
            v["boards"].as_array_mut().unwrap().iter_mut().for_each(|b| {
                b.as_object_mut().unwrap().remove("station");
            });
            v.to_string()
        };
        let dir = std::env::temp_dir().join(format!("shackpatch-test-{:x}", random()));
        std::fs::create_dir_all(&dir).unwrap();
        let (path, kept) = (dir.join("s.json"), dir.join("s.before-0.4.json"));
        let old = as_0_3(&new);
        std::fs::write(&path, &old).unwrap();
        let (c, note) = Config::load(&path, None, false);
        assert_eq!((&c, note), (&new, None));
        assert_eq!(std::fs::read_to_string(&kept).unwrap(), old);
        assert!(c.send_twice && c.boards.iter().all(|b| b.station.is_none()));

        // With a station board. A second start makes no second copy.
        new.share_board("me");
        new.save(&path).unwrap();
        assert_eq!(Config::load(&path, None, false).0, new);
        assert_eq!(std::fs::read_to_string(&kept).unwrap(), old);
        // 0.3 gives every cord back, and only forgets that a board was the station's.
        std::fs::write(&path, as_0_3(&new)).unwrap();
        let (back, _) = Config::load(&path, None, false);
        assert_eq!((back.board, back.patches()), (new.board, new.patches()));
        assert!(back.shared.is_empty() && back.board_now().station.is_none());
        // The station's list makes it the station's again, with the same cords.
        let mut back = back;
        back.hear(&new.shared).unwrap();
        assert_eq!(back.boards, new.boards);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn older_versions_see_the_sound_of_a_program_as_an_unplugged_input() {
        let s = Source::Capture(program_input("WSJT-X"));
        assert_eq!((s.program(), s.label()), (Some("WSJT-X"), "Sound from WSJT-X".into()));
        assert_eq!(Source::Left(program_input("WSJT-X")).label(), "Sound from WSJT-X left");
        assert_eq!(Source::from_key(&s.key()), Some(s.clone()));
        assert_eq!(serde_json::to_string(&s).unwrap(), r#"{"kind":"capture","name":"Sound from WSJT-X (one program)"}"#);
        // Cords on any board count, and so do pins.
        let mut c = Config::default();
        c.boards.push(SavedBoard { patches: vec![Patch { from: s, to: Dest::Silent }], ..SavedBoard::default() });
        c.devices.entry(Source::Capture(program_input("Fldigi")).key()).or_default().pinned = true;
        c.devices.entry(Source::Capture(program_input("JTDX")).key()).or_default().color = Some(1);
        assert_eq!(c.programs().into_iter().collect::<Vec<_>>(), ["Fldigi", "WSJT-X"]);
    }

    #[test]
    fn version_0_2_can_still_read_the_cords() {
        #[derive(Debug, PartialEq, Deserialize)]
        #[serde(tag = "kind", content = "name", rename_all = "lowercase")]
        enum Old {
            Peer,
            Line(String),
            Capture(String),
        }
        let old = |j: String| serde_json::from_str::<Old>(&j).unwrap();
        assert_eq!(old(serde_json::to_string(&Dest::Pc("b".into())).unwrap()), Old::Peer);
        assert_eq!(old(serde_json::to_string(&Source::Line("b".into(), "Mic".into())).unwrap()), Old::Line("Mic".into()));
        assert_eq!(old(serde_json::to_string(&Source::Capture("Mic".into())).unwrap()), Old::Capture("Mic".into()));
    }

    #[test]
    fn stand_in_devices_need_the_test_flag() {
        let path = std::env::temp_dir().join(format!("shackpatch-flag-{}.json", std::process::id()));
        std::fs::write(&path, r#"{"boards":[],"test":{"pretend_outputs":["Speakers"],"code":"111111"}}"#).unwrap();
        assert!(Config::load(&path, None, true).0.test.is_some());
        assert!(Config::load(&path, None, false).0.test.is_none());
        std::fs::remove_file(&path).unwrap();
        std::fs::remove_file(path.with_extension("before-0.4.json")).unwrap();
    }
}
