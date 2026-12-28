//! The icon by the clock, which keeps ShackPatch reachable while its window is away.
//!
//! It has a thread and a hidden window of its own and looks at the board itself, so it goes on
//! whatever the main window does. That hidden window is also where a second start of the program
//! knocks, and where Windows says that the user is logging off.

use std::cell::RefCell;
use std::ffi::c_void;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering::SeqCst};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::Duration;

use shackpatch::link::Status;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, w};

use super::board::Board;
use super::fault;
use super::tray_icon::{Mark, draw, png};
use super::update::newer;

const CLASS: PCWSTR = w!("ShackPatch by the clock");
/// What Windows sends about the icon.
const FROM_ICON: u32 = WM_APP;
/// From this program: show the balloon that waits.
const BALLOON: u32 = WM_APP + 1;
/// Chosen with the keyboard. The `windows` crate does not have it.
const NIN_KEYSELECT: u32 = NIN_SELECT + 1;
const OPEN: usize = 1;
const SAFE: usize = 2;
const QUIT: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wish {
    Open,
    Quit,
}

/// What the icon says.
#[derive(Clone, Debug, PartialEq)]
pub struct Shown {
    pub mark: Mark,
    pub tip: String,
    /// How many transmitters are armed.
    armed: usize,
}

#[derive(Default)]
pub struct Tray {
    wish: Mutex<Option<Wish>>,
    asked: Condvar,
    /// Lets the main window have a look at the wish.
    pub on_wish: OnceLock<Box<dyn Fn() + Send + Sync>>,
    pub shown: Mutex<Option<Shown>>,
    balloon: Mutex<Option<String>>,
    window: AtomicIsize,
    /// Windows has accepted the icon.
    there: AtomicBool,
    /// Everything has stopped and is saved.
    ended: AtomicBool,
}

impl Tray {
    /// False if the program is already on its way out.
    fn ask(&self, wish: Wish) -> bool {
        let mut w = self.wish.lock().unwrap();
        if *w == Some(Wish::Quit) {
            return false;
        }
        *w = Some(wish);
        drop(w);
        self.asked.notify_all();
        if let Some(f) = self.on_wish.get() {
            f();
        }
        true
    }

    /// What the user wants, once. Quitting stays.
    pub fn wish(&self) -> Option<Wish> {
        let mut w = self.wish.lock().unwrap();
        let now = *w;
        w.take_if(|w| *w == Wish::Open);
        now
    }

    /// Waits until there is a wish, while there is no main window yet.
    pub fn wait(&self) -> Wish {
        let w = self.wish.lock().unwrap();
        let mut w = self.asked.wait_while(w, |w| w.is_none()).unwrap();
        let now = w.unwrap_or(Wish::Open);
        w.take_if(|w| *w == Wish::Open);
        now
    }

    /// Whether there is an icon to come back from.
    pub fn there(&self) -> bool {
        self.there.load(SeqCst)
    }

    /// Shows a balloon at the icon.
    pub fn tell(&self, text: &str) {
        *self.balloon.lock().unwrap() = Some(text.into());
        self.post(BALLOON, 0, 0);
    }

