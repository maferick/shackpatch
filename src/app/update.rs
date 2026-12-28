//! Looks for a newer release once a day, and installs it when the user asks.
//!
//! Everything here happens on one thread with a low priority, which holds no lock while it waits
//! for the network or the disk.
//!
//! Installing, with P the running program (`shackpatch.exe`):
//!
//! 1. The new program is downloaded to `P.new.exe` and compared with GitHub's checksum.
//! 2. It has to answer to `--version`.
//! 3. `P.old.exe` becomes a second name of the running program, and then `P.new.exe` is renamed to
//!    P. Windows does that in one step, so at every moment there is a working program at P.
//! 4. The window closes, everything stops, and the new program starts with the same arguments. It
//!    says so when its window is up. Only then this one ends, and the new one removes `P.old.exe`.
//! 5. If it does not come up, `P.old.exe` is renamed back to P and started again.

use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use shackpatch::release::{self, Feed, MAX_ANSWER, Program, Unfit, Version};
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::Diagnostics::Debug::{SEM_FAILCRITICALERRORS, SEM_NOOPENFILEERRORBOX, SetErrorMode};
use windows::Win32::System::Threading::*;
use windows::core::HSTRING;

use super::board::Board;
use super::config::random;
use super::{fault, http};

/// Set for the program that is started after an update: the event to signal once it is up.
const UP: &str = "SHACKPATCH_UPDATED";
/// Set when the old program is started again: the version that did not come up.
const FAILED: &str = "SHACKPATCH_UPDATE_FAILED";
/// How long a new program may take to show its window.
const PATIENCE_MS: u32 = 60_000;
const FIRST_LOOK: Duration = Duration::from_secs(3);

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Stage {
    #[default]
    Idle,
    Asking,
    /// Percent.
    Getting(u8),
    Checking,
    Restarting,
    /// Why not, and whether the download page may help.
    Refused(String, bool),
}

/// What came of "Look now".
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Looked {
    Busy,
    Newest,
    NoAnswer,
}

#[derive(Clone, Debug, Default)]
pub struct State {
    pub stage: Stage,
    pub looked: Option<Looked>,
    /// This is the first run after an update.
    pub updated: bool,
    /// The user does not want to hear about it until the next start.
    pub later: bool,
}

#[derive(Clone, Copy)]
enum Wish {
    Look,
    Install,
}

/// The same as `Updates::up`, for when nothing else can be trusted.
static IS_UP: AtomicBool = AtomicBool::new(false);

#[derive(Default)]
pub struct Updates {
    /// None in a test run without a pretend feed: then nothing is ever asked.
    feed: Option<Feed>,
    pub state: Mutex<State>,
    wish: Mutex<Option<Wish>>,
    /// The new program is in place; the window has to close.
    pub closing: AtomicBool,
    /// The window works.
    up: AtomicBool,
}

struct Paths {
    program: PathBuf,
    new: PathBuf,
    old: PathBuf,
}

impl Paths {
    fn of(program: PathBuf) -> Paths {
        Paths { new: program.with_extension("new.exe"), old: program.with_extension("old.exe"), program }
    }

    fn own() -> Result<Paths> {
        Ok(Paths::of(std::env::current_exe()?))
    }

    /// Puts the new program in the place of the running one, which keeps a name of its own.
    fn swap(&self) -> Result<()> {
        if self.old.exists() {
            fs::remove_file(&self.old)?;
        }
        fs::hard_link(&self.program, &self.old).context("cannot keep the old program")?;
        // A virus scanner may still be looking at the new file.
        patiently(|| fs::rename(&self.new, &self.program)).inspect_err(|_| {
            let _ = fs::remove_file(&self.old);
        })?;
        Ok(())
    }

    fn swap_back(&self) -> Result<()> {
        Ok(patiently(|| fs::rename(&self.old, &self.program))?)
    }
}

/// Tries for ten seconds.
fn patiently(f: impl Fn() -> std::io::Result<()>) -> std::io::Result<()> {
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        match f() {
            Err(e) if e.kind() != ErrorKind::NotFound && Instant::now() < end => std::thread::sleep(Duration::from_millis(200)),
            r => return r,
        }
    }
}

impl Updates {
    pub fn new(feed: Option<Feed>) -> Updates {
        let mut state = State { updated: std::env::var_os(UP).is_some(), ..State::default() };
        if let Some(v) = std::env::var(FAILED).ok().and_then(|v| Version::parse(&v)) {
            let text = format!("Version {v} did not start on this PC, so ShackPatch put the old one back.");
            state.stage = Stage::Refused(text, true);
        }
        Updates { feed, state: Mutex::new(state), ..Updates::default() }
    }

    pub fn look(&self) {
        self.state.lock().unwrap().looked = Some(Looked::Busy);
        *self.wish.lock().unwrap() = Some(Wish::Look);
    }

