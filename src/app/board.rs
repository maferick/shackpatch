//! The switchboard behind the window: holds the settings and the wanted patches, and hands them
//! to two sets of background threads, `net` (the other PCs) and `patching` (sound devices).
//!
//! "Board" here is the whole switchboard. The user's boards, named sets of cords, are the
//! `SavedBoard`s in the settings; one of them is in use.
//!
//! The window only changes what is *wanted*. The background threads keep comparing that with what
//! is running, which is also how unplugged devices and restarted PCs come back by themselves.

use std::collections::{BTreeMap, BTreeSet};
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::Result;
use shackpatch::control::{Goodbye, Line};
use shackpatch::link::{Found, Link, MAX_PCS, Offer, Status};
use shackpatch::pairing::{self, Host, HostState, Join, Refusal, SavedMember, Welcome, random_code};
use shackpatch::release::Feed;
use shackpatch::secure::StationKey;
use shackpatch::shared::{Shared, Standing};
use shackpatch::wire::{Age, Kind};

use super::cables::{self, Cables};
use super::config::{Config, DeviceSettings, Dest, Patch, SavedBoard, SavedStation, Source, SourceSettings};
use super::firewall::{self, Verdict};
use super::net::Net;
use super::station_boards::News;
use super::transmit::Transmitters;
use super::tray::Tray;
use super::update::{self, Updates};
use super::{fault, now_ns, patching, secret};

#[derive(Clone, Debug, PartialEq)]
pub enum Why {
    /// The PC at the other end is not linked, or its line has gone.
    OtherPc,
    /// That PC has this line on a board it is not using now.
    OtherBoard,
    SourceUnplugged,
    /// The input is the sound of a program, and that does not run.
    ProgramClosed,
    DestUnplugged,
    Starting,
}

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Live,
    /// Will start by itself when something comes back.
    Waiting(Why),
    /// Cannot start although everything is there; retried anyway.
    Failed(String),
}

/// How one cable is doing.
#[derive(Clone, Debug)]
pub struct PatchView {
    pub state: State,
    /// Peak level in dBFS since the last update.
    pub level_db: f32,
    /// The same for what really reached the output, so silence for a safe transmitter.
    pub out_db: f32,
    /// Audio went missing in the last few seconds.
    pub trouble: bool,
    /// For those who want to know exactly.
    pub numbers: Vec<(&'static str, String)>,
}

/// The sound that went missing in the last ten minutes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Drops {
    /// How often it began. Sound that keeps dropping counts once.
    pub count: usize,
    /// How long it kept dropping, all times together, in steps of five seconds.
    pub seconds: u64,
}

/// What the background threads have found out.
#[derive(Default)]
pub struct Seen {
    pub captures: Vec<String>,
    pub playbacks: Vec<String>,
    pub patches: BTreeMap<Patch, PatchView>,
    /// Peak level in dBFS of every source that is being listened to.
    pub levels: BTreeMap<Source, f32>,
    /// Inputs that turned out to have one channel.
    pub mono: BTreeSet<String>,
    pub drops: Drops,
    /// None until checked.
    pub firewall: Option<Verdict>,
    pub port_error: Option<String>,
    pub save_error: Option<String>,
    /// The settings name a station, but its key cannot be used here.
    pub key_error: Option<String>,
}

/// Adding a PC to the station, or joining one.
#[derive(Default)]
struct Pairing {
    /// Shows a code.
    host: Option<Host>,
    join: Option<Join>,
    /// Name of the PC that the last code was typed for, and what came of it.
    tried: Option<(String, Option<Refusal>)>,
}

/// What "Undo" brings back.
enum Undo {
    /// Each with its place in the list, so that lines keep their order.
    Cords(Vec<(usize, Patch)>),
    Board(usize, SavedBoard),
    /// A board of the station that was removed: its id and name.
    StationBoard(String, String),
    /// Splitting or joining an input: whether it was split, and all boards as they were.
    Split(String, bool, Vec<SavedBoard>),
}

const UNDO_FOR: Duration = Duration::from_secs(10);
/// After another PC switched the board, a click on "Arm" may still have been meant for the old one.
/// And after a transmitter became safe by itself, the click may have been meant to make it safe.
const ARM_AFTER: Duration = Duration::from_secs(1);

/// How many things to tell wait for somebody to look at the window.
const MAX_NOTICES: usize = 5;
/// How long the threads get to end. Whatever hangs must not keep the program from closing.
const CLOSING: Duration = Duration::from_secs(3);

fn add_notice(list: &mut Vec<String>, text: String) {
    list.retain(|t| *t != text);
    list.push(text);
    if list.len() > MAX_NOTICES {
        // What happened to a transmitter stays longest.
        let first = list.iter().position(|t| !t.contains("safe again")).unwrap_or(0);
        list.remove(first);
    }
}

pub struct Board {
    path: PathBuf,
    pub listen_on: IpAddr,
    config: Mutex<Arc<Config>>,
    unsaved: AtomicBool,
    pub link: Mutex<Link>,
    pub seen: Mutex<Seen>,
    pub net: Net,
    pairing: Mutex<Pairing>,
    /// An address typed by hand, where broadcasts do not reach.
    pub look_at: Mutex<Option<SocketAddr>>,
    pub cables: Mutex<Cables>,
    /// Stream ids of the lines being sent, by the PC they go to and their label.
    pub sending: Mutex<BTreeMap<(String, String), u32>>,
    transmitters: Transmitters,
    /// When each of them last became safe by itself.
    safe_since: Mutex<BTreeMap<Dest, Instant>>,
    /// Sources whose level the window shows.
    pub watch: Mutex<BTreeSet<Source>>,
    /// When the window was last drawn. Hidden or minimized, it is not.
    drawn: AtomicU64,
    /// What made a transmitter safe since then.
    pub went_safe: Mutex<Option<String>>,
    pub tray: Tray,
    undo: Mutex<Option<(Undo, String, Instant)>>,
    /// Cords that went because another PC pulled their line, in case it changes its mind.
    pulled_there: Mutex<Vec<(Patch, Instant)>>,
    /// How often another PC changed which board is in use here, and when it last did.
    switched_there: Mutex<(u64, Option<Instant>)>,
    pub updates: Updates,
    /// Things to tell the user once.
    pub notices: Mutex<Vec<String>>,
    /// Makes the window draw itself again.
    pub on_change: OnceLock<Box<dyn Fn() + Send + Sync>>,
    stop: AtomicBool,
    wake: (Mutex<bool>, Condvar),
}

/// Another PC, as the window shows it.
#[derive(Clone)]
pub struct PcView {
    pub id: String,
    pub name: String,
    pub status: Status,
    /// Whether it speaks an older or newer language.
    pub age: Age,
    /// What arrives from it.
    pub lines: Vec<Line>,
    /// The version it runs, while it is on. Empty if it is too old to say.
    pub version: Option<String>,
}

/// Everything about the station that the window shows.
#[derive(Clone)]
pub struct LinkView {
    /// Name of the station, if this PC is in one.
    pub station: Option<String>,
    /// All members except this PC, by name.
    pub members: Vec<PcView>,
    /// PCs that are not in the station now, but have a cord on the board.
    pub absent: Vec<PcView>,
    pub found: Vec<Found>,
    /// The code this PC shows, and how that goes.
    pub adding: Option<(String, HostState)>,
    /// The PC whose code was typed here; why it failed, or None while it goes on.
    pub joining: Option<(String, Option<Refusal>)>,
}

impl LinkView {
    /// The PCs that have a part of the strip.
    pub fn pcs(&self) -> impl Iterator<Item = &PcView> {
        self.members.iter().chain(&self.absent)
    }
}

impl Board {
    fn new(path: PathBuf, config: Config, listen_on: IpAddr, link: Link, feed: Option<Feed>) -> Board {
        Board {
            path,
            listen_on,
            unsaved: AtomicBool::new(true),
            link: Mutex::new(link),
            seen: Mutex::default(),
            net: Net::losing(config.test.as_ref().map_or(0.0, |t| t.lose_percent)),
            pairing: Mutex::default(),
            look_at: Mutex::default(),
            cables: Mutex::default(),
            sending: Mutex::default(),
            transmitters: Transmitters::default(),
            safe_since: Mutex::default(),
            watch: Mutex::default(),
            drawn: AtomicU64::new(0),
            went_safe: Mutex::default(),
            tray: Tray::default(),
            undo: Mutex::default(),
            pulled_there: Mutex::default(),
            switched_there: Mutex::default(),
            updates: Updates::new(feed),
            notices: Mutex::default(),
            on_change: OnceLock::new(),
            stop: AtomicBool::new(false),
            wake: Default::default(),
            config: Mutex::new(Arc::new(config)),
        }
    }

    /// Starts the background threads. `feed` is where newer versions come from.
    pub fn start(path: PathBuf, config: Config, listen_on: IpAddr, feed: Option<Feed>) -> (Arc<Board>, Vec<JoinHandle<()>>) {
        let mut link = Link::new(config.network_id(), config.display_name());
        let key_error = open_station(&mut link, &config).err();
        let board = Arc::new(Board::new(path, config, listen_on, link, feed));
        board.seen.lock().unwrap().key_error = key_error;
        let run = |name: &str, f: fn(&Arc<Board>)| {
            let b = board.clone();
            std::thread::Builder::new().name(name.into()).spawn(move || f(&b)).expect("thread")
        };
        let threads = vec![
            run("receive", super::net::receive),
            run("announce", super::net::announce),
            run("patching", patching::run),
            run("firewall", watch_firewall),
            run("cables", cables::watch),
        ];
        // Not among those that are waited for: closing the window must not wait for the network.
        run("updates", update::run);
        (board, threads)
    }

