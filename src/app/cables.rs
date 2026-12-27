//! Virtual cables: finding out which two devices are the ends of one cable, which programs are on
//! them, and whether something is plugged in the wrong way. Only reads; Windows is never changed.

use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::core::{Interface, PCWSTR, PWSTR};

use super::board::Board;
use super::config::{Dest, Patch, Source, TestSettings, split_name};
use super::devices::{Kind, with_ids};

/// A device as Windows lists it.
#[derive(Clone, Debug, Default)]
pub struct End {
    /// The name ShackPatch uses for it, see `devices::names`.
    pub name: String,
    /// The name other programs show.
    pub windows: String,
    /// The hardware or driver behind it. Both ends of a cable have the same one.
    pub device: Option<String>,
}

/// A program that has a device open.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct User {
    pub name: String,
    pid: u32,
    /// Sound is running. Otherwise the program is there, but silent.
    pub active: bool,
}

/// What is played into it comes out of the recording device.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Cable {
    /// Playback devices that lead into it, the main one first. VB-CABLE has a second one for
    /// 16 channels.
    pub play: Vec<String>,
    pub record: String,
    /// Names of the main two as other programs show them.
    pub play_name: String,
    pub record_name: String,
    /// VoiceMeeter: its own settings decide what comes out.
    pub mixer: bool,
    /// Windows plays its own sounds, and those of most programs, into it.
    pub is_default: bool,
    /// Programs that record from it.
    pub listeners: Vec<User>,
    /// Programs that play into it.
    pub players: Vec<User>,
}

/// Everything the window needs to know.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Cables {
    /// False until the first look.
    pub checked: bool,
    pub list: Vec<Cable>,
}

/// Drivers known to be virtual cables. Sharing a device is not enough: a headset does that too.
const DRIVERS: [&str; 5] =
    ["vb-audio virtual cable", "vb-audio cable ", "vb-audio hi-fi cable", "vb-audio voicemeeter", "virtual audio cable"];

/// The driver part of a name, without the number Windows puts before a second one: "2- ".
fn driver(windows: &str) -> String {
    let d = split_name(windows).1.to_lowercase();
    match d.split_once("- ") {
        Some((n, rest)) if n.parse::<u32>().is_ok() => rest.into(),
        _ => d,
    }
}

fn is_cable_driver(windows: &str) -> bool {
    let d = driver(windows);
    DRIVERS.iter().any(|k| d.starts_with(k))
}

/// Which cable a name says it is, for names as the driver gave them. The second value is false for
/// an extra way in.
fn named(kind: Kind, windows: &str) -> Option<(String, bool)> {
    let head = split_name(windows).0.to_lowercase();
    if driver(windows).starts_with("virtual audio cable") {
        // "Line 1" at both ends.
        return Some((head, true));
    }
    match kind {
        Kind::Playback => head
            .strip_suffix(" input")
            .map(|h| (h.into(), true))
            .or_else(|| head.split_once(" in 16").map(|(h, _)| (h.into(), false))),
        Kind::Capture => head.strip_suffix(" output").map(|h| (h.into(), true)),
    }
}