    /// Everything has stopped: takes the icon away, and lets Windows go on logging off.
    pub fn end(&self, thread: JoinHandle<()>) {
        self.ended.store(true, SeqCst);
        // Until the thread has seen it, in case it is still starting.
        while !thread.is_finished() {
            self.post(WM_CLOSE, 0, 0);
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = thread.join();
    }

    fn post(&self, message: u32, w: usize, l: isize) {
        let window = HWND(self.window.load(SeqCst) as *mut c_void);
        if !window.is_invalid() {
            let _ = unsafe { PostMessageW(Some(window), message, WPARAM(w), LPARAM(l)) };
        }
    }

    /// For test scripts: the same messages that Windows sends when somebody uses the icon, without
    /// going through the taskbar. False if there is no such thing to do.
    pub fn pretend(&self, what: &str) -> bool {
        match what {
            "open" => self.post(FROM_ICON, 0, NIN_SELECT as isize),
            "safe" => self.post(WM_COMMAND, SAFE, 0),
            "quit" => self.post(WM_COMMAND, QUIT, 0),
            "log off" => self.post(WM_ENDSESSION, 1, 0),
            _ => return false,
        }
        true
    }
}

/// Asks the running program with these settings to show its window. False if it does not answer.
pub fn knock(key: &str) -> bool {
    let (mut pid, mut answer) = (0, 0);
    unsafe {
        let Ok(window) = FindWindowW(CLASS, &HSTRING::from(key)) else { return false };
        GetWindowThreadProcessId(window, Some(&mut pid));
        // Only the program that the user just started may put a window in front, or pass that on.
        let _ = AllowSetForegroundWindow(pid);
        let sent = SendMessageTimeoutW(window, knocking(), WPARAM(0), LPARAM(0), SMTO_ABORTIFHUNG, 3000, Some(&mut answer));
        sent.0 != 0 && answer == 1
    }
}

fn knocking() -> u32 {
    static ID: OnceLock<u32> = OnceLock::new();
    *ID.get_or_init(|| unsafe { RegisterWindowMessageW(w!("ShackPatch: show your window")) })
}

/// Sent to everybody when the taskbar starts, also after it crashed. All icons are gone then.
fn new_taskbar() -> u32 {
    static ID: OnceLock<u32> = OnceLock::new();
    *ID.get_or_init(|| unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) })
}

/// Another PC of the station.
struct Pc {
    name: String,
    linked: bool,
    /// A cord on the board goes to it or comes from it.
    needed: bool,
}

#[derive(Default)]
struct Facts {
    in_station: bool,
    pcs: Vec<Pc>,
    cords: usize,
    armed: Vec<String>,
    /// Why a transmitter went safe by itself while nobody could see it.
    went_safe: Option<String>,
    problem: bool,
    newer: Option<String>,
}

impl Facts {
    fn of(board: &Board) -> Facts {
        let config = board.config();
        let view = board.link_view();
        let seen = board.seen.lock().unwrap();
        let needed = |id: &String| config.patches().iter().any(|p| p.pc() == Some(id));
        Facts {
            in_station: view.station.is_some(),
            pcs: view
                .members
                .iter()
                .map(|m| Pc { name: m.name.clone(), linked: m.status == Status::Linked, needed: needed(&m.id) })
                .collect(),
            cords: config.patches().len(),
            armed: board.armed().iter().map(|d| config.dest_title(d)).collect(),
            went_safe: board.went_safe.lock().unwrap().clone().filter(|_| board.window_away()),
            problem: [&seen.port_error, &seen.save_error, &seen.key_error].iter().any(|e| e.is_some()),
            newer: newer(config.updates.newest.as_ref()).map(|v| v.to_string()),
        }
    }

    fn show(&self) -> Shown {
        let names = |linked| self.pcs.iter().filter(|p| p.linked == linked).map(|p| p.name.clone()).collect::<Vec<_>>();
        let (there, away) = (names(true), names(false));
        // Of several PCs it is normal that some are off, as long as no cord needs them.
        let missing = !self.pcs.is_empty() && (there.is_empty() || self.pcs.iter().any(|p| p.needed && !p.linked));
        let mark = match () {
            _ if !self.armed.is_empty() => Mark::Armed,
            _ if self.went_safe.is_some() || self.problem || missing => Mark::Look,
            _ if there.is_empty() => Mark::Alone,
            _ => Mark::Linked,
        };
        let mut parts = vec![];
        if !self.armed.is_empty() {
            parts.push(format!("TRANSMITTER ARMED ({})", self.armed.join(", ")));
        } else if let Some(why) = &self.went_safe {
            parts.push(why.trim_end_matches('.').into());
        }
        if self.problem {
            parts.push("something is wrong, open the window to see what".into());
        }
        if !self.in_station {
            parts.push("not in a station".into());
        } else if self.pcs.is_empty() {
            parts.push("no other PC in the station yet".into());
        }
        if !there.is_empty() {
            parts.push(format!("linked to {}", there.join(" and ")));
        }
        if !away.is_empty() {
            let are = if away.len() == 1 { "is" } else { "are" };
            parts.push(format!("{} {are} not there", away.join(" and ")));
        }
        parts.push(match self.cords {
            0 => "no cords".into(),
            1 => "1 cord".into(),
            n => format!("{n} cords"),
        });
        if let Some(v) = &self.newer {
            parts.push(format!("version {v} is out"));
        }
        Shown { mark, tip: format!("ShackPatch: {}", parts.join(", ")), armed: self.armed.len() }
    }
}