    pub fn shut_down(&self, threads: Vec<JoinHandle<()>>) {
        if !self.armed().is_empty() {
            self.disarm(|_| true, "");
            // Until the sound card has faded out.
            std::thread::sleep(Duration::from_millis(50));
        }
        self.stop.store(true, Relaxed);
        self.wake();
        let end = Instant::now() + CLOSING;
        for t in threads {
            while !t.is_finished() && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(10));
            }
            if t.is_finished() {
                let _ = t.join();
            }
        }
        self.net.close();
        // The last chance, so not only once.
        for _ in 0..10 {
            self.save_if_needed();
            if !self.unsaved.load(Relaxed) {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// The settings file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn stopping(&self) -> bool {
        self.stop.load(Relaxed) || fault::down()
    }

    pub fn redraw(&self) {
        if let Some(f) = self.on_change.get() {
            f();
        }
    }

    pub fn wake(&self) {
        self.redraw();
        *self.wake.0.lock().unwrap() = true;
        self.wake.1.notify_all();
    }

    /// Waits until something changed or the time is up.
    pub fn wait(&self, limit: Duration) {
        let mut woken = self.wake.0.lock().unwrap();
        let end = Instant::now() + limit;
        while !*woken && Instant::now() < end {
            woken = self.wake.1.wait_timeout(woken, end - Instant::now()).unwrap().0;
        }
        *woken = false;
    }

    /// The settings as they are now. This is a copy, so whoever is slow with it keeps nobody waiting.
    pub fn config(&self) -> Arc<Config> {
        self.config.lock().unwrap().clone()
    }

    /// Changes the settings and lets everything react. Whatever depends on something in the settings
    /// has to look at it in here, because another thread may have changed it since.
    pub fn change<R>(&self, f: impl FnOnce(&mut Config) -> R) -> R {
        let result = {
            let mut c = self.config.lock().unwrap();
            let result = f(Arc::make_mut(&mut c));
            // Under the same lock, so that no older settings can open a gate later.
            self.transmitters.refresh(&c);
            result
        };
        self.unsaved.store(true, Relaxed);
        self.wake();
        result
    }

    pub fn save_if_needed(&self) {
        if self.unsaved.swap(false, Relaxed) {
            let result = self.config().save(&self.path);
            if result.is_err() {
                // Next time then.
                self.unsaved.store(true, Relaxed);
            }
            self.seen.lock().unwrap().save_error =
                result.err().map(|e| format!("Your settings cannot be saved: {e:#}"));
        }
    }

    /// The user can see the window, or could a moment ago.
    pub fn drew(&self) {
        self.drawn.store(now_ns(), Relaxed);
        *self.went_safe.lock().unwrap() = None;
    }

    /// Nobody can see the window. It draws itself at least once a second otherwise.
    pub fn window_away(&self) -> bool {
        now_ns().saturating_sub(self.drawn.load(Relaxed)) > 2_500_000_000
    }

    /// Sources whose level somebody can see. Inputs do not stay open for a hidden window.
    pub fn watched(&self) -> BTreeSet<Source> {
        if self.window_away() { BTreeSet::new() } else { self.watch.lock().unwrap().clone() }
    }

    /// Plugs a cable in. Err explains why these two cannot be connected.
    pub fn patch(&self, from: Source, to: Dest) -> Result<(), String> {
        match (&from, &to) {
            (Source::Line(a, _), Dest::Pc(b)) if a == b => {
                return Err(format!("That line comes from {}. Sending it back would make an echo.", self.pc_name(a)));
            }
            // Every PC reaches every other one directly. Without passing on there can be no loops
            // between PCs, and the delay does not add up.
            (Source::Line(a, _), Dest::Pc(b)) => {
                let (a, b) = (self.pc_name(a), self.pc_name(b));
                return Err(format!("This line comes from {a}. To send it to {b}, plug it in on {a}."));
            }
            (Source::Loopback(a), Dest::Playback(b)) if a == b => {
                return Err("That would feed the device its own sound and howl.".into());
            }
            _ => {}
        }
        let view = self.link_view();
        let taken: Vec<u8> = view.members.iter().flat_map(|m| &m.lines).filter_map(|l| l.color).collect();
        self.disarm(|d| *d == to, "a cord was added");
        // Undoing a split puts whole boards back, which would lose this cord.
        self.undo.lock().unwrap().take_if(|(u, ..)| matches!(u, Undo::Split(..)));
        self.change(|c| {
            let patch = Patch { from, to };
            if !c.patches().contains(&patch) {
                c.give_color(&patch.from, &taken);
                c.patches_mut().push(patch);
            }
        });
        self.learn_lines();
        Ok(())
    }

    /// What another PC is called.
    fn pc_name(&self, id: &str) -> String {
        self.config().pcs.get(id).cloned().unwrap_or_else(|| "the other PC".into())
    }

    fn offer_undo(&self, undo: Undo, what: String) {
        *self.undo.lock().unwrap() = Some((undo, what, Instant::now()));
    }

    /// Pulls these cords, and offers to undo it. `what` says what happened.
    pub fn pull(&self, patches: &[Patch], what: String) {
        self.disarm(|d| patches.iter().any(|p| p.to == *d), "its cord was pulled");
        let mut gone = vec![];
        self.change(|c| {
            gone = c.patches().iter().cloned().enumerate().filter(|(_, p)| patches.contains(p)).collect();
            c.patches_mut().retain(|p| !patches.contains(p));
        });
        self.offer_undo(Undo::Cords(gone), what);
    }

    /// What can be undone right now.
    pub fn undo_offer(&self) -> Option<String> {
        let mut u = self.undo.lock().unwrap();
        u.take_if(|(_, _, at)| at.elapsed() > UNDO_FOR);
        u.as_ref().map(|(_, what, _)| what.clone())
    }

    /// Transmitters stay safe: pulling made them so, and this does not arm them.
    pub fn undo(&self) {
        let (me, undo) = (self.me(), self.undo.lock().unwrap().take());
        match undo {
            Some((Undo::Cords(patches), ..)) => self.plug_back(&patches),
            Some((Undo::Board(i, b), ..)) => self.use_boards(|c| {
                c.board = i.min(c.boards.len());
                c.boards.insert(c.board, b);
            }),
            Some((Undo::StationBoard(id, name), ..)) => self.use_boards(|c| {
                c.set_station_board(&id, &name, Standing::InUse);
                c.shared.pick_board(&id, &me, super::station_boards::now_ms());
                c.back_to_station();
            }),
            Some((Undo::Split(name, was, boards), ..)) => self.use_boards(|c| {
                c.devices.entry(Source::Capture(name).key()).or_default().split = was;
                c.boards = boards;
                c.board = c.board.min(c.boards.len() - 1);
            }),
            None => {}
        }
    }

    fn plug_back(&self, patches: &[(usize, Patch)]) {
        self.disarm(|d| patches.iter().any(|(_, p)| p.to == *d), "a cord was put back");
        self.change(|c| {
            for (i, p) in patches {
                if !c.patches().contains(p) {
                    let i = (*i).min(c.patches().len());
                    c.patches_mut().insert(i, p.clone());
                }
            }
        });
    }

    /// Makes the two channels of an input separate sources, or one again. Cords cannot follow,
    /// because they would carry something else, so they are pulled on every board.
    pub fn set_split(&self, name: &str, split: bool) {
        let whole = Source::Capture(name.into());
        let halves = [Source::Left(name.into()), Source::Right(name.into())];
        let gone = |p: &Patch| if split { p.from == whole } else { halves.contains(&p.from) };
        let before = self.config().boards.clone();
        let count = before.iter().flat_map(|b| &b.patches).filter(|p| gone(p)).count();
        self.disarm(|d| before.iter().flat_map(|b| &b.patches).any(|p| p.to == *d && gone(p)), "its cord was pulled");
        self.change(|c| {
            let old = c.device(&whole.key());
            let set = c.settings_for(&whole);
            for h in &halves {
                let first_time = !c.sources.contains_key(&h.label());
                if split && first_time {
                    c.sources.insert(h.label(), SourceSettings { gain_db: set.gain_db, ..c.settings_for(h) });
                }
                if split {
                    c.devices.entry(h.key()).or_default().pinned = true;
                }
            }
            let pinned = old.pinned || !split && halves.iter().any(|h| c.device(&h.key()).pinned);
            c.devices.insert(whole.key(), DeviceSettings { split, pinned, ..old });
            for b in &mut c.boards {
                b.patches.retain(|p| !gone(p));
            }
        });
        if count > 0 {
            let title = super::config::split_name(&self.config().title(&whole)).0;
            let cords = if count == 1 { "1 cord".into() } else { format!("{count} cords") };
            let what = if split { "Split" } else { "Joined" };
            self.offer_undo(Undo::Split(name.into(), !split, before), format!("{what} {title}, which pulled {cords}."));
        } else {
            *self.undo.lock().unwrap() = None;
        }
    }

    /// Any change of the board in use makes every transmitter safe first.
    fn use_boards(&self, f: impl FnOnce(&mut Config)) {
        self.disarm(|_| true, "the board changed");
        *self.undo.lock().unwrap() = None;
        self.pulled_there.lock().unwrap().clear();
        self.change(f);
        self.learn_lines();
    }

    /// This PC, as the others know it.
    fn me(&self) -> String {
        self.link.lock().unwrap().id.clone()
    }

    /// Picks a board. One of the station is picked for all PCs.
    pub fn switch_board(&self, name: &str) {
        let me = self.me();
        if self.config().board_now().name == name {
            // Nothing changes here, but PCs that are on a board of their own come along.
            return self.change(|c| c.use_board(c.board, &me));
        }
        self.use_boards(|c| {
            // By name, because another PC may have changed the list since the window was drawn.
            if let Some(i) = c.boards.iter().position(|b| b.name == name) {
                c.use_board(i, &me);
            }
        });
    }

    /// Goes to the board that the station uses, without disturbing the others.
    pub fn back_to_station(&self) {
        self.use_boards(Config::back_to_station);
    }

    /// Another PC tells what it knows about the station's boards.
    pub fn hear_boards(&self, heard: &Shared) {
        let (news, safe) = {
            let mut c = self.config.lock().unwrap();
            let mut new = Config::clone(&c);
            let Some(news) = new.hear(heard) else { return };
            // Under one lock, so that no sound gets to a transmitter with the new cords, and nobody
            // can arm one in between.
            let safe = if news.switched { self.transmitters.disarm(|_| true, &c) } else { vec![] };
            let safe: Vec<String> = safe.iter().map(|d| c.dest_title(d)).collect();
            if news.switched {
                let mut s = self.switched_there.lock().unwrap();
                *s = (s.0 + 1, Some(Instant::now()));
            }
            *c = Arc::new(new);
            (news, safe)
        };
        self.undo.lock().unwrap().take_if(|(u, ..)| news.switched || matches!(u, Undo::Split(..)));
        if news.switched {
            self.pulled_there.lock().unwrap().clear();
        }
        self.unsaved.store(true, Relaxed);
        // The others may not have it yet.
        self.link.lock().unwrap().hurry = true;
        let News { switched, picked, removed } = news;
        let mut text = match (picked, removed.first()) {
            (Some((name, _)), Some(old)) if switched => format!("{old} was removed from the station, which uses {name} now."),
            (Some((name, by)), _) if switched => {
                let who = self.config().pcs.get(&by).cloned().unwrap_or_else(|| "Another PC".into());
                format!("{who} switched the station to {name}.")
            }
            (_, Some(name)) => format!("{name} was removed from the station."),
            _ => String::new(),
        };
        if !safe.is_empty() {
            text += &format!(" {} is safe again.", safe.join(" and "));
        }
        if !safe.is_empty() {
            *self.went_safe.lock().unwrap() = Some(text.trim().into());
        }
        if !text.is_empty() {
            self.note(text.trim().into());
        }
        self.wake();
        self.learn_lines();
    }

    /// Goes up each time another PC changes which board is in use here.
    pub fn switches_there(&self) -> u64 {
        self.switched_there.lock().unwrap().0
    }

    /// Starts a new board with the cords that are in now.
    pub fn save_board_as(&self, name: &str, for_station: bool) -> Result<(), String> {
        let (me, name) = (self.me(), self.config().check_name(name, None)?);
        if for_station {
            self.config().room_for_station_board()?;
        }
        self.use_boards(|c| {
            let patches = c.patches().clone();
            c.boards.push(SavedBoard { name, patches, ..SavedBoard::default() });
            c.board = c.boards.len() - 1;
            if for_station {
                c.share_board(&me);
            }
        });
        Ok(())
    }

    /// Makes the board in use one for the whole station, or for each PC on its own again.
    pub fn share_board(&self, on: bool) -> Result<(), String> {
        let me = self.me();
        let (id, name) = {
            let c = self.config();
            (c.board_now().station.clone(), c.board_now().name.clone())
        };
        match id {
            None if on => {
                self.config().room_for_station_board()?;
                self.use_boards(|c| c.share_board(&me));
            }
            Some(id) if !on => self.change(|c| c.set_station_board(&id, &name, Standing::LetGo)),
            _ => {}
        }
        Ok(())
    }

    pub fn rename_board(&self, name: &str) -> Result<(), String> {
        self.change(|c| {
            let current = c.board;
            let name = c.check_name(name, Some(current))?;
            match c.board_now().station.clone() {
                Some(id) => c.set_station_board(&id, &name, Standing::InUse),
                None => c.boards[current].name = name,
            }
            Ok(())
        })
    }

    /// Deletes the board in use. The last one stays.
    pub fn delete_board(&self) {
        if self.config().boards.len() < 2 {
            return;
        }
        let (me, mut i) = (self.me(), 0);
        let mut gone = None;
        self.use_boards(|c| {
            i = c.board;
            // Another PC may have removed one since.
            gone = (c.boards.len() > 1).then(|| c.take_board(&me));
        });
        match gone {
            Some(SavedBoard { name, station: Some(id), .. }) => {
                let what = format!("Deleted the board {name} on all PCs.");
                self.offer_undo(Undo::StationBoard(id, name), what);
            }
            Some(b) => {
                let what = format!("Deleted the board {}.", b.name);
                self.offer_undo(Undo::Board(i, b), what);
            }
            None => {}
        }
    }

    pub fn gate(&self, d: &Dest) -> Arc<AtomicBool> {
        let c = self.config.lock().unwrap();
        self.transmitters.gate(d, &c)
    }

    pub fn armed(&self) -> BTreeSet<Dest> {
        self.transmitters.armed()
    }

    pub fn arm(&self, d: &Dest) {
        // The lock is kept until it is done, so that no other PC can change the board in between.
        let c = self.config.lock().unwrap();
        if !c.is_transmitter(d) || !c.patches().iter().any(|p| p.to == *d) {
            return;
        }
        if self.switched_there.lock().unwrap().1.is_some_and(|at| at.elapsed() < ARM_AFTER) {
            return self.note("Another PC just changed the board. Look at the cords, then arm again.".into());
        }
        if self.safe_since.lock().unwrap().get(d).is_some_and(|at| at.elapsed() < ARM_AFTER) {
            return self.note(format!("{} just became safe by itself. Click again if you want to arm it.", c.dest_title(d)));
        }
        self.transmitters.arm(d, &c);
    }

    /// Makes transmitters safe, and tells the user why if one of them was armed.
    pub fn disarm(&self, which: impl Fn(&Dest) -> bool, why: &str) {
        let hit: Vec<(Dest, String)> = {
            let c = self.config.lock().unwrap();
            self.transmitters.disarm(which, &c).into_iter().map(|d| (d.clone(), c.dest_title(&d))).collect()
        };
        for (d, title) in hit.into_iter().filter(|_| !why.is_empty()) {
            let text = format!("{title} is safe again: {why}.");
            self.safe_since.lock().unwrap().insert(d, Instant::now());
            self.note(text.clone());
            *self.went_safe.lock().unwrap() = Some(text);
        }
    }

    fn note(&self, text: String) {
        add_notice(&mut self.notices.lock().unwrap(), text);
    }

    /// An output with a cord in it cannot stop being a transmitter, because that would let the
    /// sound through at once.
    pub fn set_transmitter(&self, d: &Dest, on: bool) {
        self.change(|c| {
            if on || !c.patches().iter().any(|p| p.to == *d) {
                c.set_device(&d.key(), |x| x.transmit = on);
                self.transmitters.disarm(|x| x == d, c);
            }
        });
    }

    pub fn device(&self, key: &str, f: impl FnOnce(&mut DeviceSettings)) {
        self.change(|c| c.set_device(key, f));
    }

    /// Why a line from this PC brings nothing right now.
    pub fn line_idle(&self, pc: &str, label: &str) -> Option<Why> {
        let (link, now) = (self.link.lock().unwrap(), now_ns());
        if link.lines(pc, now).iter().any(|l| l.label == label) {
            None
        } else if link.status_of(pc, now) == Status::Linked && link.is_resting(pc, label) {
            Some(Why::OtherBoard)
        } else {
            Some(Why::OtherPc)
        }
    }

    /// Another PC pulled these lines on purpose, so their cords here go too.
    pub fn lines_pulled(&self, pc: &str, labels: &[String]) {
        let gone: Vec<Patch> = {
            let c = self.config();
            let hit = |p: &&Patch| matches!(&p.from, Source::Line(id, l) if id == pc && labels.contains(l));
            c.patches().iter().filter(hit).cloned().collect()
        };
        if gone.is_empty() {
            return;
        }
        self.disarm(|d| gone.iter().any(|p| p.to == *d), &format!("{} pulled the line", self.pc_name(pc)));
        self.change(|c| c.patches_mut().retain(|p| !gone.contains(p)));
        let now = Instant::now();
        self.pulled_there.lock().unwrap().extend(gone.into_iter().map(|p| (p, now)));
    }

    /// Makes the transmitters safe that this PC had a line to, also if something else feeds them: when
    /// it comes back, its line must not go on the air by itself. The others go on.
    pub fn pc_gone(&self, pc: &str) {
        let c = self.config();
        let fed = |d: &Dest| c.patches().iter().any(|p| p.to == *d && matches!(&p.from, Source::Line(id, _) if id == pc));
        self.disarm(fed, &format!("{} has gone", self.pc_name(pc)));
    }

    fn all_gone(&self) {
        let members = self.link.lock().unwrap().members();
        members.iter().for_each(|m| self.pc_gone(&m.id));
    }

    /// Remembers names and colours of the lines that have a cord here, for when their PC is off,
    /// and puts cords back when it undoes its pulling.
    pub fn learn_lines(&self) {
        let members = self.link_view().members;
        let lines: Vec<(&String, &Line)> = members.iter().flat_map(|m| m.lines.iter().map(|l| (&m.id, l))).collect();
        let mut back = vec![];
        self.pulled_there.lock().unwrap().retain(|(p, at)| {
            let returned = matches!(&p.from, Source::Line(pc, l) if lines.iter().any(|(id, x)| *id == pc && x.label == *l));
            if returned {
                back.push((usize::MAX, p.clone()));
            }
            !returned && at.elapsed() < UNDO_FOR + Duration::from_secs(3)
        });
        if !back.is_empty() {
            self.plug_back(&back);
        }
        let news: Vec<(String, DeviceSettings)> = {
            let c = self.config();
            let update = |(id, l): &(&String, &Line)| {
                let source = Source::Line(id.to_string(), l.label.clone());
                if !c.patches().iter().any(|p| p.from == source) {
                    return None;
                }
                let key = source.key();
                let old = c.device(&key);
                let new = DeviceSettings { alias: Some(l.name().into()), color: l.color.or(old.color), ..old.clone() };
                (old != new).then_some((key, new))
            };
            lines.iter().filter_map(update).collect()
        };
        if !news.is_empty() {
            self.change(|c| c.devices.extend(news));
        }
    }

    pub fn set_source(&self, source: &Source, settings: SourceSettings) {
        self.change(|c| {
            c.sources.insert(source.label(), settings);
        });
    }

    pub fn set_name(&self, name: &str) {
        let name = name.trim();
        self.change(|c| {
            c.name = (!name.is_empty() && name != super::config::computer_name()).then(|| name.into());
        });
        self.link.lock().unwrap().name = self.config().display_name();
    }

    pub fn tell(&self, text: String) {
        self.note(text);
        self.redraw();
    }

    /// Takes a PC off the list, for one that is gone for good.
    pub fn forget(&self, id: &str) {
        self.pc_gone(id);
        self.link.lock().unwrap().forget(id);
        self.remember_station();
        self.net.publish_routes(self);
    }

    /// Writes the members to the settings.
    pub fn remember_station(&self) {
        let members = self.link.lock().unwrap().members();
        self.change(|c| {
            c.know(&members);
            if let Some(s) = &mut c.station {
                s.members = members;
            }
        });
    }

    /// Becomes a member with this key, whether new or received, and says goodbye to the members of
    /// the station it was in. Nothing changes if Windows cannot
    /// keep the key safe. The boards of the station it was in become its own, unless they are kept.
    fn enter(&self, key: StationKey, name: String, members: Vec<SavedMember>, bye: Goodbye, keep_boards: bool) -> Result<()> {
        let protected = secret::protect(key.bytes())?;
        self.all_gone();
        self.net.send_byes(self, bye);
        self.link.lock().unwrap().enter(key, members.clone());
        self.seen.lock().unwrap().key_error = None;
        self.change(|c| {
            if keep_boards {
                c.shared.start_over(super::station_boards::now_ms());
            } else {
                c.part_from_boards();
            }
            c.station = Some(SavedStation { name, key: protected, members, new_key_by: None });
            c.unpaired = None;
        });
        self.remember_station();
        self.net.publish_routes(self);
        Ok(())
    }

    /// Starts a station with this PC as its first member.
    pub fn start_station(&self, name: &str) -> Result<()> {
        self.new_station(name, false)
    }

    fn new_station(&self, name: &str, again: bool) -> Result<()> {
        let name = name.trim();
        let name = if name.is_empty() { self.config().display_name() } else { name.into() };
        *self.pairing.lock().unwrap() = Pairing::default();
        self.enter(StationKey::new_random(), name, vec![], Goodbye::NewKey, again)
    }

    /// Shuts every other PC out until it is added again. The station keeps its boards.
    pub fn new_station_key(&self) -> Result<()> {
        let Some(name) = self.config().station.as_ref().map(|s| s.name.clone()) else { return Ok(()) };
        self.new_station(&name, true)
    }

    pub fn leave_station(&self) {
        self.all_gone();
        self.net.send_byes(self, Goodbye::Leaving);
        *self.pairing.lock().unwrap() = Pairing::default();
        self.link.lock().unwrap().leave();
        self.net.publish_routes(self);
        self.seen.lock().unwrap().key_error = None;
        self.change(|c| {
            c.part_from_boards();
            c.station = None;
            c.know(&[]);
        });
    }

    /// Another member started over with a new key and left us behind. None: the user has seen it.
    pub fn key_replaced_by(&self, name: Option<String>) {
        self.change(|c| {
            if let Some(s) = &mut c.station {
                s.new_key_by = name;
            }
        });
    }

    /// Shows a code that lets one PC join. Err explains why not.
    pub fn add_pc(&self) -> Result<(), String> {
        if self.link.lock().unwrap().full() {
            return Err(format!("A station can have {MAX_PCS} PCs, and this one has them all. Take one out first."));
        }
        let test = self.config().test.clone().unwrap_or_default();
        let code = test.code.unwrap_or_else(random_code);
        let lasts = test.code_lasts_s.map_or(pairing::CODE_LASTS_NS, |s| (s * 1e9) as u64);
        let id = self.link.lock().unwrap().id.clone();
        self.pairing.lock().unwrap().host = Some(Host::new(id, code, lasts, now_ns()));
        self.redraw();
        Ok(())
    }

    pub fn stop_adding(&self) {
        self.pairing.lock().unwrap().host = None;
        self.redraw();
    }

    /// Tries a code that this PC shows.
    pub fn join(&self, host: &Found, code: &str) {
        let (id, name) = {
            let link = self.link.lock().unwrap();
            (link.id.clone(), link.name.clone())
        };
        let digits: String = code.chars().filter(char::is_ascii_digit).collect();
        let mut p = self.pairing.lock().unwrap();
        p.join = Some(Join::new(&digits, &id, &name, &host.id, host.addr, now_ns()));
        p.tried = Some((host.name.clone(), None));
    }

    pub fn stop_joining(&self) {
        let mut p = self.pairing.lock().unwrap();
        (p.join, p.tried) = (None, None);
    }

    /// A code was typed here, and the window still shows what came of it.
    pub fn joining(&self) -> bool {
        self.pairing.lock().unwrap().tried.is_some()
    }

    /// This PC shows a code that works.
    pub fn pairing_now(&self) -> bool {
        self.pairing.lock().unwrap().host.as_ref().is_some_and(|h| h.waiting(now_ns()))
    }

    pub fn beacon(&self, reply: bool) -> Vec<u8> {
        let adding = self.pairing_now();
        self.link.lock().unwrap().beacon(reply, adding).encode()
    }

    /// A message about joining. Gives the answer, if any.
    pub fn on_pairing(&self, kind: Kind, body: &[u8], from: SocketAddr, now: u64) -> Option<Vec<u8>> {
        if matches!(kind, Kind::PairAsk | Kind::PairProve) {
            let welcome = self.welcome()?;
            let answer = self.pairing.lock().unwrap().host.as_mut()?.on_message(kind, body, &welcome, now);
            self.redraw();
            return answer;
        }
        let done = {
            let mut p = self.pairing.lock().unwrap();
            let done = p.join.as_mut().filter(|j| j.host == from)?.on_message(kind, body)?;
            p.join = None;
            match &done {
                Ok(_) => p.tried = None,
                Err(why) => p.tried = p.tried.take().map(|(name, _)| (name, Some(*why))),
            }
            done
        };
        if let Ok(Welcome { key, station, mut members }) = done {
            // The PC that let us in knows its own address least of all.
            if let Some(host) = members.first_mut() {
                host.address = Some(from);
            }
            self.pairing.lock().unwrap().host = None;
            // The PC that let us in may run a version that knows no limit.
            let me = self.link.lock().unwrap().id.clone();
            if members.iter().filter(|m| m.id != me).count() >= MAX_PCS {
                self.tell(format!("The station {station} has {MAX_PCS} PCs already, and that is the most it can have."));
            } else if let Err(e) = self.enter(key, station, members, Goodbye::Leaving, false) {
                self.tell(format!("{e:#}."));
            }
        }
        self.redraw();
        None
    }

    /// What a new PC gets: the key, and who is in the station.
    fn welcome(&self) -> Option<Welcome> {
        let station = self.config().station.as_ref()?.name.clone();
        let link = self.link.lock().unwrap();
        let me = SavedMember { id: link.id.clone(), name: link.name.clone(), address: None };
        let members = std::iter::once(me).chain(link.members()).collect();
        Some(Welcome { key: link.key()?.clone(), station, members })
    }

    /// Repeats what has had no answer yet.
    pub fn pairing_step(&self, now: u64) {
        let mut p = self.pairing.lock().unwrap();
        let Some(j) = &mut p.join else { return };
        let host = j.host;
        match j.tick(now) {
            Ok(None) => {}
            Ok(Some(bytes)) => self.net.send_all(vec![(host, bytes)]),
            Err(why) => {
                p.join = None;
                p.tried = p.tried.take().map(|(name, _)| (name, Some(why)));
                drop(p);
                self.redraw();
            }
        }
    }

    /// What this PC offers to each other one: every source with a cord to it. A source whose device
    /// is missing is still offered, so the far side keeps its cord. Sources that only have one on
    /// boards not in use are resting.
    pub fn offered(&self) -> BTreeMap<String, Offer> {
        let sending = self.sending.lock().unwrap().clone();
        let c = self.config();
        let mut out: BTreeMap<String, Offer> = BTreeMap::new();
        for p in c.patches() {
            let Dest::Pc(pc) = &p.to else { continue };
            out.entry(pc.clone()).or_default().lines.push(Line {
                stream: sending.get(&(pc.clone(), p.from.label())).copied().unwrap_or(0),
                title: c.title(&p.from),
                color: c.color(&p.from),
                label: p.from.label(),
                setting: self.cables.lock().unwrap().setting_in(&p.from),
            });
        }
        for p in c.boards.iter().flat_map(|b| &b.patches).filter(|p| !c.patches().contains(p)) {
            let Dest::Pc(pc) = &p.to else { continue };
            let resting = &mut out.entry(pc.clone()).or_default().resting;
            if !resting.contains(&p.from.label()) {
                resting.push(p.from.label());
            }
        }
        out
    }

    pub fn link_view(&self) -> LinkView {
        let now = now_ns();
        let (station, names, corded) = {
            let c = self.config();
            let corded: BTreeSet<String> = c.patches().iter().filter_map(Patch::pc).cloned().collect();
            (c.station.as_ref().map(|s| s.name.clone()), c.pcs.clone(), corded)
        };
        let (adding, joining) = {
            let p = self.pairing.lock().unwrap();
            (p.host.as_ref().map(|h| (h.code().to_string(), h.state(now))), p.tried.clone())
        };
        let link = self.link.lock().unwrap();
        let view = |(id, name): (String, String)| PcView {
            status: link.status_of(&id, now),
            age: link.age_of(&id),
            lines: link.lines(&id, now).to_vec(),
            version: link.version_of(&id, now).map(Into::into),
            id,
            name,
        };
        let mut members: Vec<PcView> = link.members().into_iter().map(|m| view((m.id, m.name))).collect();
        members.sort_by_key(|m| (m.name.to_lowercase(), m.id.clone()));
        let absent = corded.into_iter().filter(|id| !members.iter().any(|m| m.id == *id));
        let absent = absent.map(|id| {
            let name = names.get(&id).cloned().unwrap_or_else(|| "The other PC".into());
            view((id, name))
        });
        LinkView {
            station: station.filter(|_| link.key().is_some()),
            absent: absent.collect(),
            members,
            found: link.found().cloned().collect(),
            adding,
            joining,
        }
    }

    pub fn ask_firewall(&self) -> Result<()> {
        let verdict = self.seen.lock().unwrap().firewall.unwrap_or(Verdict::NotAllowed);
        let port = self.config().port;
        firewall::ask_to_allow(port, verdict)
    }
}