/// Finds the pairs. Whatever does not fit together for certain is left out.
pub fn pair(playbacks: &[End], captures: &[End]) -> Vec<Cable> {
    let known = |e: &&End| is_cable_driver(&e.windows);
    let playbacks: Vec<&End> = playbacks.iter().filter(known).collect();
    let captures: Vec<&End> = captures.iter().filter(known).collect();
    let same = |a: &End, b: &End| match (&a.device, &b.device) {
        (Some(a), Some(b)) => a == b,
        // Windows did not say. The driver's name includes the number of a second copy.
        _ => split_name(&a.windows).1 == split_name(&b.windows).1,
    };
    let mut out = vec![];
    for r in &captures {
        let ins: Vec<&&End> = playbacks.iter().filter(|p| same(p, r)).collect();
        let outs = captures.iter().filter(|c| same(c, r)).count();
        let name = named(Kind::Capture, &r.windows).map(|n| n.0);
        let mut play: Vec<(bool, &End)> = ins
            .iter()
            .filter_map(|p| {
                let (n, main) = named(Kind::Playback, &p.windows)?;
                (Some(n) == name).then_some((main, **p))
            })
            .collect();
        // Renamed in Windows: the device still tells, if it has just one of each.
        if play.is_empty() && ins.len() == 1 && outs == 1 && ins[0].device.is_some() && r.device.is_some() {
            play.push((true, *ins[0]));
        }
        play.sort_by_key(|(main, _)| !main);
        let mains = play.iter().filter(|(main, _)| *main).count();
        let twins = captures.iter().filter(|c| same(c, r) && named(Kind::Capture, &c.windows).map(|n| n.0) == name);
        if mains != 1 || (outs > 1 && twins.count() > 1) {
            continue;
        }
        out.push(Cable {
            play: play.iter().map(|(_, e)| e.name.clone()).collect(),
            record: r.name.clone(),
            play_name: play[0].1.windows.clone(),
            record_name: r.windows.clone(),
            mixer: driver(&r.windows).starts_with("vb-audio voicemeeter"),
            is_default: false,
            listeners: vec![],
            players: vec![],
        });
    }
    out
}

/// Something about a cable that the user probably does not want.
#[derive(Clone, Debug, PartialEq)]
pub enum Problem {
    /// What comes out goes straight back in.
    Loop,
    /// Both ends have a cord, so ShackPatch hears its own sound instead of a program's.
    BothEnds,
    /// All Windows sounds go into it.
    Default,
    /// Several cords lead into it.
    Mixed(Vec<Source>),
}

impl Cable {
    pub fn is_in(&self, d: &Dest) -> bool {
        matches!(d, Dest::Playback(n) if self.play.contains(n))
    }

    /// Also true for the sound on its playback end, which is the same sound.
    pub fn is_out(&self, s: &Source) -> bool {
        match s {
            Source::Capture(n) | Source::Left(n) | Source::Right(n) => *n == self.record,
            Source::Loopback(n) => self.play.contains(n),
            _ => false,
        }
    }

    /// The cords that lead into it, and those that come out of it.
    pub fn cords<'a>(&self, patches: &'a [Patch]) -> (Vec<&'a Patch>, Vec<&'a Patch>) {
        let into = patches.iter().filter(|p| self.is_in(&p.to)).collect();
        (into, patches.iter().filter(|p| self.is_out(&p.from)).collect())
    }

    pub fn is_free(&self, patches: &[Patch]) -> bool {
        let (a, b) = self.cords(patches);
        a.is_empty() && b.is_empty() && self.listeners.is_empty() && self.players.is_empty()
    }

    pub fn problems(&self, patches: &[Patch]) -> Vec<Problem> {
        let (into, out) = self.cords(patches);
        let mut found = vec![];
        if into.iter().any(|p| self.is_out(&p.from)) {
            found.push(Problem::Loop);
        } else if !into.is_empty() && !out.is_empty() {
            found.push(Problem::BothEnds);
        }
        if self.is_default {
            found.push(Problem::Default);
        }
        if into.len() > 1 {
            found.push(Problem::Mixed(into.iter().map(|p| p.from.clone()).collect()));
        }
        found
    }
}

impl Cables {
    pub fn leading_to(&self, d: &Dest) -> Option<&Cable> {
        self.list.iter().find(|c| c.is_in(d))
    }

    pub fn out_of(&self, s: &Source) -> Option<&Cable> {
        self.list.iter().find(|c| c.is_out(s))
    }
}