/// Copies text into one of Windows' fixed fields, cut off with dots if it is too long.
fn put(field: &mut [u16], text: &str) {
    let mut end = 0;
    let room = field.len() - 1;
    let fits = text.encode_utf16().count() <= room;
    for c in text.chars() {
        if end + c.len_utf16() > if fits { room } else { room - 1 } {
            break;
        }
        end += c.encode_utf16(&mut field[end..]).len();
    }
    if !fits {
        field[end] = '…' as u16;
        end += 1;
    }
    field[end] = 0;
}

/// Belongs to the thread of the icon.
struct Icon {
    board: Arc<Board>,
    window: HWND,
    picture: RefCell<HICON>,
    /// The last reason there was a balloon about.
    told: RefCell<Option<String>>,
}

thread_local! {
    static ICON: RefCell<Option<Rc<Icon>>> = const { RefCell::new(None) };
}

impl Icon {
    fn data(&self) -> NOTIFYICONDATAW {
        let mut d = NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: self.window, uID: 1, ..Default::default() };
        d.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        d
    }

    /// Brings the icon up to date with the board.
    fn refresh(&self) {
        if fault::down() {
            return;
        }
        let tray = &self.board.tray;
        let facts = Facts::of(&self.board);
        let now = facts.show();
        let before = tray.shown.lock().unwrap().replace(now.clone());
        if before.as_ref() != Some(&now) || !tray.there() {
            self.put_up(&now);
        }
        let mut told = self.told.borrow_mut();
        if *told != facts.went_safe {
            told.clone_from(&facts.went_safe);
            if let Some(why) = &facts.went_safe {
                self.balloon(why);
            }
        }
    }

    fn put_up(&self, now: &Shown) {
        let mut d = self.data();
        d.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
        d.uCallbackMessage = FROM_ICON;
        unsafe {
            let size = GetSystemMetrics(SM_CXSMICON).max(16);
            let picture = png(&draw(now.mark, size as usize), size as usize).ok();
            let picture = picture.and_then(|p| CreateIconFromResourceEx(&p, true, 0x0003_0000, size, size, LR_DEFAULTCOLOR).ok());
            d.hIcon = picture.unwrap_or_default();
            let tray = &self.board.tray;
            if !tray.there() {
                // Windows keeps the first text as the name of the icon, for those who have it read out.
                put(&mut d.szTip, "ShackPatch");
                let _ = Shell_NotifyIconW(NIM_ADD, &d);
                let _ = Shell_NotifyIconW(NIM_SETVERSION, &d);
            }
            put(&mut d.szTip, &now.tip);
            // Tells whether it is there: a busy taskbar can say no to adding and do it all the same.
            tray.there.store(Shell_NotifyIconW(NIM_MODIFY, &d).as_bool(), SeqCst);
            let old = self.picture.replace(d.hIcon);
            if !old.is_invalid() {
                let _ = DestroyIcon(old);
            }
        }
    }

    fn balloon(&self, text: &str) {
        let mut d = self.data();
        d.uFlags = NIF_INFO;
        // Without Windows' sound, which could end up in a cord.
        d.dwInfoFlags = NIIF_WARNING | NIIF_NOSOUND;
        put(&mut d.szInfoTitle, "ShackPatch");
        put(&mut d.szInfo, text);
        let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &d) };
    }

    fn menu(&self, at: POINT) {
        let armed = self.board.armed().len();
        unsafe {
            let Ok(menu) = CreatePopupMenu() else { return };
            let _ = AppendMenuW(menu, MF_STRING, OPEN, w!("Open ShackPatch"));
            if armed > 0 {
                let text = if armed == 1 { w!("Make the transmitter safe") } else { w!("Make the transmitters safe") };
                let _ = AppendMenuW(menu, MF_STRING, SAFE, text);
            }
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            let _ = AppendMenuW(menu, MF_STRING, QUIT, w!("Quit ShackPatch"));
            let _ = SetMenuDefaultItem(menu, OPEN as u32, 0);
            // Otherwise the menu stays when the user clicks elsewhere.
            let _ = SetForegroundWindow(self.window);
            let _ = TrackPopupMenu(menu, TPM_RIGHTBUTTON, at.x, at.y, None, self.window, None);
            let _ = PostMessageW(Some(self.window), WM_NULL, WPARAM(0), LPARAM(0));
            let _ = DestroyMenu(menu);
        }
    }

    fn make_safe(&self) {
        self.board.disarm(|_| true, "");
        self.refresh();
    }

    fn quit(&self) {
        self.make_safe();
        self.board.tray.ask(Wish::Quit);
    }

    /// The user is logging off. Windows ends the program when this returns, or after five seconds.
    fn session_ends(&self) {
        self.quit();
        self.board.save_if_needed();
        for _ in 0..80 {
            if self.board.tray.ended.load(SeqCst) {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

extern "system" fn on_message(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // A copy, because a menu that is open handles other messages meanwhile.
    let icon = ICON.with(|i| i.borrow().clone());
    let Some(icon) = icon else { return unsafe { DefWindowProcW(window, message, w, l) } };
    match message {
        WM_TIMER => icon.refresh(),
        BALLOON => {
            // Not in one line, which would keep the lock while Windows shows it.
            let text = icon.board.tray.balloon.lock().unwrap().take();
            if let Some(text) = text {
                icon.balloon(&text);
            }
        }
        FROM_ICON => match l.0 as u32 & 0xFFFF {
            NIN_SELECT | NIN_KEYSELECT | NIN_BALLOONUSERCLICK => {
                icon.board.tray.ask(Wish::Open);
            }
            WM_CONTEXTMENU => icon.menu(POINT { x: (w.0 & 0xFFFF) as i16 as i32, y: (w.0 >> 16 & 0xFFFF) as i16 as i32 }),
            _ => {}
        },
        WM_COMMAND => match w.0 & 0xFFFF {
            OPEN => {
                icon.board.tray.ask(Wish::Open);
            }
            SAFE => icon.make_safe(),
            QUIT => icon.quit(),
            _ => {}
        },
        WM_QUERYENDSESSION => return LRESULT(1),
        WM_ENDSESSION if w.0 != 0 => icon.session_ends(),
        WM_CLOSE => unsafe {
            // From `end`, or from somebody who wants the program to end, like taskkill.
            if icon.board.tray.ended.load(SeqCst) {
                let _ = DestroyWindow(window);
            } else {
                icon.quit();
            }
        },
        WM_DESTROY => unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &icon.data());
            icon.board.tray.there.store(false, SeqCst);
            ICON.with(|i| i.borrow_mut().take());
            PostQuitMessage(0);
        },
        m if m == knocking() => return LRESULT(icon.board.tray.ask(Wish::Open) as isize),
        m if m == new_taskbar() => {
            icon.board.tray.there.store(false, SeqCst);
            icon.refresh();
        }
        _ => return unsafe { DefWindowProcW(window, message, w, l) },
    }
    LRESULT(0)
}

/// The window of the icon, for `remove_icon`.
static ICON_WINDOW: AtomicIsize = AtomicIsize::new(0);

/// For when the program ends without closing: otherwise the icon stays until the mouse touches it.
pub fn remove_icon() {
    let window = HWND(ICON_WINDOW.swap(0, SeqCst) as *mut c_void);
    if !window.is_invalid() {
        let d = NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: window, uID: 1, ..Default::default() };
        let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &d) };
    }
}