/// Takes the station from the settings. Err says why that does not work.
fn open_station(link: &mut Link, config: &Config) -> Result<(), String> {
    let Some(s) = &config.station else { return Ok(()) };
    let key = secret::unprotect(&s.key).ok().and_then(|k| StationKey::from_bytes(&k)).ok_or(
        "The station key in these settings only works for the Windows user and PC it was made on, so pair this PC again.",
    )?;
    link.enter(key, s.members.clone());
    Ok(())
}

/// Checks at start and after a port change, then every few seconds until it is allowed.
fn watch_firewall(board: &Arc<Board>) {
    let mut checked: Option<(u16, Instant)> = None;
    while !board.stopping() {
        std::thread::sleep(Duration::from_millis(250));
        let (port, wanted) = {
            let c = board.config();
            let forced = c.test.as_ref().is_some_and(|t| t.check_firewall);
            (c.port, forced || !board.listen_on.is_loopback())
        };
        let allowed = board.seen.lock().unwrap().firewall == Some(Verdict::Allowed);
        let pause = Duration::from_secs(if allowed { 300 } else { 5 });
        let due = checked.is_none_or(|(p, at)| p != port || at.elapsed() > pause);
        if wanted && due {
            // If the check itself fails, say nothing rather than raise a false alarm.
            let verdict = firewall::check(port).ok();
            board.seen.lock().unwrap().firewall = verdict;
            checked = Some((port, Instant::now()));
        }
    }
}