    pub fn install(&self) {
        self.state.lock().unwrap().stage = Stage::Asking;
        *self.wish.lock().unwrap() = Some(Wish::Install);
    }

    pub fn refuse(&self, why: &str) {
        self.state.lock().unwrap().stage = Stage::Refused(why.into(), false);
    }

    /// The window has been drawn. Whoever started us after an update can go.
    pub fn is_up(&self) {
        if self.up.swap(true, Relaxed) {
            return;
        }
        IS_UP.store(true, Relaxed);
        if let Ok(name) = std::env::var(UP) {
            unsafe {
                if let Ok(event) = OpenEventW(EVENT_MODIFY_STATE, false, &HSTRING::from(name)) {
                    let _ = SetEvent(event);
                    let _ = CloseHandle(event);
                }
            }
        }
    }
}

/// This run was started by an update, whether that went well or not.
pub fn after_update() -> bool {
    [UP, FAILED].iter().any(|v| std::env::var_os(v).is_some())
}

/// The newer version that was found, if it is still newer than this program.
pub fn newer(found: Option<&String>) -> Option<Version> {
    found.and_then(|v| Version::parse(v)).filter(|v| *v > Version::own())
}

pub fn run(board: &Arc<Board>) {
    // The sound goes first, also while a download is being checked.
    let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
    let u = &board.updates;
    let start = Instant::now();
    let mut leftover = Paths::own().ok().filter(|p| {
        // From an update that was interrupted.
        let _ = fs::remove_file(&p.new);
        p.old.exists()
    });
    while !board.stopping() {
        std::thread::sleep(Duration::from_millis(200));
        if u.up.load(Relaxed) {
            // Fails while the old program is still closing.
            leftover.take_if(|p| fs::remove_file(&p.old).is_ok());
        }
        let wish = u.wish.lock().unwrap().take();
        match wish {
            Some(Wish::Look) => look(board),
            Some(Wish::Install) => {
                let result = install(board);
                let stage = match result {
                    Ok(()) => Stage::Restarting,
                    Err(why) => why,
                };
                let done = stage == Stage::Restarting;
                u.state.lock().unwrap().stage = stage;
                u.closing.store(done, Relaxed);
                board.redraw();
                if done {
                    return;
                }
            }
            None if start.elapsed() > FIRST_LOOK && u.feed.is_some() => {
                let set = board.config().updates.clone();
                if set.check && release::due(set.last_check, unix_now()) {
                    look(board);
                }
            }
            None => {}
        }
    }
}

fn unix_now() -> u64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Asks for the newest release. Ok(None): there is none.
fn ask(feed: &Feed) -> Result<Option<release::Release>> {
    let mut json = vec![];
    let code = http::get(feed, &feed.newest(), MAX_ANSWER, Duration::from_secs(30), |b| {
        json.extend_from_slice(b);
        Ok(())
    })?;
    match code {
        200 => release::read_answer(&json).context("an answer that makes no sense").map(Some),
        404 => Ok(None),
        code => anyhow::bail!("GitHub said {code}"),
    }
}

fn look(board: &Board) {
    // First, so that a failure also counts for today.
    board.change(|c| c.updates.last_check = Some(unix_now()));
    let answer = board.updates.feed.as_ref().context("a test run").and_then(ask);
    let looked = match answer {
        Ok(r) => {
            let newest = r.map(|r| r.version).filter(|v| *v > Version::own());
            board.change(|c| c.updates.newest = newest.map(|v| v.to_string()));
            newest.is_none().then_some(Looked::Newest)
        }
        // Not worth bothering anybody with, unless they are waiting for it.
        Err(_) => Some(Looked::NoAnswer),
    };
    {
        let mut state = board.updates.state.lock().unwrap();
        // Shown only to who asked.
        let asked = state.looked.is_some();
        state.looked = looked.filter(|_| asked);
        state.later &= !asked;
    }
    board.redraw();
}

