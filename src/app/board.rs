//! The switchboard behind the window: holds the settings and the wanted patches, and hands them
//! to two sets of background threads, `net` (the other PC) and `patching` (sound devices).
//!
//! "Board" here is the whole switchboard. The user's boards, named sets of cords, are the
//! `SavedBoard`s in the settings; one of them is in use.
//!
//! The window only changes what is *wanted*. The background threads keep comparing that with what
//! is running, which is also how unplugged devices and restarted PCs come back by themselves.

use std::collections::{BTreeMap, BTreeSet};
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::Result;
use shackpatch::control::Line;
use shackpatch::link::{Found, Link, Peer, Status};

use super::cables::{self, Cables};
use super::config::{Config, DeviceSettings, Dest, Patch, SavedBoard, SavedPeer, Source, SourceSettings};
use super::firewall::{self, Verdict};
use super::net::Net;
use super::transmit::Transmitters;
use super::{now_ns, patching};

#[derive(Clone, Debug, PartialEq)]
pub enum Why {
    /// The other PC is not linked, or its line has gone.
    OtherPc,
    /// The other PC has this line on a board it is not using now.
    OtherBoard,
    SourceUnplugged,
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
    /// Dropouts in the last ten minutes.
    pub drops: usize,
    /// None until checked.
    pub firewall: Option<Verdict>,
    pub port_error: Option<String>,
    pub save_error: Option<String>,
}

/// What "Undo" brings back.
enum Undo {
    /// Each with its place in the list, so that lines keep their order.
    Cords(Vec<(usize, Patch)>),
    Board(usize, SavedBoard),
    /// Splitting or joining an input: whether it was split, and all boards as they were.
    Split(String, bool, Vec<SavedBoard>),
}

const UNDO_FOR: Duration = Duration::from_secs(10);

pub struct Board {
    path: PathBuf,
    pub listen_on: IpAddr,
    config: Mutex<Config>,
    unsaved: AtomicBool,
    pub link: Mutex<Link>,
    pub seen: Mutex<Seen>,
    pub net: Net,
    pub cables: Mutex<Cables>,
    /// Stream ids of the lines being sent, by label.
    pub sending: Mutex<BTreeMap<String, u32>>,
    transmitters: Transmitters,
    /// Sources whose level the window shows.
    pub watch: Mutex<BTreeSet<Source>>,
    undo: Mutex<Option<(Undo, String, Instant)>>,
    /// Cords that went because the other PC pulled their line, in case it changes its mind.
    pulled_there: Mutex<Vec<(Patch, Instant)>>,
    /// Things to tell the user once.
    pub notices: Mutex<Vec<String>>,
    /// Makes the window draw itself again.
    pub on_change: OnceLock<Box<dyn Fn() + Send + Sync>>,
    stop: AtomicBool,
    wake: (Mutex<bool>, Condvar),
}

/// Everything about the other PC that the window shows.
pub struct LinkView {
    pub status: Status,
    pub peer: Option<Peer>,
    pub found: Vec<Found>,
    pub lines: Vec<Line>,
}

impl Board {
    fn new(path: PathBuf, config: Config, listen_on: IpAddr, link: Link) -> Board {
        Board {
            path,
            listen_on,
            config: Mutex::new(config),
            unsaved: AtomicBool::new(true),
            link: Mutex::new(link),
            seen: Mutex::default(),
            net: Net::default(),
            cables: Mutex::default(),
            sending: Mutex::default(),
            transmitters: Transmitters::default(),
            watch: Mutex::default(),
            undo: Mutex::default(),
            pulled_there: Mutex::default(),
            notices: Mutex::default(),
            on_change: OnceLock::new(),
            stop: AtomicBool::new(false),
            wake: Default::default(),
        }
    }

    /// Starts the background threads.
    pub fn start(path: PathBuf, config: Config, listen_on: IpAddr) -> (Arc<Board>, Vec<JoinHandle<()>>) {
        let peer = config.peer.clone().map(|p| Peer { id: p.id, name: p.name, addr: p.address });
        let link = Link::new(config.network_id(), config.display_name(), peer, config.accept_link);
        let board = Arc::new(Board::new(path, config, listen_on, link));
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
        (board, threads)
    }

    pub fn shut_down(&self, threads: Vec<JoinHandle<()>>) {
        self.stop.store(true, Relaxed);
        self.wake();
        for t in threads {
            let _ = t.join();
        }
        self.save_if_needed();
    }

    pub fn stopping(&self) -> bool {
        self.stop.load(Relaxed)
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

    pub fn config(&self) -> MutexGuard<'_, Config> {
        self.config.lock().unwrap()
    }