/// Puts up the icon. `key` stands for the settings file, see `single`.
pub fn start(board: &Arc<Board>, key: &str) -> JoinHandle<()> {
    let (board, key) = (board.clone(), HSTRING::from(key));
    let run = move || unsafe {
        let class = WNDCLASSW { lpfnWndProc: Some(on_message), lpszClassName: CLASS, ..Default::default() };
        RegisterClassW(&class);
        // Not a window for messages only: those do not hear about a new taskbar or about logging off.
        let made = CreateWindowExW(WS_EX_TOOLWINDOW, CLASS, &key, WS_POPUP, 0, 0, 0, 0, None, None, None, None);
        let window = match made {
            Ok(w) => w,
            Err(e) => return eprintln!("note: no icon by the clock: {e}"),
        };
        // A second start may knock although this one runs as administrator.
        let _ = ChangeWindowMessageFilterEx(window, knocking(), MSGFLT_ALLOW, None);
        let _ = ChangeWindowMessageFilterEx(window, new_taskbar(), MSGFLT_ALLOW, None);
        let icon = Rc::new(Icon { board: board.clone(), window, picture: RefCell::default(), told: RefCell::default() });
        ICON.with(|i| *i.borrow_mut() = Some(icon.clone()));
        board.tray.window.store(window.0 as isize, SeqCst);
        ICON_WINDOW.store(window.0 as isize, SeqCst);
        icon.refresh();
        SetTimer(Some(window), 1, 500, None);
        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).0 > 0 {
            DispatchMessageW(&m);
        }
        board.tray.window.store(0, SeqCst);
        ICON_WINDOW.store(0, SeqCst);
    };
    std::thread::Builder::new().name("tray".into()).spawn(run).expect("thread")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pc(name: &str, linked: bool, needed: bool) -> Pc {
        Pc { name: name.into(), linked, needed }
    }

    #[test]
    fn the_icon_says_how_things_are() {
        let mut f = Facts::default();
        let is = |f: &Facts, mark, tip: &str| {
            let s = f.show();
            assert_eq!((s.mark, s.tip.as_str()), (mark, tip));
        };
        is(&f, Mark::Alone, "ShackPatch: not in a station, no cords");
        f.in_station = true;
        is(&f, Mark::Alone, "ShackPatch: no other PC in the station yet, no cords");
        f.pcs = vec![pc("DESK-PC", true, true)];
        f.cords = 2;
        is(&f, Mark::Linked, "ShackPatch: linked to DESK-PC, 2 cords");
        f.pcs[0].linked = false;
        is(&f, Mark::Look, "ShackPatch: DESK-PC is not there, 2 cords");
        // One of several that nothing here needs.
        f.pcs = vec![pc("DESK-PC", true, true), pc("LAPTOP", false, false)];
        is(&f, Mark::Linked, "ShackPatch: linked to DESK-PC, LAPTOP is not there, 2 cords");
        f.pcs[1].needed = true;
        is(&f, Mark::Look, "ShackPatch: linked to DESK-PC, LAPTOP is not there, 2 cords");
        f.went_safe = Some("Radio is safe again: LAPTOP has gone.".into());
        is(&f, Mark::Look, "ShackPatch: Radio is safe again: LAPTOP has gone, linked to DESK-PC, LAPTOP is not there, 2 cords");
        // Nothing hides an armed transmitter.
        f.armed = vec!["Radio".into()];
        f.problem = true;
        let s = f.show();
        assert!(s.mark == Mark::Armed && s.tip.starts_with("ShackPatch: TRANSMITTER ARMED (Radio), "));
    }

    #[test]
    fn long_text_is_cut_off() {
        let text = |field: &[u16]| String::from_utf16(&field[..field.iter().position(|c| *c == 0).unwrap()]).unwrap();
        let mut f = [7u16; 6];
        put(&mut f, "12345");
        assert_eq!(text(&f), "12345");
        put(&mut f, "123456");
        assert_eq!(text(&f), "1234…");
        put(&mut f, "123🔌6");
        assert_eq!(text(&f), "123…");
    }

    #[test]
    fn quitting_cannot_be_taken_back() {
        let t = Tray::default();
        assert!(t.ask(Wish::Open) && t.wish() == Some(Wish::Open) && t.wish().is_none());
        assert!(t.ask(Wish::Quit) && !t.ask(Wish::Open));
        assert!(t.wish() == Some(Wish::Quit) && t.wait() == Wish::Quit);
    }
}