fn install(board: &Board) -> Result<(), Stage> {
    let refuse = |why: &str| Stage::Refused(why.into(), true);
    let stage = |s| {
        board.updates.state.lock().unwrap().stage = s;
        board.redraw();
    };
    let Some(feed) = &board.updates.feed else { return Err(refuse("This is a test run.")) };
    let found = ask(feed).map_err(|_| refuse("GitHub cannot be reached now. Try again later."))?;
    let Some(r) = found.filter(|r| r.version > Version::own()) else {
        board.change(|c| c.updates.newest = None);
        return Err(refuse("That version is no longer offered."));
    };
    let v = r.version;
    // It may be newer than the one that was found yesterday.
    board.change(|c| c.updates.newest = Some(v.to_string()));
    let program = r.program.map_err(|why| {
        refuse(match why {
            Unfit::NoChecksum => "GitHub gives no checksum for this version, so it was not installed.",
            Unfit::NoProgram | Unfit::OddSize => "This version has no program that fits here, so it was not installed.",
        })
    })?;

    let locked = "ShackPatch cannot write in its own folder, so it cannot update itself.";
    let paths = Paths::own().map_err(|_| refuse(locked))?;
    let mut file = create(&paths.new).map_err(|_| refuse(locked))?;
    let clean = |why: &str| {
        let _ = fs::remove_file(&paths.new);
        refuse(why)
    };
    let sum = program.sha256;
    let same = download(feed, v, program, &mut file, |percent| stage(Stage::Getting(percent)));
    drop(file);
    // It has to be closed for writing before it can run. So it is read again, and from here until it
    // gets its place nobody can write to it.
    let same = same.and_then(|same| Ok((same, hold(&paths.new, &sum)?)));
    let held = match same {
        Err(_) => return Err(clean("The download did not finish. Try again later.")),
        Ok((true, Some(held))) => held,
        Ok(_) => return Err(clean("The download does not match GitHub's checksum, so it was not installed.")),
    };
    stage(Stage::Checking);
    if !answers(&paths.new, v) {
        drop(held);
        return Err(clean("The new version does not run on this PC, so nothing was changed."));
    }
    let safe = board.armed().is_empty();
    drop(held);
    if !safe {
        let _ = fs::remove_file(&paths.new);
        return Err(Stage::Refused(ARMED.into(), false));
    }
    paths.swap().map_err(|_| clean(locked))
}

pub const ARMED: &str = "Set the transmitter to safe first.";

/// Nobody else can write to it while we do.
fn create(path: &Path) -> std::io::Result<File> {
    OpenOptions::new().write(true).create(true).truncate(true).share_mode(0).open(path)
}

/// Opens the file so that nobody can change or replace it, and looks whether it is what it should be.
fn hold(path: &Path, sum: &[u8; 32]) -> Result<Option<File>> {
    const FILE_SHARE_READ: u32 = 1;
    let open = || OpenOptions::new().read(true).share_mode(FILE_SHARE_READ).open(path);
    let end = Instant::now() + Duration::from_secs(10);
    let mut file = loop {
        match open() {
            // A virus scanner may be looking at it.
            Err(_) if Instant::now() < end => std::thread::sleep(Duration::from_millis(200)),
            r => break r?,
        }
    };
    let mut hash = Sha256::new();
    std::io::copy(&mut file, &mut hash)?;
    Ok((hash.finalize()[..] == sum[..]).then_some(file))
}

/// Says whether the file is the one that GitHub gave the checksum of.
fn download(feed: &Feed, v: Version, p: Program, file: &mut File, progress: impl Fn(u8)) -> Result<bool> {
    let (mut hash, mut sum, mut shown) = (Sha256::new(), 0, 0);
    let code = http::get(feed, &feed.program(v), p.size, Duration::from_secs(30 * 60), |b| {
        file.write_all(b)?;
        hash.update(b);
        sum += b.len() as u64;
        let percent = (sum * 100 / p.size) as u8;
        if percent != shown {
            shown = percent;
            progress(percent);
        }
        Ok(())
    })?;
    ensure!(code == 200 && sum == p.size, "code {code}, {sum} bytes");
    // On the disk before it takes the place of the old one, also if the power goes.
    file.sync_all()?;
    Ok(hash.finalize()[..] == p.sha256)
}

/// Windows shows no box of its own when a program cannot start. Programs we start inherit this.
fn no_boxes() {
    unsafe { SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOOPENFILEERRORBOX) };
}

/// Whether this program runs at all, and is the version it should be.
fn answers(program: &Path, v: Version) -> bool {
    no_boxes();
    let try_it = || -> Result<bool> {
        let mut child = Command::new(program)
            .arg("--version")
            .creation_flags(CREATE_NO_WINDOW.0)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let done = unsafe { WaitForSingleObject(HANDLE(child.as_raw_handle()), 20_000) } == WAIT_OBJECT_0;
        if !done {
            child.kill()?;
        }
        let out = child.wait_with_output()?;
        Ok(done && out.status.success() && String::from_utf8_lossy(&out.stdout).trim() == format!("shackpatch {v}"))
    };
    // Again, because a virus scanner may keep a new file closed for a moment.
    (0..3).any(|i| {
        std::thread::sleep(Duration::from_millis(500 * i));
        try_it().unwrap_or(false)
    })
}