/// The driver instance in a device path: "{2}.\\?\root#media#0000#{...}\wave" has "root#media#0000".
fn instance(path: &str) -> Option<String> {
    let rest = path.split_once(r"\\?\")?.1;
    Some(rest.split("#{").next()?.to_lowercase())
}

/// Takes over a string that Windows allocated.
fn take(s: PWSTR) -> Option<String> {
    let text = unsafe { s.to_string() }.ok();
    unsafe { CoTaskMemFree(Some(s.0 as _)) };
    text
}

fn device_behind(d: &IMMDevice) -> Option<String> {
    unsafe {
        let topology: IDeviceTopology = d.Activate(CLSCTX_ALL, None).ok()?;
        instance(&take(topology.GetConnector(0).ok()?.GetDeviceIdConnectedTo().ok()?)?)
    }
}

/// File name of a running program without ".exe".
fn program(pid: u32) -> Option<String> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let (mut buf, mut len) = ([0u16; 1024], 1024);
        let done = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len);
        let _ = CloseHandle(h);
        done.ok()?;
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        Some(std::path::Path::new(&path).file_stem()?.to_string_lossy().into())
    }
}

/// The name people know a program by, if its file name is not it.
fn known_as(file: &str) -> String {
    let known = [
        ("wsjtx", "WSJT-X"),
        ("jtdx", "JTDX"),
        ("js8call", "JS8Call"),
        ("fldigi", "Fldigi"),
        ("mmtty", "MMTTY"),
        ("mmsstv", "MMSSTV"),
        ("n1mmlogger.net", "N1MM Logger"),
        ("chrome", "Google Chrome"),
        ("msedge", "Microsoft Edge"),
        ("msedgewebview2", "Microsoft Edge"),
        ("firefox", "Firefox"),
    ];
    let lower = file.to_lowercase();
    known.iter().find(|(f, _)| *f == lower).map_or(file.into(), |(_, n)| n.to_string())
}

/// Programs that have this device open, without this one.
fn users(d: &IMMDevice) -> windows::core::Result<Vec<User>> {
    let mut out: Vec<User> = vec![];
    unsafe {
        let manager: IAudioSessionManager2 = d.Activate(CLSCTX_ALL, None)?;
        let sessions = manager.GetSessionEnumerator()?;
        for i in 0..sessions.GetCount()? {
            let s: IAudioSessionControl2 = sessions.GetSession(i)?.cast()?;
            let state = s.GetState()?;
            let pid = s.GetProcessId().unwrap_or(0);
            // Expired: the program has closed the device. No process: Windows' own beeps.
            if state == AudioSessionStateExpired || pid == 0 || pid == std::process::id() {
                continue;
            }
            let active = state == AudioSessionStateActive;
            if let Some(u) = out.iter_mut().find(|u| u.pid == pid) {
                u.active |= active;
            } else if let Some(name) = program(pid) {
                out.push(User { name: known_as(&name), pid, active });
            }
        }
    }
    out.sort_by(|a, b| b.active.cmp(&a.active).then(a.name.cmp(&b.name)));
    Ok(out)
}

struct Windows {
    enumerator: IMMDeviceEnumerator,
}

/// One device with the interface to ask more about it.
struct Endpoint {
    end: End,
    id: String,
    device: IMMDevice,
}

impl Windows {
    fn new() -> Result<Windows> {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            Ok(Windows { enumerator: CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)? })
        }
    }

    fn endpoints(&self, kind: Kind) -> Result<Vec<Endpoint>> {
        let mut out = vec![];
        for (name, windows, id) in with_ids(kind)? {
            let wide: Vec<u16> = id.encode_utf16().chain([0]).collect();
            // It may have been unplugged just now.
            if let Ok(device) = unsafe { self.enumerator.GetDevice(PCWSTR(wide.as_ptr())) } {
                let behind = is_cable_driver(&windows).then(|| device_behind(&device)).flatten();
                out.push(Endpoint { end: End { name, windows, device: behind }, id, device });
            }
        }
        Ok(out)
    }

    fn default_playback(&self) -> Option<String> {
        unsafe { take(self.enumerator.GetDefaultAudioEndpoint(eRender, eConsole).ok()?.GetId().ok()?) }
    }

    fn look(&self) -> Result<Cables> {
        let (play, record) = (self.endpoints(Kind::Playback)?, self.endpoints(Kind::Capture)?);
        let ends = |v: &[Endpoint]| v.iter().map(|e| e.end.clone()).collect::<Vec<_>>();
        let mut list = pair(&ends(&play), &ends(&record));
        let default = self.default_playback();
        for c in &mut list {
            for p in play.iter().filter(|p| c.play.contains(&p.end.name)) {
                c.is_default |= default.as_ref() == Some(&p.id);
                c.players.extend(users(&p.device).unwrap_or_default());
            }
            if let Some(r) = record.iter().find(|r| r.end.name == c.record) {
                c.listeners = users(&r.device).unwrap_or_default();
            }
        }
        Ok(Cables { checked: true, list })
    }
}