#[cfg(test)]
mod tests {
    use shackpatch::control::{Message, Setting};
    use shackpatch::wire::{self, Datagram};

    use super::*;

    /// A board without its background threads.
    fn board() -> Board {
        named("me")
    }

    fn named(id: &str) -> Board {
        let link = Link::new(id.into(), id.to_uppercase());
        Board::new(PathBuf::new(), Config::default(), std::net::Ipv4Addr::LOCALHOST.into(), link, None)
    }

    /// Lets `new` type the code that `host` shows. Neither has threads or a socket, so this carries
    /// the messages.
    fn pair(new: &Board, host: &Board, code: &str) {
        let at = SocketAddr::from(([10, 0, 0, 1], 1));
        let beacon = host.link.lock().unwrap().beacon(true, true);
        new.link.lock().unwrap().on_beacon(beacon, shackpatch::wire::Age::Same, at, now_ns());
        let found = new.link_view().found[0].clone();
        new.join(&found, code);
        for _ in 0..2 {
            let mut p = new.pairing.lock().unwrap();
            let ask = p.join.as_mut().unwrap().tick(now_ns()).unwrap().unwrap();
            drop(p);
            let Datagram::Message(kind, body) = wire::read(&ask) else { panic!() };
            let answer = host.on_pairing(kind, body, at, now_ns()).unwrap();
            let Datagram::Message(kind, body) = wire::read(&answer) else { panic!() };
            assert_eq!(new.on_pairing(kind, body, at, now_ns()), None);
        }
    }

