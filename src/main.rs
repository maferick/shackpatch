//! Without arguments this opens the switchboard window. The subcommands are for testing.

mod app;
mod gui;

use std::path::PathBuf;
use std::str::FromStr;

use clap::{Args, Parser, Subcommand};
use shackpatch::packet::MAX_SAMPLES;

/// A switchboard for sound between two Windows PCs. Start it without arguments for the window.
#[derive(Parser)]
#[command(version)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
    #[command(flatten)]
    window: WindowArgs,
}

#[derive(Args)]
struct WindowArgs {
    /// Settings file to use instead of shackpatch.json next to the program.
    #[arg(long)]
    config: Option<PathBuf>,
    /// Start as an icon by the clock, without the window. "Start with Windows" uses this.
    #[arg(long)]
    in_tray: bool,
    /// Use only the network interface with this address, whatever the settings say. 127.0.0.1 keeps
    /// ShackPatch off the network.
    #[arg(long)]
    listen_on: Option<std::net::IpAddr>,
    /// Save a picture of the window as a PNG file.
    #[arg(long)]
    screenshot: Option<PathBuf>,
    /// How long after the start to take the picture.
    #[arg(long, default_value_t = 3.0)]
    screenshot_after_s: f64,
    /// Close the program after taking the picture.
    #[arg(long)]
    exit_after_screenshot: bool,
    /// Draw with OpenGL, for a PC where the normal way fails.
    #[arg(long)]
    opengl: bool,
    /// Test run: honours the "test" section of the settings file (stand-in devices), stays on
    /// 127.0.0.1 unless --listen-on says otherwise, and never opens a message box.
    #[arg(long)]
    test: bool,
    /// Testing: operate the window from a file, see src/gui/script.rs. The first step that fails
    /// ends the run with exit code 1; the reason is on stderr and in <script>.log.
    #[arg(long, requires = "test")]
    script: Option<PathBuf>,
}

#[derive(Subcommand)]
enum Command {
    /// List capture and playback devices.
    Devices,
    /// Show which virtual cables are found, and which programs have a device open.
    Cables,
    /// Capture audio and send it to `recv`. Unprotected, so only within this PC.
    Send(SendArgs),
    /// Receive audio from `send` and play it. Unprotected, so only within this PC.
    Recv(RecvArgs),
}

#[derive(Args)]
pub struct SendArgs {
    /// Where `recv` listens, for example 127.0.0.1:47000.
    #[arg(long)]
    pub to: String,
    /// Capture device (index or part of its name), loopback:<playback device>, program:<name>, or tone:<Hz>.
    #[arg(long)]
    pub source: Source,
    /// Audio per packet, 1 to 14 ms.
    #[arg(long, default_value_t = 10, value_parser = clap::value_parser!(u32).range(1..=MAX_FRAME_MS))]
    pub frame_ms: u32,
    /// Gain applied before sending.
    #[arg(long, default_value_t = 0.0, allow_negative_numbers = true)]
    pub gain_db: f32,
    /// Stop after this many seconds.
    #[arg(long)]
    pub duration_s: Option<f64>,
    /// Testing: run the tone generator's clock this many ppm fast, like a drifting sound card.
    #[arg(long, default_value_t = 0.0, allow_negative_numbers = true)]
    pub tone_clock_ppm: f64,
}

const MAX_FRAME_MS: i64 = (MAX_SAMPLES / 48) as i64;

#[derive(Args)]
pub struct RecvArgs {
    /// Local address and UDP port, for example 127.0.0.1:47000.
    #[arg(long)]
    pub listen: String,
    /// Playback device (index or part of its name), wav:<path>, or null.
    #[arg(long)]
    pub sink: Sink,
    /// Jitter buffer target.
    #[arg(long, default_value_t = 40.0, value_parser = buffer_ms)]
    pub buffer_ms: f64,
    /// Stop after this many seconds.
    #[arg(long)]
    pub duration_s: Option<f64>,
}

fn buffer_ms(s: &str) -> Result<f64, String> {
    match s.parse::<f64>() {
        Ok(v) if (5.0..=1000.0).contains(&v) => Ok(v),
        _ => Err("must be between 5 and 1000".into()),
    }
}

#[derive(Clone, Debug)]
pub enum Source {
    Capture(String),
    Loopback(String),
    Program(String),
    Tone(f64),
}

impl FromStr for Source {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        if let Some(hz) = s.strip_prefix("tone:") {
            return match hz.parse::<f64>() {
                Ok(v) if v > 0.0 && v < 24_000.0 => Ok(Source::Tone(v)),
                _ => Err("tone must be between 0 and 24000 Hz".into()),
            };
        }
        if let Some(name) = s.strip_prefix("program:") {
            return Ok(Source::Program(name.into()));
        }
        Ok(match s.strip_prefix("loopback:") {
            Some(d) => Source::Loopback(d.into()),
            None => Source::Capture(s.into()),
        })
    }
}

#[derive(Clone, Debug)]
pub enum Sink {
    Device(String),
    Wav(PathBuf),
    Null,
}

impl FromStr for Sink {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        Ok(match s.strip_prefix("wav:") {
            Some(p) => Sink::Wav(p.into()),
            None if s == "null" => Sink::Null,
            None => Sink::Device(s.into()),
        })
    }
}

/// Windows versions before 11 24H2 ignore the manifest's request and open a console window on a
/// double-click. If this program is alone in its console, nobody asked for one.
fn drop_own_console() {
    use windows::Win32::System::Console::{FreeConsole, GetConsoleProcessList};
    let mut ids = [0u32; 2];
    unsafe {
        if GetConsoleProcessList(&mut ids) == 1 {
            let _ = FreeConsole();
        }
    }
}

/// Opens the window. Some PCs cannot draw it the normal way; those get a second try with OpenGL,
/// in a new process because a process can only set up its window system once.
fn window(w: WindowArgs) -> anyhow::Result<()> {
    drop_own_console();
    let (opengl, test) = (w.opengl, w.test);
    let result = gui::run(gui::Options {
        config: w.config,
        in_tray: w.in_tray,
        listen_on: w.listen_on.or(test.then_some(std::net::Ipv4Addr::LOCALHOST.into())),
        test,
        screenshot: w.screenshot,
        screenshot_after_s: w.screenshot_after_s,
        exit_after_screenshot: w.exit_after_screenshot,
        script: w.script,
        opengl,
    });
    let Err(e) = result else { return Ok(()) };
    if test {
        // Whoever runs the test reads stderr; a box would block it and bother the user.
        return Err(e);
    }
    if !opengl {
        let again = std::process::Command::new(std::env::current_exe()?)
            // Somebody was waiting for the window.
            .args(std::env::args_os().skip(1).filter(|a| a != app::autostart::IN_TRAY))
            .arg("--opengl")
            .status()?;
        std::process::exit(again.code().unwrap_or(1));
    }
    app::show_error(&format!(
        "ShackPatch could not start.\n\nRestarting the PC or updating its graphics driver usually helps.\n\nDetails: {e:#}"
    ));
    Err(e)
}

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    match cli.command {
        None => window(cli.window),
        Some(Command::Devices) => app::devices::list(),
        Some(Command::Cables) => app::cables::list(),
        Some(Command::Send(a)) => app::send::run(a),
        Some(Command::Recv(a)) => app::recv::run(a),
    }
}
