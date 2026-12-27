//! Everything the app remembers, kept in `shackpatch.json` next to the program.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use shackpatch::pairing::SavedMember;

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

/// Something audio comes from. Devices are remembered by their Windows name.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", content = "name", rename_all = "lowercase")]
pub enum Source {
    /// A line from the other PC, by the label it gave.
    Line(String),
    Capture(String),
    /// One channel of an input device that the user split in two.
    Left(String),
    Right(String),
    /// Whatever is playing on this playback device.
    Loopback(String),
    Tone,
}

impl Source {
    /// Name on this PC, and the label the other PC sees.
    pub fn label(&self) -> String {
        match self {
            Source::Line(n) | Source::Capture(n) => n.clone(),
            Source::Left(n) => with_side(n, "left"),
            Source::Right(n) => with_side(n, "right"),
            Source::Loopback(n) => format!("Sound on {n}"),
            Source::Tone => "Test tone".into(),
        }
    }

    /// The inverse of `key`.
    pub fn from_key(key: &str) -> Option<Source> {
        let (kind, n) = key.split_once(':').unwrap_or((key, ""));
        Some(match kind {
            "line" => Source::Line(n.into()),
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
            Source::Line(n) => format!("line:{n}"),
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
#[serde(tag = "kind", content = "name", rename_all = "lowercase")]
pub enum Dest {
    Peer,
    Playback(String),
    /// Discards the audio. Only offered when `test.silent_destination` is set.
    Silent,
}

impl Dest {
    /// Where its `DeviceSettings` are kept.
    pub fn key(&self) -> String {
        match self {
            Dest::Peer => "peer".into(),
            Dest::Playback(n) => format!("out:{n}"),
            Dest::Silent => "silent".into(),
        }
    }

    pub fn device_name(&self) -> String {
        match self {
            Dest::Peer => "The other PC".into(),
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

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedPeer {
    pub id: Option<String>,
    pub name: Option<String>,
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

/// What the user decided about one device, or about one line from the other PC.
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
    /// Made-up programs, each with the pretend device it has open.
    pub pretend_programs: Vec<(String, String)>,
    /// The pretend output that Windows uses by default.
    pub pretend_default: Option<String>,
    /// Redraw as if the window were in front, or behind others, whatever it really is.
    pub in_front: Option<bool>,
    /// The code to show instead of a random one, so that a script can type it in another window.
    pub code: Option<String>,
    /// How long a code lasts, instead of two minutes.
    pub code_lasts_s: Option<f64>,
    /// A pretend GitHub on this PC, like http://127.0.0.1:8000. Without it, a test run never asks
    /// for newer versions.
    pub update_feed: Option<String>,
    /// Folder for a WAV file of what reaches each pretend output, one per cord.
    pub record_to: Option<PathBuf>,
}

impl TestSettings {
    pub fn pretending(&self) -> bool {
        !self.pretend_inputs.is_empty() || !self.pretend_outputs.is_empty()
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
    /// The PC on the board. Without a station, this is left over from a version without pairing.
    pub peer: Option<SavedPeer>,
    /// The station this PC is a member of.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub station: Option<SavedStation>,
    pub port: u16,
    pub buffer_ms: u32,
    pub look: Look,
    /// The user has finished choosing which devices to show.
    pub chosen: bool,
    /// Never empty after `load` or `default`.
    pub boards: Vec<SavedBoard>,
    /// Index of the board in use.
    pub board: usize,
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
            name: None,
            id: format!("{:016x}", random()),
            peer: None,
            station: None,
            port: DEFAULT_PORT,
            buffer_ms: 40,
            look: Look::Windows,
            chosen: false,
            boards: vec![SavedBoard { name: FIRST_BOARD.into(), patches: vec![] }],
            board: 0,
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
    pub fn display_name(&self) -> String {
        self.name.clone().unwrap_or_else(computer_name)
    }

    /// The id sent to other PCs. It includes the computer name because the settings file may be
    /// copied to the second PC along with the program.
    pub fn network_id(&self) -> String {
        format!("{}-{}", self.id, computer_name())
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
    /// from the other PC.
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

    /// Reads the file. A missing file gives defaults; a damaged one is set aside, not overwritten,
    /// and described in the second value. `listen_on` is the address given on the command line.
    pub fn load(path: &Path, listen_on: Option<std::net::IpAddr>, test: bool) -> (Config, Option<String>) {
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (Config::default(), None),
            Err(e) => return (Config::default(), Some(format!("Cannot read the settings: {e}"))),
        };
        match serde_json::from_str::<Config>(text.trim_start_matches('\u{feff}')) {
            Ok(mut c) => {
                // Stand-in devices never show up in normal use, whatever the file says.
                c.test.take_if(|_| !test);
                c.buffer_ms = c.buffer_ms.clamp(10, 500);
                c.port = c.port.max(1024);
                if !listen_on.unwrap_or(c.listen_on).is_loopback() {
                    c.forget_self();
                }
                if !text.contains("\"boards\"") {
                    // The older program cannot read boards, so keep it a copy to go back to.
                    let _ = std::fs::write(path.with_extension("before-boards.json"), &text);
                    c.boards = vec![SavedBoard { name: FIRST_BOARD.into(), patches: std::mem::take(&mut c.patches) }];
                }
                c.tidy_boards();
                (c, None)
            }
            Err(_) => {
                let aside = path.with_extension("damaged.json");
                let _ = std::fs::rename(path, &aside);
                let note = format!(
                    "The settings file was damaged, so ShackPatch started fresh. The old file is kept as {}.",
                    aside.file_name().unwrap_or_default().to_string_lossy()
                );
                (Config::default(), Some(note))
            }
        }
    }

    /// Makes sure there is a board in use, and that every cord has a colour.
    fn tidy_boards(&mut self) {
        if self.boards.is_empty() {
            self.boards = Config::default().boards;
        }
        self.board = self.board.min(self.boards.len() - 1);
        for p in self.patches().clone() {
            if !matches!(p.from, Source::Line(_)) {
                self.give_color(&p.from, &[]);
            }
        }
    }

    /// A settings file copied along to the other PC names that very PC as the other one.
    fn forget_self(&mut self) {
        let suffix = format!("-{}", computer_name());
        let is_self = |p: &SavedPeer| p.id.as_ref().is_some_and(|id| id.ends_with(&suffix));
        if self.peer.as_ref().is_some_and(is_self) {
            self.peer = None;
        }
        if let Some(s) = &mut self.station {
            s.members.retain(|m| !m.id.ends_with(&suffix));
        }
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let part = path.with_extension("part");
        std::fs::write(&part, serde_json::to_string_pretty(self)?)
            .and_then(|_| std::fs::rename(&part, path))
            .with_context(|| format!("cannot write {}", path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_copied_to_the_other_pc_do_not_link_it_to_itself() {
        let peer = |id: String| SavedPeer { id: Some(id), name: None };
        let mut c = Config { peer: Some(peer(format!("x-{}", computer_name()))), ..Config::default() };
        c.forget_self();
        assert_eq!(c.peer, None);
        c.peer = Some(peer("x-ELSEWHERE".into()));
        c.forget_self();
        assert!(c.peer.is_some());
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
        c.patches_mut().push(Patch { from: Source::Capture("Mic".into()), to: Dest::Peer });
        c.patches_mut().push(Patch { from: Source::Tone, to: Dest::Playback("Speakers".into()) });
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
        assert_eq!((c.port, c.buffer_ms, c.peer.is_some()), (47010, 60, true));
        let colors = [Source::Capture("Mic".into()), Source::Tone].map(|s| c.color(&s).unwrap());
        assert_ne!(colors[0], colors[1]);
        // A second start reads the new form and leaves the copy of the old one alone.
        c.save(&path).unwrap();
        assert_eq!(Config::load(&path, None, true).0, c);
        assert_eq!(std::fs::read_to_string(dir.join("s.before-boards.json")).unwrap(), old);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn stand_in_devices_need_the_test_flag() {
        let path = std::env::temp_dir().join(format!("shackpatch-flag-{}.json", std::process::id()));
        std::fs::write(&path, r#"{"boards":[],"test":{"pretend_outputs":["Speakers"],"code":"111111"}}"#).unwrap();
        assert!(Config::load(&path, None, true).0.test.is_some());
        assert!(Config::load(&path, None, false).0.test.is_none());
        std::fs::remove_file(&path).unwrap();
    }
}