    fn shown(b: &Board) -> String {
        b.link_view().adding.unwrap().0
    }

    fn mic() -> Source {
        Source::Capture("Mic".into())
    }

    fn to_b() -> Dest {
        Dest::Pc("b".into())
    }

    /// What b is offered: the lines and those that rest.
    fn offered(b: &Board) -> (Vec<Line>, Vec<String>) {
        let Offer { lines, resting } = b.offered().remove("b").unwrap_or_default();
        (lines, resting)
    }

    fn radio() -> Dest {
        Dest::Playback("Radio".into())
    }

    fn armed_board() -> (Board, Arc<AtomicBool>) {
        let b = board();
        b.set_transmitter(&radio(), true);
        b.patch(mic(), radio()).unwrap();
        let gate = b.gate(&radio());
        assert!(!gate.load(Relaxed));
        b.arm(&radio());
        assert!(gate.load(Relaxed));
        (b, gate)
    }

    #[test]
    fn a_code_brings_a_pc_into_the_station_and_a_new_key_locks_it_out() {
        let (a, b) = (named("a"), named("b"));
        a.start_station(" PI4XYZ ").unwrap();
        // A PC that shows no code does not even answer.
        assert_eq!(a.on_pairing(Kind::PairAsk, &[0; 60], ([10, 0, 0, 9], 1).into(), 0), None);
        a.add_pc().unwrap();
        assert!(a.pairing_now());
        let wrong = if shown(&a) == "000000" { "000001" } else { "000000" };
        pair(&b, &a, wrong);
        let v = b.link_view();
        assert_eq!((v.station, v.joining), (None, Some(("A".into(), Some(Refusal::Wrong)))));
        pair(&b, &a, &shown(&a));
        let v = b.link_view();
        assert_eq!((v.station.as_deref(), v.members[0].name.as_str(), v.joining), (Some("PI4XYZ"), "A", None));
        assert_eq!(a.link_view().adding.unwrap().1, HostState::Added("B".into()));
        assert!(!a.pairing_now());
        let same = |a: &Board, b: &Board| a.link.lock().unwrap().key().unwrap().bytes() == b.link.lock().unwrap().key().unwrap().bytes();
        assert!(same(&a, &b));

        // The settings hold the key, but not readable, and a restart gets it back.
        let saved = Config::clone(&b.config());
        let text = serde_json::to_string(&saved).unwrap();
        let hex: String = a.link.lock().unwrap().key().unwrap().bytes().iter().map(|b| format!("{b:02x}")).collect();
        assert!(text.contains("PI4XYZ") && !text.contains(&hex));
        let mut link = Link::new("b".into(), "B".into());
        open_station(&mut link, &saved).unwrap();
        assert_eq!((link.key().map(|k| *k.bytes()), link.members()[0].name.as_str()), (a.link.lock().unwrap().key().map(|k| *k.bytes()), "A"));
        let mut spoiled = saved.clone();
        spoiled.station.as_mut().unwrap().key.replace_range(60..62, "xx");
        assert!(open_station(&mut Link::new("b".into(), "B".into()), &spoiled).is_err());

        a.new_station_key().unwrap();
        assert!(!same(&a, &b));
        assert_eq!(a.config().station.as_ref().unwrap().name, "PI4XYZ");
        b.leave_station();
        assert!(b.link.lock().unwrap().key().is_none() && b.config().station.is_none());
    }

    #[test]
    fn undo_brings_the_cord_back_but_leaves_the_transmitter_safe() {
        let (b, gate) = armed_board();
        let all = b.config().patches().clone();
        b.pull(&all, "Pulled".into());
        assert!(!gate.load(Relaxed) && b.config().patches().is_empty());
        // Without a cord there is nothing to arm.
        b.arm(&radio());
        assert!(b.armed().is_empty());
        assert_eq!(b.undo_offer().as_deref(), Some("Pulled"));
        b.undo();
        assert_eq!(*b.config().patches(), all);
        assert!(!gate.load(Relaxed) && b.undo_offer().is_none());
        // Taking the mark off would open it, so that needs an empty jack.
        b.set_transmitter(&radio(), false);
        assert!(!gate.load(Relaxed));
        b.pull(&all, String::new());
        b.set_transmitter(&radio(), false);
        assert!(gate.load(Relaxed));
    }

