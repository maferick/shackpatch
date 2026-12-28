//! What happens when a part of the program fails, which should never happen: it is never left half
//! alive. Transmitters go silent, nothing is sent any more, and ShackPatch starts itself again and
//! says so in its window. If that keeps happening it stops, and says that.

use std::panic::PanicHookInfo;
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::time::{Duration, Instant};

use windows::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};

use super::{show_error, tray, update};

/// Set for the program that is started again: how often in a row, and where it went wrong.
const FELL: &str = "SHACKPATCH_FELL";
/// Going wrong again within this time counts as in a row.
const SOON: Duration = Duration::from_secs(60);
const MOST: u32 = 3;
/// Until the sound card has faded out.
const FADE: Duration = Duration::from_millis(100);

static DOWN: AtomicBool = AtomicBool::new(false);
/// What a test script wants to go wrong.
static WANTED: Mutex<Option<String>> = Mutex::new(None);

/// Something went wrong, and this program is about to end.
pub fn down() -> bool {
    DOWN.load(SeqCst)
}

/// From now on, a panic in any thread ends the program and starts it again.
pub fn watch(test: bool) {
    let start = Instant::now();
    let print = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if DOWN.swap(true, SeqCst) {
            // A thread that stumbles over what the first one left behind.
            stay();
        }
        print(info);
        std::thread::sleep(FADE);
        fall(test, start.elapsed(), &place(info));
    }));
}

fn stay() -> ! {
    loop {
        std::thread::sleep(Duration::from_secs(60));
    }
}

/// File and line, for whoever has to find the cause. No folders.
fn place(info: &PanicHookInfo) -> String {
    let at = |l: &std::panic::Location| format!("{} line {}", l.file().rsplit(['/', '\\']).next().unwrap_or_default(), l.line());
    info.location().map_or("an unknown place".into(), at)
}

/// Must not need any lock, because the thread that went wrong may hold it.
fn fall(test: bool, ran: Duration, place: &str) -> ! {
    let times = in_a_row(std::env::var(FELL).ok().as_deref(), ran);
    // A new version that fails before its window is up: the old one is waiting, and comes back.
    if !update::on_trial() {
        let again = times < MOST && start_again(&format!("{times} {place}"));
        if !again {
            let text = format!("Something went wrong in ShackPatch ({place}), and starting it again did not help. It has stopped.");
            if test {
                eprintln!("{text}");
            } else {
                tray::remove_icon();
                show_error(&text);
            }
        }
    }
    end(101)
}

fn in_a_row(before: Option<&str>, ran: Duration) -> u32 {
    let before = before.and_then(|b| b.split(' ').next()?.parse::<u32>().ok()).filter(|_| ran < SOON);
    before.unwrap_or(0) + 1
}

fn start_again(why: &str) -> bool {
    let program = std::env::current_exe();
    program.and_then(|p| update::again(&mut Command::new(p)).env(FELL, why).spawn()).is_ok()
}

fn end(code: u32) -> ! {
    tray::remove_icon();
    unsafe {
        let _ = TerminateProcess(GetCurrentProcess(), code);
    }
    stay()
}

/// If the program was started again by the one before: what to tell the user.
pub fn note() -> Option<String> {
    let why = std::env::var(FELL).ok()?;
    let place = why.split_once(' ').map_or("", |(_, p)| p);
    Some(format!(
        "Something went wrong in ShackPatch, so it started itself again. Transmitters are safe until you arm them. (For a bug report: {place}.)"
    ))
}

/// This run was started because the one before went wrong.
pub fn fell() -> bool {
    std::env::var_os(FELL).is_some()
}

/// For the program that comes after this one for another reason.
pub fn forget(c: &mut Command) -> &mut Command {
    c.env_remove(FELL)
}

/// Ends the program if closing it takes longer than this, whatever hangs. Everything that can be
/// saved is saved by then. `then` says whether it has to start again, because an update is waiting.
pub fn limit(longest: Duration, then: impl Fn() -> bool + Send + 'static) -> Limit {
    let (done, wait) = std::sync::mpsc::channel::<()>();
    std::thread::spawn(move || {
        if wait.recv_timeout(longest) == Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
            DOWN.store(true, SeqCst);
            eprintln!("closing took too long");
            if then() {
                start_again("0 closing");
            }
            end(0);
        }
    });
    Limit { _done: done }
}

/// Dropped when it was in time.
pub struct Limit {
    _done: std::sync::mpsc::Sender<()>,
}

/// For test scripts: "fail patching" or "hang patching", or "network" instead.
pub fn ask(what: &str) {
    *WANTED.lock().unwrap() = Some(what.into());
}

/// Where a script can make something go wrong.
pub fn here(place: &str) {
    let mut wanted = WANTED.lock().unwrap();
    let Some(what) = wanted.take_if(|w| w.ends_with(place)) else { return };
    drop(wanted);
    if what.starts_with("hang") {
        stay();
    }
    panic!("a test script asked for this");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_gives_up_only_when_it_goes_wrong_again_and_again() {
        let (soon, late) = (Duration::from_secs(5), Duration::from_secs(3600));
        assert_eq!(in_a_row(None, soon), 1);
        assert_eq!(in_a_row(Some("1 net.rs line 3"), soon), 2);
        assert_eq!(in_a_row(Some("2 net.rs line 3"), soon), MOST);
        assert_eq!(in_a_row(Some("2 net.rs line 3"), late), 1);
        assert_eq!(in_a_row(Some("junk"), soon), 1);
    }
}
