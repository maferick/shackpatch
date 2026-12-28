pub mod autostart;
pub mod board;
pub mod cables;
pub mod config;
pub mod devices;
pub mod fault;
pub mod firewall;
pub mod http;
pub mod input;
pub mod net;
pub mod patching;
pub mod program;
pub mod recv;
pub mod send;
pub mod single;
pub mod stalls;
pub mod station_boards;
pub mod secret;
pub mod taps;
pub mod transmit;
pub mod tray;
pub mod tray_icon;
pub mod update;

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

use anyhow::Result;

/// How much longer this PC seems to have slept, for tests.
static SLEPT_NS: AtomicU64 = AtomicU64::new(0);

/// Nanoseconds since the program first asked. Goes on while the PC sleeps, so it can jump by hours.
pub fn now_ns() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_nanos() as u64 + SLEPT_NS.load(Relaxed)
}

/// For test scripts: as if this PC wakes up after this many hours.
pub fn pretend_sleep(hours: f64) {
    SLEPT_NS.fetch_add((hours * 3.6e12) as u64, Relaxed);
}

/// What makes sound by the clock may fall behind when the PC is busy, and catches up. Being more than
/// this behind means that the PC slept, or that the program stood still. Then it goes on from now.
pub const BACKLOG_NS: u64 = 1_000_000_000;

/// How much of something has been made: `made`, unless that is more than a second behind `due`.
pub fn catch_up(made: u64, due: u64, per_second: u64) -> u64 {
    if due.saturating_sub(made) > per_second { due } else { made }
}

static STOP: AtomicBool = AtomicBool::new(false);

pub fn stopping() -> bool {
    STOP.load(Relaxed)
}

pub fn stop() {
    STOP.store(true, Relaxed);
}

/// Gives the calling thread the priority Windows reserves for audio work. Without this, a busy PC
/// delays packets long enough to empty the receiver's buffer.
pub fn use_audio_priority() {
    let period = shackpatch::WIRE_RATE / 100;
    if let Err(e) = audio_thread_priority::promote_current_thread_to_real_time(period, shackpatch::WIRE_RATE) {
        eprintln!("note: could not raise thread priority: {e}");
    }
}

/// Decides when a run is over and when a stats line is due.
pub struct Pacer {
    start: Instant,
    limit: Option<Duration>,
    lines: u32,
}

impl Pacer {
    pub fn new(duration_s: Option<f64>) -> Result<Self> {
        ctrlc::set_handler(stop)?;
        let limit = duration_s.map(Duration::try_from_secs_f64).transpose()?;
        Ok(Pacer { start: Instant::now(), limit, lines: 0 })
    }

    pub fn running(&self) -> bool {
        !stopping() && self.limit.is_none_or(|l| self.start.elapsed() < l)
    }

    /// Returns the elapsed whole seconds once per second.
    pub fn line_due(&mut self) -> Option<u32> {
        if self.start.elapsed() < Duration::from_secs(self.lines as u64 + 1) {
            return None;
        }
        self.lines += 1;
        Some(self.lines)
    }

    pub fn elapsed_s(&self) -> f64 {
        self.start.elapsed().as_secs_f64()
    }
}

/// Windows 11 makes programs run slower and wake up less precisely while their window is covered or
/// minimised. The sound has to keep going then.
pub fn keep_pace() {
    use windows::Win32::System::Threading::*;
    let state = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED | PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION,
        StateMask: 0,
    };
    let size = size_of_val(&state) as u32;
    let result = unsafe {
        SetProcessInformation(GetCurrentProcess(), ProcessPowerThrottling, &raw const state as _, size)
    };
    if let Err(e) = result {
        eprintln!("note: Windows may slow ShackPatch down in the background: {e}");
    }
}

/// Opens a web page or a page of Windows' settings, as if the user had clicked a link.
pub fn open(what: &str) -> anyhow::Result<()> {
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let what = windows::core::HSTRING::from(what);
    let code = unsafe { ShellExecuteW(None, windows::core::w!("open"), &what, None, None, SW_SHOWNORMAL) }.0 as usize;
    anyhow::ensure!(code > 32, "error {code}");
    Ok(())
}

/// Processor time this program has used.
pub fn cpu_seconds() -> f64 {
    use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    let mut t = [windows::Win32::Foundation::FILETIME::default(); 4];
    let [created, ended, kernel, user] = &mut t;
    let _ = unsafe { GetProcessTimes(GetCurrentProcess(), created, ended, kernel, user) };
    [t[2], t[3]].iter().map(|t| ((t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64) as f64 / 1e7).sum()
}

/// A message box, for when there is no window to show the problem in.
pub fn show_error(text: &str) {
    use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
    use windows::core::{HSTRING, w};
    unsafe { MessageBoxW(None, &HSTRING::from(text), w!("ShackPatch"), MB_OK | MB_ICONERROR) };
}