    #[test]
    fn switching_boards_and_adding_a_cord_make_it_safe() {
        let (b, gate) = armed_board();
        b.save_board_as("FT8", false).unwrap();
        assert!(!gate.load(Relaxed));
        b.arm(&radio());
        b.patch(Source::Tone, radio()).unwrap();
        assert!(!gate.load(Relaxed));
        assert_eq!(b.config().patches().len(), 2);
        b.arm(&radio());
        b.switch_board("Default");
        assert!(!gate.load(Relaxed));
        assert_eq!(b.config().patches().len(), 1);
    }

    /// Brings what each knows to the others, as the hellos do.
    fn talk(all: &[&Board]) {
        for _ in 0..2 {
            for from in all {
                let told = from.config().shared.clone();
                all.iter().for_each(|to| to.hear_boards(&told));
            }
        }
    }

    fn in_station(id: &str) -> Board {
        let b = named(id);
        b.start_station("PI4XYZ").unwrap();
        b
    }

    fn now(b: &Board) -> (String, usize) {
        let c = b.config();
        (c.board_now().name.clone(), c.patches().len())
    }

    fn names(b: &Board) -> Vec<String> {
        let mut n: Vec<String> = b.config().boards.iter().map(|b| b.name.clone() + if b.station.is_some() { "*" } else { "" }).collect();
        n.sort();
        n
    }

    fn told(b: &Board) -> String {
        std::mem::take(&mut *b.notices.lock().unwrap()).join(" ")
    }

    #[test]
    fn a_pick_on_one_pc_switches_all_and_each_keeps_its_own_cords() {
        let (a, b, c) = (in_station("a"), in_station("b"), in_station("c"));
        for x in [&a, &b, &c] {
            x.change(|c| c.pcs.extend([("a".into(), "RADIO-PC".into()), ("c".into(), "LAPTOP".into())]));
        }
        b.patch(mic(), Dest::Silent).unwrap();
        a.save_board_as("Contest", true).unwrap();
        talk(&[&a, &b]);
        // What is in now goes on; the own board stays.
        assert_eq!((now(&b), names(&b)), (("Contest".into(), 1), vec!["Contest*".into(), "Default".into()]));
        assert_eq!(told(&b), "RADIO-PC switched the station to Contest.");
        a.save_board_as("FT8", true).unwrap();
        talk(&[&a, &b]);
        b.patch(Source::Tone, Dest::Silent).unwrap();
        // c was off all this time, and catches up.
        talk(&[&a, &b, &c]);
        assert_eq!((now(&a), now(&b), now(&c)), (("FT8".into(), 0), ("FT8".into(), 2), ("FT8".into(), 0)));
        told(&b);
        told(&c);
        c.switch_board("Contest");
        talk(&[&a, &b, &c]);
        assert_eq!((now(&a), now(&b)), (("Contest".into(), 0), ("Contest".into(), 1)));
        assert_eq!(told(&b), "LAPTOP switched the station to Contest.");
        assert!(told(&c).is_empty());

        // A board of its own changes nothing elsewhere, and there is a way back that does not either.
        b.switch_board("Default");
        assert_eq!(b.config().astray(), Some("Contest"));
        talk(&[&a, &b, &c]);
        assert_eq!((now(&a).0, now(&b).0), ("Contest".into(), "Default".into()));
        b.back_to_station();
        assert!(b.config().astray().is_none());
        let before = a.config().shared.clone();
        talk(&[&a, &b, &c]);
        assert_eq!(a.config().shared, before);
        // From a board of its own it follows too.
        b.switch_board("Default");
        a.switch_board("FT8");
        talk(&[&a, &b, &c]);
        assert_eq!(now(&b), ("FT8".into(), 2));
        // Also when the station is on that board already.
        b.switch_board("Default");
        a.switch_board("FT8");
        talk(&[&a, &b, &c]);
        assert_eq!(now(&b).0, "FT8");
    }

    #[test]
    fn renaming_and_deleting_a_station_board_reach_all_and_can_be_undone() {
        let (a, b, late) = (in_station("a"), in_station("b"), in_station("late"));
        a.save_board_as("Contest", true).unwrap();
        a.save_board_as("FT8", true).unwrap();
        talk(&[&a, &b, &late]);
        b.patch(mic(), Dest::Silent).unwrap();
        b.rename_board("FT8 evening").unwrap();
        talk(&[&a, &b]);
        assert_eq!(names(&a), ["Contest*", "Default", "FT8 evening*"]);
        assert!(a.rename_board("contest").is_err());
        told(&b);
        a.delete_board();
        talk(&[&a, &b]);
        // Contest was never in use on b, so what is in now goes on there.
        assert_eq!((now(&b), names(&b)), (("Contest".into(), 1), vec!["Contest*".into(), "Default".into()]));
        assert_eq!(told(&b), "FT8 evening was removed from the station, which uses Contest now.");
        assert_eq!(a.undo_offer().unwrap(), "Deleted the board FT8 evening on all PCs.");
        a.undo();
        talk(&[&a, &b]);
        // With the cords that b had on it.
        assert_eq!((now(&a).0, now(&b)), ("FT8 evening".into(), ("FT8 evening".into(), 1)));
        a.delete_board();
        a.delete_board();
        talk(&[&a, &b, &late]);
        // No station board is left, so each PC goes to its own.
        for x in [&a, &b, &late] {
            assert_eq!((now(x).0, names(x)), ("Default".into(), vec!["Default".into()]));
            assert!(x.config().astray().is_none());
        }
        // The one that went is not brought back by a restart.
        b.change(Config::settle);
        assert_eq!(names(&b), ["Default"]);
    }

    #[test]
    fn a_board_that_other_pcs_have_too_becomes_one_board() {
        let (a, b) = (in_station("a"), in_station("b"));
        a.save_board_as("FT8", false).unwrap();
        b.patch(mic(), Dest::Silent).unwrap();
        b.save_board_as("ft8", false).unwrap();
        b.switch_board("Default");
        let all = b.config().patches().clone();
        b.pull(&all, String::new());
        a.share_board(true).unwrap();
        talk(&[&a, &b]);
        // The user of b kept that board apart, so nobody else starts its cords. It stays, next to the
        // one of the station, which takes over what is in now: nothing.
        assert_eq!((now(&b), names(&b)), (("FT8".into(), 0), vec!["Default".into(), "FT8*".into(), "ft8 (this PC)".into()]));
        b.switch_board("ft8 (this PC)");
        assert_eq!(now(&b).1, 1);
        b.delete_board();
        b.back_to_station();
        // A new name that is taken by a board of the PC itself: both stay.
        a.rename_board("Contest").unwrap();
        b.save_board_as("Contest", false).unwrap();
        talk(&[&a, &b]);
        assert_eq!(names(&b), ["Contest (this PC)", "Contest*", "Default"]);
        // And no longer for all: everybody keeps the cords.
        a.share_board(false).unwrap();
        talk(&[&a, &b]);
        assert_eq!((names(&a), names(&b)), (vec!["Contest".into(), "Default".into()], vec!["Contest".into(), "Contest (this PC)".into(), "Default".into()]));
        assert!(b.config().shared.current().is_none());

        // Made on both while they could not reach each other.
        a.save_board_as("SSB", true).unwrap();
        b.save_board_as("SSB", true).unwrap();
        b.patch(Source::Tone, Dest::Silent).unwrap();
        let cords = now(&b).1;
        talk(&[&a, &b]);
        assert_eq!((now(&a), now(&b)), (("SSB".into(), 0), ("SSB".into(), cords)));
        assert_eq!(a.config().shared, b.config().shared);
    }

    #[test]
    fn a_switch_from_another_pc_never_arms_or_keeps_armed() {
        let (b, gate) = armed_board();
        b.start_station("PI4XYZ").unwrap();
        b.set_transmitter(&radio(), true);
        let a = in_station("a");
        a.save_board_as("Contest", true).unwrap();
        b.arm(&radio());
        assert!(gate.load(Relaxed));
        // The new board has the same cord to the transmitter.
        talk(&[&a, &b]);
        assert_eq!(now(&b), ("Contest".into(), 1));
        assert!(!gate.load(Relaxed) && b.armed().is_empty());
        assert_eq!(told(&b), "Another PC switched the station to Contest. Radio is safe again.");
        // A click that was on its way does not arm the new board.
        b.arm(&radio());
        assert!(!gate.load(Relaxed) && told(&b).contains("arm again"));
        *b.switched_there.lock().unwrap() = (1, None);
        b.arm(&radio());
        assert!(gate.load(Relaxed));
        // News that switches nothing here leaves it alone, and so does picking the same board again.
        a.switch_board("Default");
        talk(&[&a, &b]);
        a.switch_board("Contest");
        a.rename_board("Contest CW").unwrap();
        talk(&[&a, &b]);
        assert!(gate.load(Relaxed) && now(&b).0 == "Contest CW");
        a.delete_board();
        talk(&[&a, &b]);
        assert!(!gate.load(Relaxed));
    }