/// Called when the window is closed and everything has stopped. Starts the new program, and puts
/// the old one back if that does not come up.
pub fn hand_over(board: &Board) -> Result<()> {
    if !board.updates.closing.load(Relaxed) {
        return Ok(());
    }
    let paths = Paths::own()?;
    // The new version might save them in a form that this one cannot read.
    let settings = fs::read(board.path()).ok();
    if starts(&paths.program)? {
        return Ok(());
    }
    paths.swap_back().context("the update failed, and the old program is still called shackpatch.old.exe")?;
    if let Some(s) = settings {
        fs::write(board.path(), s)?;
    }
    let tried = newer(board.config().updates.newest.as_ref()).map_or(String::new(), |v| v.to_string());
    start(&paths.program).env_remove(UP).env(FAILED, tried).spawn()?;
    Ok(())
}

fn start(program: &Path) -> Command {
    let mut c = Command::new(program);
    fault::forget(again_with_arguments(&mut c));
    c
}

fn again_with_arguments(c: &mut Command) -> &mut Command {
    c.args(std::env::args_os().skip(1))
}

/// This program once more, not as part of an update.
pub fn again(c: &mut Command) -> &mut Command {
    again_with_arguments(c).env_remove(UP).env_remove(FAILED)
}

/// This is a new version, and the old one waits to see whether it comes up.
pub fn on_trial() -> bool {
    std::env::var_os(UP).is_some() && !IS_UP.load(Relaxed)
}

/// Starts the program, and waits until its window is up. False if that does not happen.
fn starts(program: &Path) -> Result<bool> {
    no_boxes();
    let name = format!("Local\\ShackPatch-{:016x}", random());
    let event = unsafe { CreateEventW(None, true, false, &HSTRING::from(&name))? };
    let Ok(mut child) = start(program).env(UP, &name).env_remove(FAILED).spawn() else { return Ok(false) };
    let both = [event, HANDLE(child.as_raw_handle())];
    let first = unsafe { WaitForMultipleObjects(&both, false, PATIENCE_MS) };
    let up = first == WAIT_OBJECT_0;
    if !up {
        let _ = child.kill();
        let _ = child.wait();
    }
    let _ = unsafe { CloseHandle(event) };
    Ok(up)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder() -> (PathBuf, Paths) {
        let dir = std::env::temp_dir().join(format!("shackpatch-update-{:x}", random()));
        fs::create_dir_all(&dir).unwrap();
        let p = Paths::of(dir.join("shackpatch.exe"));
        assert!(p.old.ends_with("shackpatch.old.exe") && p.new.ends_with("shackpatch.new.exe"));
        (dir, p)
    }

    #[test]
    fn a_running_program_is_swapped_and_swapped_back() {
        let (dir, p) = folder();
        // Any program that waits will do. This one is part of Windows, and shows nothing.
        let waits = PathBuf::from(std::env::var("SystemRoot").unwrap()).join("System32\\findstr.exe");
        fs::copy(&waits, &p.program).unwrap();
        let mut child = Command::new(&p.program)
            .arg("x")
            .creation_flags(CREATE_NO_WINDOW.0)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let before = fs::read(&p.program).unwrap();
        // One left over from last time is no problem.
        fs::write(&p.old, "older").unwrap();
        fs::write(&p.new, "new").unwrap();
        p.swap().unwrap();
        assert_eq!((fs::read(&p.program).unwrap(), fs::read(&p.old).unwrap()), (b"new".to_vec(), before.clone()));
        assert!(!p.new.exists() && child.try_wait().unwrap().is_none());
        p.swap_back().unwrap();
        assert!(fs::read(&p.program).unwrap() == before && !p.old.exists());
        child.kill().unwrap();
        child.wait().unwrap();
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_checked_file_cannot_be_changed_or_replaced() {
        let (dir, p) = folder();
        fs::write(&p.new, "new").unwrap();
        let sum = Sha256::digest("new").into();
        assert!(hold(&p.new, &[0; 32]).unwrap().is_none());
        let held = hold(&p.new, &sum).unwrap().unwrap();
        fs::write(dir.join("other"), "other").unwrap();
        assert!(fs::write(&p.new, "other").is_err());
        assert!(fs::rename(dir.join("other"), &p.new).is_err() && fs::remove_file(&p.new).is_err());
        assert_eq!(fs::read(&p.new).unwrap(), b"new");
        drop(held);
        fs::rename(&p.new, &p.program).unwrap();
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn without_a_new_program_nothing_changes() {
        let (dir, p) = folder();
        fs::write(&p.program, "running").unwrap();
        assert!(p.swap().is_err());
        assert!(fs::read(&p.program).unwrap() == b"running" && !p.old.exists());
        assert!(!answers(&p.program, Version::own()), "not a program");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn only_a_higher_version_is_worth_mentioning() {
        let found = |v: &str| newer(Some(&v.to_string())).is_some();
        assert!(found("999.0.0") && !found(env!("CARGO_PKG_VERSION")) && !found("0.0.1") && !found("junk"));
        assert!(newer(None).is_none());
    }
}