/// The stand-ins of a test.
fn pretended(t: &TestSettings) -> Cables {
    let ends = |names: Vec<&String>| -> Vec<End> {
        names.iter().map(|n| End { name: n.to_string(), windows: n.to_string(), device: None }).collect()
    };
    let play = ends(t.pretend_outputs.iter().collect());
    let record = ends(t.pretend_inputs.iter().map(|i| &i.name).collect());
    let mut list = pair(&play, &record);
    let on = |names: &[String]| -> Vec<User> {
        let there = t.pretend_programs.iter().filter(|(_, d)| names.contains(d));
        there.map(|(name, _)| User { name: name.clone(), pid: 1, active: true }).collect()
    };
    for c in &mut list {
        c.is_default = t.pretend_default.as_ref().is_some_and(|d| c.play.contains(d));
        c.players = on(&c.play);
        c.listeners = on(std::slice::from_ref(&c.record));
    }
    Cables { checked: true, list }
}

/// A program like WSJT-X closes its output between transmissions. While it keeps running it is
/// still the one that uses this cable, only silent.
fn remember(before: &[User], now: &mut Vec<User>, running: impl Fn(u32) -> Option<String>) {
    for u in before {
        if !now.iter().any(|n| n.pid == u.pid) && running(u.pid).is_some_and(|n| known_as(&n) == u.name) {
            now.push(User { active: false, ..u.clone() });
        }
    }
}