    #[test]
    fn no_other_pc_starts_the_cords_of_a_board_that_is_not_in_use() {
        let (a, b) = (in_station("a"), in_station("b"));
        // b keeps its microphone on a board of its own, and works on another one.
        b.patch(mic(), Dest::Silent).unwrap();
        b.save_board_as("Quiet", false).unwrap();
        let all = b.config().patches().clone();
        b.pull(&all, String::new());
        // a publishes that name, picks it, switches to and fro, renames and removes.
        let running = |b: &Board| now(b).1;
        a.share_board(true).unwrap();
        talk(&[&a, &b]);
        assert_eq!((now(&b), names(&b)), (("Default".into(), 0), vec!["Default (this PC)".into(), "Default*".into(), "Quiet".into()]));
        a.save_board_as("X", true).unwrap();
        for name in ["Default", "X", "Default"] {
            a.switch_board(name);
            talk(&[&a, &b]);
            assert_eq!((now(&b).0.as_str(), running(&b)), (name, 0));
        }
        a.rename_board("Quiet").unwrap();
        talk(&[&a, &b]);
        assert_eq!((now(&b).0.as_str(), running(&b)), ("Quiet", 0));
        a.delete_board();
        talk(&[&a, &b]);
        assert_eq!(running(&b), 0);
        // The cords are still where b left them.
        b.switch_board("Default (this PC)");
        assert_eq!(running(&b), 1);
        // The one that is in use does become the station's: that starts and stops nothing.
        let (c, d) = (in_station("c"), in_station("d"));
        d.patch(mic(), Dest::Silent).unwrap();
        c.share_board(true).unwrap();
        talk(&[&c, &d]);
        assert_eq!((now(&d), names(&d)), (("Default".into(), 1), vec!["Default*".into()]));
    }

    #[test]
    fn a_new_key_brings_a_frozen_list_of_boards_back_to_life() {
        let (a, b) = (in_station("a"), in_station("b"));
        a.save_board_as("Contest", true).unwrap();
        a.save_board_as("FT8", true).unwrap();
        // As version 0.6.0 would have taken it over and kept it.
        let last = (1u64 << 53) - 1;
        a.change(|c| {
            let text = serde_json::to_string(&c.shared).unwrap();
            let at = c.shared.current().unwrap().at.to_string();
            c.shared = serde_json::from_str(&text.replace(&at, &last.to_string())).unwrap();
        });
        // Nobody takes that over any more.
        b.hear_boards(&a.config().shared.clone());
        assert!(b.config().shared.boards().all(|b| b.at < last));
        a.new_station_key().unwrap();
        a.rename_board("FT8 evening").unwrap();
        talk(&[&a, &b]);
        assert_eq!(now(&b).0, "FT8 evening");
        a.switch_board("Contest");
        talk(&[&a, &b]);
        assert_eq!(now(&b).0, "Contest");
    }

    #[test]
    fn leaving_keeps_the_cords_and_strangers_change_nothing() {
        let (a, b) = (in_station("a"), in_station("b"));
        a.save_board_as("Contest", true).unwrap();
        talk(&[&a, &b]);
        b.patch(mic(), Dest::Silent).unwrap();
        b.leave_station();
        assert_eq!((now(&b), names(&b)), (("Contest".into(), 1), vec!["Contest".into(), "Default".into()]));
        assert!(b.save_board_as("FT8", true).is_err() && b.share_board(true).is_err());
        a.save_board_as("FT8", true).unwrap();
        talk(&[&a, &b]);
        assert_eq!((now(&b).0, b.config().shared.is_empty()), ("Contest".into(), true));
        // A new key does not cost the station its boards, and who comes back finds its cords.
        a.new_station_key().unwrap();
        assert_eq!(names(&a), ["Contest*", "Default", "FT8*"]);
        b.start_station("PI4XYZ").unwrap();
        a.switch_board("Contest");
        talk(&[&a, &b]);
        assert_eq!((now(&b), names(&b)), (("Contest".into(), 1), vec!["Contest*".into(), "Default".into(), "FT8*".into()]));
        a.start_station("Another").unwrap();
        assert_eq!(names(&a), ["Contest", "Default", "FT8"]);
    }

    #[test]
    fn a_station_has_twenty_boards_at_most() {
        let a = in_station("a");
        for i in 0..20 {
            a.save_board_as(&format!("B{i}"), true).unwrap();
        }
        assert!(a.save_board_as("One more", true).unwrap_err().contains("20 boards"));
        a.save_board_as("Own", false).unwrap();
        assert!(a.share_board(true).is_err());
    }

    #[test]
    fn boards_have_unique_names_and_a_deleted_one_can_come_back() {
        let b = board();
        assert!(b.save_board_as(" default ", false).is_err() && b.save_board_as(" ", false).is_err());
        b.save_board_as("FT8", false).unwrap();
        b.patch(mic(), to_b()).unwrap();
        b.delete_board();
        {
            let c = b.config();
            assert_eq!((c.boards.len(), c.patches().len()), (1, 0));
        }
        b.delete_board();
        assert_eq!(b.config().boards.len(), 1);
        b.undo();
        {
            let c = b.config();
            assert_eq!((c.board, c.patches().len()), (1, 1));
        }
    }

    #[test]
    fn lines_of_other_boards_rest_and_colours_differ() {
        let b = board();
        b.patch(mic(), to_b()).unwrap();
        b.patch(Source::Tone, to_b()).unwrap();
        b.device(&mic().key(), |d| d.alias = Some("Radio receive".into()));
        let (lines, resting) = offered(&b);
        assert_eq!((lines[0].label.as_str(), lines[0].title.as_str()), ("Mic", "Radio receive"));
        assert!(lines[0].color.is_some() && lines[0].color != lines[1].color && resting.is_empty());
        b.save_board_as("FT8", false).unwrap();
        let p = b.config().patches()[0].clone();
        b.pull(&[p], String::new());
        let (lines, resting) = offered(&b);
        assert_eq!((lines.len(), resting), (1, vec!["Mic".to_string()]));
        b.undo();
        assert_eq!(offered(&b).0[0].label, "Mic");
    }

    #[test]
    fn a_line_says_what_windows_has_its_device_set_to() {
        let b = board();
        let program = Source::Capture(crate::app::config::program_input("WSJT-X"));
        for s in [mic(), program, Source::Loopback("Speakers".into()), Source::Tone] {
            b.patch(s, to_b()).unwrap();
        }
        let set = |rate| Setting { rate, bits: 16, channels: 2 };
        {
            let mut c = b.cables.lock().unwrap();
            c.record_sets.insert("Mic".into(), set(48_000));
            c.play_sets.insert("Speakers".into(), set(44_100));
        }
        let told: Vec<_> = b.offered()["b"].lines.iter().map(|l| l.setting.map(|s| s.rate)).collect();
        assert_eq!(told, [Some(48_000), None, Some(44_100), None]);
    }

    #[test]
    fn one_input_goes_to_several_pcs_and_a_line_is_not_passed_on() {
        let b = board();
        b.change(|c| c.pcs.extend([("b".into(), "RADIO-PC".into()), ("c".into(), "LAPTOP".into())]));
        let to_c = Dest::Pc("c".into());
        b.patch(mic(), to_b()).unwrap();
        b.patch(mic(), to_c.clone()).unwrap();
        b.patch(Source::Tone, to_c.clone()).unwrap();
        b.sending.lock().unwrap().extend([(("b".into(), "Mic".into()), 5), (("c".into(), "Mic".into()), 6)]);
        let offers = b.offered();
        assert_eq!((offers["b"].lines.len(), offers["c"].lines.len()), (1, 2));
        // Two streams, but the same line in name and colour.
        assert_eq!((offers["b"].lines[0].stream, offers["c"].lines[0].stream), (5, 6));
        assert_eq!(offers["b"].lines[0].color, offers["c"].lines[0].color);

        let line = Source::Line("b".into(), "Voice".into());
        assert_eq!(b.patch(line.clone(), to_c.clone()).unwrap_err(), "This line comes from RADIO-PC. To send it to LAPTOP, plug it in on RADIO-PC.");
        assert!(b.patch(line.clone(), to_b()).unwrap_err().contains("echo"));
        assert_eq!(b.config().patches().len(), 3);

        // On another board the line rests for the one PC only.
        b.save_board_as("FT8", false).unwrap();
        b.pull(&[Patch { from: mic(), to: to_c }], String::new());
        let offers = b.offered();
        assert!(offers["b"].resting.is_empty());
        assert_eq!(offers["c"].resting, ["Mic"]);

        // PCs that a cord waits for have a part of the strip, whether they are in the station or not.
        let view = b.link_view();
        let absent: Vec<_> = view.pcs().map(|p| (p.name.as_str(), p.status)).collect();
        assert_eq!(absent, [("RADIO-PC", Status::NotAMember), ("LAPTOP", Status::NotAMember)]);
    }

    #[test]
    fn a_pc_that_goes_makes_only_its_own_transmitter_safe() {
        let b = board();
        for (pc, out) in [("b", "Radio"), ("c", "Second radio")] {
            let out = Dest::Playback(out.into());
            b.set_transmitter(&out, true);
            b.patch(Source::Line(pc.into(), "Voice".into()), out.clone()).unwrap();
            b.arm(&out);
        }
        b.pc_gone("c");
        assert_eq!(b.armed(), BTreeSet::from([radio()]));
        b.pc_gone("d");
        assert_eq!(b.armed().len(), 1);
    }