    /// Changes the settings and lets everything react.
    pub fn change(&self, f: impl FnOnce(&mut Config)) {
        f(&mut self.config());
        self.unsaved.store(true, Relaxed);
        self.wake();
    }

    pub fn save_if_needed(&self) {
        if self.unsaved.swap(false, Relaxed) {
            let config = self.config().clone();
            let result = config.save(&self.path);
            self.seen.lock().unwrap().save_error =
                result.err().map(|e| format!("Your settings cannot be saved: {e:#}"));
        }
    }

    /// Plugs a cable in. Err explains why these two cannot be connected.
    pub fn patch(&self, from: Source, to: Dest) -> Result<(), &'static str> {
        match (&from, &to) {
            (Source::Line(_), Dest::Peer) => {
                return Err("That line comes from the other PC. Sending it back would make an echo.");
            }
            (Source::Loopback(a), Dest::Playback(b)) if a == b => {
                return Err("That would feed the device its own sound and howl.");
            }
            _ => {}
        }
        let taken: Vec<u8> = self.link_view().lines.iter().filter_map(|l| l.color).collect();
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
        let undo = self.undo.lock().unwrap().take();
        match undo {
            Some((Undo::Cords(patches), ..)) => self.plug_back(&patches),
            Some((Undo::Board(i, b), ..)) => self.use_boards(|c| {
                c.board = i.min(c.boards.len());
                c.boards.insert(c.board, b);
            }),
            Some((Undo::Split(name, was, boards), ..)) => self.use_boards(|c| {
                c.devices.entry(Source::Capture(name).key()).or_default().split = was;
                c.boards = boards;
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

    pub fn switch_board(&self, i: usize) {
        self.use_boards(|c| c.board = i.min(c.boards.len() - 1));
    }

    fn good_name(&self, name: &str, except: Option<usize>) -> Result<String, String> {
        let name = name.trim();
        let c = self.config();
        let same = |b: &SavedBoard| b.name.to_lowercase() == name.to_lowercase();
        if name.is_empty() {
            Err("Give the board a name first.".into())
        } else if c.boards.iter().enumerate().any(|(i, b)| Some(i) != except && same(b)) {
            Err(format!("There already is a board called {name}."))
        } else {
            Ok(name.into())
        }
    }

    /// Starts a new board with the cords that are in now.
    pub fn save_board_as(&self, name: &str) -> Result<(), String> {
        let name = self.good_name(name, None)?;
        self.use_boards(|c| {
            let patches = c.patches().clone();
            c.boards.push(SavedBoard { name, patches });
            c.board = c.boards.len() - 1;
        });
        Ok(())
    }

    pub fn rename_board(&self, name: &str) -> Result<(), String> {
        let current = self.config().board;
        let name = self.good_name(name, Some(current))?;
        self.change(|c| c.boards[current].name = name);
        Ok(())
    }

    /// Deletes the board in use. The last one stays.
    pub fn delete_board(&self) {
        if self.config().boards.len() < 2 {
            return;
        }
        let mut gone = None;
        self.use_boards(|c| {
            gone = Some((c.board, c.boards.remove(c.board)));
            c.board = c.board.min(c.boards.len() - 1);
        });
        if let Some((i, b)) = gone {
            let what = format!("Deleted the board {}.", b.name);
            self.offer_undo(Undo::Board(i, b), what);
        }
    }

    pub fn gate(&self, d: &Dest) -> Arc<AtomicBool> {
        let c = self.config().clone();
        self.transmitters.gate(d, &c)
    }

    pub fn armed(&self) -> BTreeSet<Dest> {
        self.transmitters.armed()
    }

    pub fn arm(&self, d: &Dest) {
        let c = self.config().clone();
        if c.is_transmitter(d) && c.patches().iter().any(|p| p.to == *d) {
            self.transmitters.arm(d, &c);
        }
    }

    /// Makes transmitters safe, and tells the user why if one of them was armed.
    pub fn disarm(&self, which: impl Fn(&Dest) -> bool, why: &str) {
        let c = self.config().clone();
        for d in self.transmitters.disarm(which, &c) {
            if !why.is_empty() {
                self.notices.lock().unwrap().push(format!("{} is safe again: {why}.", c.dest_title(&d)));
            }
        }
    }

    /// An output with a cord in it cannot stop being a transmitter, because that would let the
    /// sound through at once.
    pub fn set_transmitter(&self, d: &Dest, on: bool) {
        if on || !self.config().patches().iter().any(|p| p.to == *d) {
            self.device(&d.key(), |x| x.transmit = on);
            self.disarm(|x| x == d, "");
        }
    }

    pub fn device(&self, key: &str, f: impl FnOnce(&mut DeviceSettings)) {
        self.change(|c| {
            f(c.devices.entry(key.into()).or_default());
            c.devices.retain(|_, d| *d != DeviceSettings::default());
        });
        let c = self.config().clone();
        self.transmitters.refresh(&c);
    }

    /// Why an incoming line brings nothing right now.
    pub fn line_idle(&self, label: &str) -> Option<Why> {
        let (link, now) = (self.link.lock().unwrap(), now_ns());
        if link.lines(now).iter().any(|l| l.label == label) {
            None
        } else if link.status(now) == Status::Linked && link.resting().iter().any(|r| r == label) {
            Some(Why::OtherBoard)
        } else {
            Some(Why::OtherPc)
        }
    }

    /// The other PC pulled these lines on purpose, so their cords here go too.
    pub fn lines_pulled(&self, labels: &[String]) {
        let gone: Vec<Patch> = {
            let c = self.config();
            let hit = |p: &&Patch| matches!(&p.from, Source::Line(l) if labels.contains(l));
            c.patches().iter().filter(hit).cloned().collect()
        };
        if gone.is_empty() {
            return;
        }
        self.disarm(|d| gone.iter().any(|p| p.to == *d), "the other PC pulled the line");
        self.change(|c| c.patches_mut().retain(|p| !gone.contains(p)));
        let now = Instant::now();
        self.pulled_there.lock().unwrap().extend(gone.into_iter().map(|p| (p, now)));
    }

    pub fn peer_left(&self) {
        let c = self.config().clone();
        let fed = |d: &Dest| c.patches().iter().any(|p| p.to == *d && matches!(p.from, Source::Line(_)));
        self.disarm(fed, "the other PC has gone");
    }

    /// Remembers names and colours of the lines that have a cord here, for when the other PC is
    /// off, and puts cords back when the other PC undoes its pulling.
    pub fn learn_lines(&self) {
        let lines = self.link_view().lines;
        let mut back = vec![];
        self.pulled_there.lock().unwrap().retain(|(p, at)| {
            let returned = matches!(&p.from, Source::Line(l) if lines.iter().any(|x| x.label == *l));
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
            let used = |l: &&Line| c.patches().iter().any(|p| matches!(&p.from, Source::Line(x) if *x == l.label));
            let update = |l: &Line| {
                let key = Source::Line(l.label.clone()).key();
                let old = c.device(&key);
                let new = DeviceSettings { alias: Some(l.name().into()), color: l.color.or(old.color), ..old.clone() };
                (old != new).then_some((key, new))
            };
            lines.iter().filter(used).filter_map(update).collect()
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

    /// Chooses the other PC, or none. After choosing none, nobody can link until one is chosen.
    pub fn choose_peer(&self, peer: Option<Peer>) {
        let accept = peer.is_some();
        self.peer_left();
        self.net.send_bye(self);
        {
            let mut link = self.link.lock().unwrap();
            link.auto_accept = accept;
            link.set_peer(peer);
        }
        self.change(|c| c.accept_link = accept);
        self.remember_peer();
    }

    pub fn choose_address(&self, addr: SocketAddr) {
        self.choose_peer(Some(Peer { id: None, name: None, addr }));
    }

    pub fn remember_peer(&self) {
        let peer = self.link.lock().unwrap().peer().cloned();
        self.change(|c| {
            c.peer = peer.map(|p| SavedPeer { id: p.id, name: p.name, address: p.addr });
        });
    }

    /// The lines this PC offers: every source patched to the other PC. A source whose device is
    /// missing is still offered, so the far side keeps its cable. Then the labels of those that
    /// are only on boards not in use.
    pub fn offered(&self) -> (Vec<Line>, Vec<String>) {
        let sending = self.sending.lock().unwrap().clone();
        let c = self.config();
        let sent = |b: &SavedBoard| -> Vec<Source> {
            b.patches.iter().filter(|p| p.to == Dest::Peer).map(|p| p.from.clone()).collect()
        };
        let now = sent(&c.boards[c.board]);
        let resting: BTreeSet<Source> = c.boards.iter().flat_map(sent).filter(|s| !now.contains(s)).collect();
        let line = |s: &Source| Line {
            stream: sending.get(&s.label()).copied().unwrap_or(0),
            title: c.title(s),
            color: c.color(s),
            label: s.label(),
        };
        (now.iter().map(line).collect(), resting.iter().map(Source::label).collect())
    }

    pub fn link_view(&self) -> LinkView {
        let now = now_ns();
        let link = self.link.lock().unwrap();
        LinkView {
            status: link.status(now),
            peer: link.peer().cloned(),
            found: link.found().cloned().collect(),
            lines: link.lines(now).to_vec(),
        }
    }

    pub fn ask_firewall(&self) -> Result<()> {
        let verdict = self.seen.lock().unwrap().firewall.unwrap_or(Verdict::NotAllowed);
        firewall::ask_to_allow(self.config().port, verdict)
    }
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
    use super::*;

    /// A board without its background threads.
    fn board() -> Board {
        let link = Link::new("me".into(), "ME".into(), None, true);
        Board::new(PathBuf::new(), Config::default(), std::net::Ipv4Addr::LOCALHOST.into(), link)
    }

    fn mic() -> Source {
        Source::Capture("Mic".into())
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
        b.save_board_as("FT8").unwrap();
        assert!(!gate.load(Relaxed));
        b.arm(&radio());
        b.patch(Source::Tone, radio()).unwrap();
        assert!(!gate.load(Relaxed));
        assert_eq!(b.config().patches().len(), 2);
        b.arm(&radio());
        b.switch_board(0);
        assert!(!gate.load(Relaxed));
        assert_eq!(b.config().patches().len(), 1);
    }

    #[test]
    fn boards_have_unique_names_and_a_deleted_one_can_come_back() {
        let b = board();
        assert!(b.save_board_as(" default ").is_err() && b.save_board_as(" ").is_err());
        b.save_board_as("FT8").unwrap();
        b.patch(mic(), Dest::Peer).unwrap();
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
        b.patch(mic(), Dest::Peer).unwrap();
        b.patch(Source::Tone, Dest::Peer).unwrap();
        b.device(&mic().key(), |d| d.alias = Some("Radio receive".into()));
        let (lines, resting) = b.offered();
        assert_eq!((lines[0].label.as_str(), lines[0].title.as_str()), ("Mic", "Radio receive"));
        assert!(lines[0].color.is_some() && lines[0].color != lines[1].color && resting.is_empty());
        b.save_board_as("FT8").unwrap();
        let p = b.config().patches()[0].clone();
        b.pull(&[p], String::new());
        let (lines, resting) = b.offered();
        assert_eq!((lines.len(), resting), (1, vec!["Mic".to_string()]));
        b.undo();
        assert_eq!(b.offered().0[0].label, "Mic");
    }

    #[test]
    fn splitting_and_joining_pull_the_cords_and_can_be_undone() {
        let b = board();
        b.set_source(&mic(), SourceSettings { gain_db: 6.0, ..SourceSettings::default() });
        b.patch(mic(), Dest::Peer).unwrap();
        b.save_board_as("FT8").unwrap();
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
            b.patch(h.clone(), Dest::Peer).unwrap();
        }
        let (lines, _) = b.offered();
        assert_eq!((lines[0].title.as_str(), lines[1].title.as_str()), ("Mic left", "Mic right"));
        assert_ne!(lines[0].color, lines[1].color);
        b.set_split("Mic", false);
        assert_eq!(b.offered().0.len(), 0);
        assert!(b.config().device("in:Mic").pinned);
        b.undo();
        assert_eq!(b.offered().0, lines);
        assert!(b.config().device("in:Mic").split);
    }

    #[test]
    fn a_line_pulled_and_put_back_over_there_gets_its_cord_back_here_unarmed() {
        let b = board();
        let from = SocketAddr::from(([10, 0, 0, 1], 1));
        let hello = |lines: Vec<Line>| shackpatch::control::Message::Hello {
            id: "a".into(),
            name: "A".into(),
            hears: None,
            lines,
            resting: vec![],
            rev: 2,
        };
        let line = Line { label: "Mic".into(), title: "Voice".into(), color: Some(3), stream: 1 };
        let tell = |lines| b.link.lock().unwrap().on_message(hello(lines), from, now_ns());
        tell(vec![line.clone()]);
        b.set_transmitter(&radio(), true);
        let s = Source::Line("Mic".into());
        b.patch(s.clone(), radio()).unwrap();
        {
            let c = b.config();
            assert_eq!((c.color(&s), c.title(&s)), (Some(3), "Voice".into()));
        }
        b.arm(&radio());
        tell(vec![]);
        b.lines_pulled(&["Mic".into()]);
        assert!(b.config().patches().is_empty() && b.armed().is_empty());
        b.learn_lines();
        assert!(b.config().patches().is_empty());
        tell(vec![line]);
        b.learn_lines();
        assert_eq!(b.config().patches().len(), 1);
        assert!(b.armed().is_empty());
    }
}