/// Keeps `board.cables` up to date.
pub fn watch(board: &Arc<Board>) {
    let windows = Windows::new();
    while !board.stopping() {
        let pretend = board.config().test.clone().filter(|t| t.pretending());
        let found = match (&pretend, &windows) {
            (Some(t), _) => Some(pretended(t)),
            (None, Ok(w)) => w.look().ok(),
            (None, Err(_)) => None,
        };
        // If Windows cannot answer for a moment, the last answer stands.
        if let Some(mut new) = found {
            let mut old = board.cables.lock().unwrap();
            for c in &mut new.list {
                if let Some(o) = old.list.iter().find(|o| o.record == c.record) {
                    remember(&o.players, &mut c.players, program);
                }
            }
            if *old != new {
                *old = new;
                drop(old);
                board.redraw();
            }
        }
        for _ in 0..20 {
            if !board.stopping() {
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }
}

/// The `cables` command: what the check finds on this PC.
pub fn list() -> Result<()> {
    let w = Windows::new()?;
    let default = w.default_playback();
    for (title, kind) in [("Playback devices:", Kind::Playback), ("Recording devices:", Kind::Capture)] {
        println!("{title}");
        for e in w.endpoints(kind)? {
            println!("  {}{}", e.end.name, if default.as_ref() == Some(&e.id) { "  [Windows default]" } else { "" });
            if let Some(d) = &e.end.device {
                println!("      device behind it: {d}");
            }
            match users(&e.device) {
                Ok(u) if u.is_empty() => println!("      open in: no other program"),
                Ok(u) => {
                    for u in u {
                        println!("      open in: {} (process {}), {}", u.name, u.pid, if u.active { "running" } else { "silent" });
                    }
                }
                Err(e) => println!("      open in: Windows does not say ({e})"),
            }
        }
    }
    let found = w.look()?.list;
    println!("Cables: {}", found.len());
    for c in found {
        let names = |u: &[User]| u.iter().map(|u| u.name.clone()).collect::<Vec<_>>().join(", ");
        println!("  {}  ->  {}", c.play.join(" + "), c.record);
        println!("      played into by: {}", names(&c.players));
        println!("      listened to by: {}", names(&c.listeners));
        for p in c.problems(&[]) {
            println!("      warning: {p:?}");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ends(list: &[(&str, &str)]) -> Vec<End> {
        let end = |(n, d): &(&str, &str)| End {
            name: n.to_string(),
            windows: n.to_string(),
            device: (!d.is_empty()).then(|| d.to_string()),
        };
        list.iter().map(end).collect()
    }

    fn pairs(play: &[(&str, &str)], record: &[(&str, &str)]) -> Vec<(String, String)> {
        pair(&ends(play), &ends(record)).into_iter().map(|c| (c.play.join("+"), c.record)).collect()
    }

    const IN: &str = "CABLE Input (VB-Audio Virtual Cable)";
    const OUT: &str = "CABLE Output (VB-Audio Virtual Cable)";

    #[test]
    fn a_real_vb_cable_has_two_ways_in() {
        let wide = "CABLE In 16ch (VB-Audio Virtual Cable)";
        let found = pair(&ends(&[(wide, "m0"), (IN, "m0"), ("Speakers (Realtek(R) Audio)", "r")]), &ends(&[(OUT, "m0")]));
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].play, [IN, wide]);
        assert_eq!((found[0].play_name.as_str(), found[0].record.as_str()), (IN, OUT));
    }

    #[test]
    fn several_cables_are_kept_apart() {
        let play = [
            ("CABLE-B Input (VB-Audio Cable B)", "b"),
            ("CABLE-A Input (VB-Audio Cable A)", "a"),
            ("Hi-Fi Cable Input (VB-Audio Hi-Fi Cable)", ""),
            ("Line 1 (Virtual Audio Cable)", "v"),
            ("Line 2 (Virtual Audio Cable)", "v"),
            ("VoiceMeeter Input (VB-Audio VoiceMeeter VAIO)", "m"),
        ];
        let record = [
            ("CABLE-A Output (VB-Audio Cable A)", "a"),
            ("CABLE-B Output (VB-Audio Cable B)", "b"),
            ("Hi-Fi Cable Output (VB-Audio Hi-Fi Cable)", ""),
            ("Line 1 (Virtual Audio Cable)", "v"),
            ("Line 2 (Virtual Audio Cable)", "v"),
            ("VoiceMeeter Output (VB-Audio VoiceMeeter VAIO)", "m"),
        ];
        let found = pair(&ends(&play), &ends(&record));
        assert_eq!(found.len(), 6);
        for c in &found {
            let base = |n: &str| split_name(n).0.replace(" Input", "").replace(" Output", "");
            assert_eq!(base(&c.play[0]), base(&c.record));
            assert_eq!(c.mixer, c.record.starts_with("VoiceMeeter"));
        }
    }

    #[test]
    fn the_device_counts_for_more_than_the_name() {
        // Renamed in Windows, but the same device.
        assert_eq!(pairs(&[("To WSJT-X (VB-Audio Virtual Cable)", "m0")], &[(OUT, "m0")]).len(), 1);
        // The names fit, but Windows says these are two devices.
        assert!(pairs(&[(IN, "m0")], &[(OUT, "m1")]).is_empty());
        // Without a device, a changed name could be anything.
        assert!(pairs(&[("To WSJT-X (VB-Audio Virtual Cable)", "")], &[(OUT, "")]).is_empty());
        // A second copy of the same driver.
        let (in2, out2) = ("CABLE Input (2- VB-Audio Virtual Cable)", "CABLE Output (2- VB-Audio Virtual Cable)");
        let found = pairs(&[(IN, ""), (in2, "")], &[(out2, ""), (OUT, "")]);
        assert_eq!(found, [(in2.into(), out2.into()), (IN.into(), OUT.into())]);
    }

    #[test]
    fn ordinary_devices_are_never_a_cable() {
        // A headset has both on one device, and so have programs that fake a sound card.
        for (a, b) in [
            ("Headphones (USB headset)", "Microphone (USB headset)"),
            ("Speakers (microHAM USB CODEC)", "Line (microHAM USB CODEC)"),
            ("Speakers (Steam Streaming Microphone)", "Microphone (Steam Streaming Microphone)"),
            ("CABLE Input (Realtek)", "CABLE Output (Realtek)"),
        ] {
            assert!(pairs(&[(a, "x")], &[(b, "x")]).is_empty(), "{a}");
        }
        // Half a cable.
        assert!(pairs(&[(IN, "m0")], &[]).is_empty());
        assert!(pairs(&[], &[(OUT, "m0")]).is_empty());
        // The newer VoiceMeeter has several outputs, and its own settings decide which one it is.
        let v = "Voicemeeter Input (VB-Audio Voicemeeter VAIO)";
        let outs = [("Voicemeeter Out B1 (VB-Audio Voicemeeter VAIO)", "m"), ("Voicemeeter Out B2 (VB-Audio Voicemeeter VAIO)", "m")];
        assert!(pairs(&[(v, "m")], &outs).is_empty());
    }

    #[test]
    fn the_device_is_read_from_the_path() {
        let path = r"{2}.\\?\ROOT#MEDIA#0001#{6994ad04-93ef-11d0-a3cc-00a0c9223196}\vbcable";
        assert_eq!(instance(path).as_deref(), Some("root#media#0001"));
        assert_eq!(instance("nonsense"), None);
    }

    fn cable() -> Cable {
        pair(&ends(&[(IN, "m0")]), &ends(&[(OUT, "m0")])).remove(0)
    }

    fn cord(from: Source, to: Dest) -> Patch {
        Patch { from, to }
    }

    #[test]
    fn normal_use_gives_no_warning() {
        let radio = Source::Capture("Line".into());
        let c = cable();
        assert!(c.problems(&[]).is_empty());
        assert!(c.problems(&[cord(radio.clone(), Dest::Playback(IN.into()))]).is_empty());
        let out = [cord(Source::Capture(OUT.into()), Dest::Pc("b".into())), cord(Source::Capture(OUT.into()), Dest::Silent)];
        assert!(c.problems(&out).is_empty());
        assert!(c.is_free(&[cord(radio, Dest::Pc("b".into()))]));
        assert!(!c.is_free(&out));
    }

    #[test]
    fn both_ends_and_loops_are_noticed() {
        let into = |s| cord(s, Dest::Playback(IN.into()));
        let c = cable();
        let radio = Source::Line("b".into(), "Radio".into());
        assert_eq!(c.problems(&[into(radio), cord(Source::Left(OUT.into()), Dest::Pc("b".into()))]), [Problem::BothEnds]);
        assert_eq!(c.problems(&[into(Source::Capture(OUT.into()))]), [Problem::Loop]);
        assert_eq!(c.problems(&[into(Source::Loopback(IN.into()))]), [Problem::Loop]);
    }

    #[test]
    fn two_cords_into_one_cable_are_mixed() {
        let (a, b) = (Source::Line("b".into(), "Radio".into()), Source::Capture("Mic".into()));
        let patches = [a.clone(), b.clone()].map(|s| cord(s, Dest::Playback(IN.into())));
        assert_eq!(cable().problems(&patches), [Problem::Mixed(vec![a, b])]);
    }

    #[test]
    fn the_windows_default_is_noticed() {
        let c = Cable { is_default: true, ..cable() };
        assert_eq!(c.problems(&[]), [Problem::Default]);
    }

    #[test]
    fn a_silent_program_is_remembered_while_it_runs() {
        let u = |pid, active| User { name: "WSJT-X".into(), pid, active };
        let mut now = vec![];
        remember(&[u(5, true)], &mut now, |_| Some("wsjtx".into()));
        assert_eq!(now, [u(5, false)]);
        let mut now = vec![];
        remember(&[u(5, true)], &mut now, |_| None);
        assert!(now.is_empty());
    }
}