    /// The power of the other PC fails, while a cord on this PC keeps the same transmitter busy.
    #[test]
    fn a_pc_that_vanishes_makes_its_transmitter_safe_although_something_else_feeds_it() {
        const S: u64 = 1_000_000_000;
        let (a, b) = (named("a"), named("b"));
        a.start_station("PI4XYZ").unwrap();
        a.add_pc().unwrap();
        pair(&b, &a, &shown(&a));
        let at = |n: u8| SocketAddr::from(([10, 0, 0, n], 47_000));
        // What `announce` and `on_member` do, without a network.
        let step = |now: u64, a_is_on: bool| {
            for (x, y, from) in [(&a, &b, at(1)), (&b, &a, at(2))] {
                if x.me() == "a" && !a_is_on {
                    continue;
                }
                let mut out = x.link.lock().unwrap().tick(now);
                let c = x.config().shared.clone();
                out.extend(x.link.lock().unwrap().hellos(&BTreeMap::new(), &c, now));
                for e in x.link.lock().unwrap().silent(now) {
                    let shackpatch::link::Event::Gone(pc) = e else { panic!() };
                    x.pc_gone(&pc);
                }
                let mut todo: Vec<_> = out.into_iter().map(|(_, d)| (d, true)).collect();
                while let Some((d, to_y)) = todo.pop() {
                    let (to, from) = if to_y { (y, from) } else { (x, if from == at(1) { at(2) } else { at(1) }) };
                    let mut link = to.link.lock().unwrap();
                    let events = match wire::read(&d) {
                        Datagram::Message(Kind::Sealed, _) => {
                            let (sessions, mut plain) = (link.sessions(), vec![0; 65_536]);
                            let Some((s, n)) = shackpatch::secure::open(&sessions, &d, &mut plain, now) else { continue };
                            let m = shackpatch::control::Message::decode(&plain[..n]).unwrap();
                            link.on_message(s, m, from, now)
                        }
                        Datagram::Message(kind, body) => link.on_greeting(kind, body, from, now),
                        _ => vec![],
                    };
                    for e in events {
                        if let shackpatch::link::Event::Send(_, d) = e {
                            todo.push((d, !to_y));
                        }
                    }
                }
            }
        };
        let start = now_ns();
        for i in 0..8 {
            step(start + i * S / 2, true);
        }
        let status = |now| b.link.lock().unwrap().status_of("a", now);
        assert_eq!(status(start + 3 * S), Status::Linked);

        b.set_transmitter(&radio(), true);
        b.patch(mic(), radio()).unwrap();
        b.patch(Source::Line("a".into(), "Voice".into()), radio()).unwrap();
        b.arm(&radio());
        let gate = b.gate(&radio());
        told(&b);
        for i in 8..26 {
            step(start + i * S / 2, false);
        }
        // Nine seconds without a word may still be the network.
        assert!(gate.load(Relaxed));
        for i in 26..32 {
            step(start + i * S / 2, false);
        }
        assert!(!gate.load(Relaxed) && b.armed().is_empty());
        assert!(told(&b).starts_with("Radio is safe again: "));
        // It comes back, and nothing goes on the air until somebody arms it.
        for i in 32..44 {
            step(start + i * S / 2, true);
        }
        assert_eq!(status(start + 21 * S), Status::Linked);
        assert!(!gate.load(Relaxed));
    }

    #[test]
    fn a_click_that_came_too_late_does_not_arm() {
        let (b, gate) = armed_board();
        told(&b);
        b.disarm(|_| true, "it was unplugged");
        b.arm(&radio());
        assert!(!gate.load(Relaxed) && told(&b).contains("Click again"));
        b.safe_since.lock().unwrap().insert(radio(), Instant::now() - ARM_AFTER);
        b.arm(&radio());
        assert!(gate.load(Relaxed));
        // Made safe by the user: that is no surprise, and arming again is meant.
        b.disarm(|_| true, "");
        b.safe_since.lock().unwrap().clear();
        b.arm(&radio());
        assert!(gate.load(Relaxed));
    }

    /// One thread marks an output as a transmitter while others keep refreshing the gates.
    #[test]
    fn a_gate_never_opens_from_older_settings() {
        let b = board();
        let gate = b.gate(&radio());
        let stop = AtomicBool::new(false);
        std::thread::scope(|s| {
            for _ in 0..3 {
                s.spawn(|| {
                    while !stop.load(Relaxed) {
                        b.gate(&radio());
                        b.disarm(|_| false, "");
                        b.change(|c| c.buffer_ms ^= 1);
                    }
                });
            }
            for _ in 0..2000 {
                b.set_transmitter(&radio(), true);
                for _ in 0..20 {
                    assert!(!gate.load(Relaxed));
                    std::hint::spin_loop();
                }
                b.set_transmitter(&radio(), false);
            }
            stop.store(true, Relaxed);
        });
    }

    #[test]
    fn few_notices_wait_and_the_ones_about_transmitters_stay() {
        let mut list = vec![];
        add_notice(&mut list, "Radio is safe again: it was unplugged.".into());
        for i in 0..100 {
            add_notice(&mut list, format!("news {i}"));
            add_notice(&mut list, "the same".into());
        }
        assert_eq!(list, ["Radio is safe again: it was unplugged.", "news 97", "news 98", "news 99", "the same"]);
    }

    #[test]
    fn what_could_not_be_saved_is_saved_later() {
        let dir = std::env::temp_dir().join(format!("shackpatch-test-{:x}", super::super::config::random()));
        let mut b = board();
        b.path = dir.join("s.json");
        b.save_if_needed();
        assert!(b.seen.lock().unwrap().save_error.is_some() && b.unsaved.load(Relaxed));
        std::fs::create_dir_all(&dir).unwrap();
        b.save_if_needed();
        assert!(b.seen.lock().unwrap().save_error.is_none() && !b.unsaved.load(Relaxed) && b.path.exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_station_takes_six_pcs() {
        let b = board();
        b.start_station("PI4XYZ").unwrap();
        let members = |n: usize| (0..n).map(|i| SavedMember { id: format!("m{i}"), name: format!("M{i}"), address: None }).collect();
        b.link.lock().unwrap().enter(StationKey::new_random(), members(4));
        assert!(b.add_pc().is_ok());
        b.stop_adding();
        b.link.lock().unwrap().enter(StationKey::new_random(), members(5));
        assert!(b.add_pc().unwrap_err().contains("6 PCs"));
        assert!(!b.pairing_now());
        b.forget("m0");
        assert!(b.add_pc().is_ok());
    }

    #[test]
    fn splitting_and_joining_pull_the_cords_and_can_be_undone() {
        let b = board();
        b.set_source(&mic(), SourceSettings { gain_db: 6.0, ..SourceSettings::default() });
        b.patch(mic(), to_b()).unwrap();
        b.save_board_as("FT8", false).unwrap();
        let halves = [Source::Left("Mic".into()), Source::Right("Mic".into())];
        b.set_split("Mic", true);
        assert!(b.config().boards.iter().all(|x| x.patches.is_empty()));
        assert!(b.config().device("in:Mic").split);
        assert_eq!(b.config().settings_for(&halves[0]).gain_db, 6.0);
        b.undo();
        assert!(!b.config().device("in:Mic").split);
        assert!(b.config().boards.iter().all(|x| x.patches.len() == 1));

        b.set_split("Mic", true);
        for h in &halves {
            b.patch(h.clone(), to_b()).unwrap();
        }
        let (lines, _) = offered(&b);
        assert_eq!((lines[0].title.as_str(), lines[1].title.as_str()), ("Mic left", "Mic right"));
        assert_ne!(lines[0].color, lines[1].color);
        b.set_split("Mic", false);
        assert_eq!(offered(&b).0.len(), 0);
        assert!(b.config().device("in:Mic").pinned);
        b.undo();
        assert_eq!(offered(&b).0, lines);
        assert!(b.config().device("in:Mic").split);
    }

    #[test]
    fn a_line_pulled_and_put_back_over_there_gets_its_cord_back_here_unarmed() {
        let b = board();
        // The other PC, reduced to its half of the session.
        let from = SocketAddr::from(([10, 0, 0, 1], 1));
        let key = StationKey::new_random();
        let mut there = Link::new("a".into(), "A".into());
        let me = SavedMember { id: "me".into(), name: "ME".into(), address: Some(from) };
        there.enter(key.clone(), vec![me]);
        b.link.lock().unwrap().enter(key, vec![]);
        let greeting = there.tick(0).remove(0).1;
        let answer = b.link.lock().unwrap().on_greeting(Kind::Start, &greeting[wire::HEAD..], from, 0).remove(0);
        let shackpatch::link::Event::Send(_, answer) = answer else { panic!() };
        there.on_greeting(Kind::Answer, &answer[wire::HEAD..], from, 0);
        let session = b.link.lock().unwrap().sessions()[0].clone();
        let line = Line { label: "Mic".into(), title: "Voice".into(), color: Some(3), stream: 1, setting: None };
        let hello = |lines| Message::Hello { name: "A".into(), hears: true, shows: true, lines, resting: vec![], version: String::new(), boards: Shared::default() };
        let tell = |lines| b.link.lock().unwrap().on_message(&session, hello(lines), from, now_ns());
        tell(vec![line.clone()]);
        b.set_transmitter(&radio(), true);
        let s = Source::Line("a".into(), "Mic".into());
        b.patch(s.clone(), radio()).unwrap();
        {
            let c = b.config();
            assert_eq!((c.color(&s), c.title(&s)), (Some(3), "Voice".into()));
        }
        b.arm(&radio());
        tell(vec![]);
        // The same name from another PC is another line.
        b.lines_pulled("x", &["Mic".into()]);
        assert_eq!(b.config().patches().len(), 1);
        b.lines_pulled("a", &["Mic".into()]);
        assert!(b.config().patches().is_empty() && b.armed().is_empty());
        b.learn_lines();
        assert!(b.config().patches().is_empty());
        tell(vec![line]);
        b.learn_lines();
        assert_eq!(b.config().patches().len(), 1);
        assert!(b.armed().is_empty());
    }
}
