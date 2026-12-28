//! The sound of one program, taken from Windows without a virtual cable.
//!
//! Windows calls this process loopback: it hands over what a process and everything it started
//! play, on whichever device. A program is remembered by its name, because it gets another process
//! number every time it starts.

use std::collections::{BTreeSet, VecDeque};
use std::mem::ManuallyDrop;
use std::sync::OnceLock;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use shackpatch::WIRE_RATE;
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::StructuredStorage::{PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0};
use windows::Win32::System::Com::{BLOB, COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::Variant::VT_BLOB;
use windows::core::{IUnknown, Interface, Ref, implement};

use super::cables::known_as;
use super::BACKLOG_NS;
use super::taps::Pair;

/// How often to look for copies that started or stopped.
const LOOK: Duration = Duration::from_secs(1);
/// Without anything from Windows for this long, silence takes over.
const PATIENCE_NS: u64 = 60_000_000;
/// The most sound that waits here, for a second copy that runs ahead of the first.
const LONGEST: usize = WIRE_RATE as usize / 10;

/// A running process.
#[derive(Clone, Debug)]
pub struct Process {
    pub pid: u32,
    pub parent: u32,
    /// File name without ".exe".
    pub file: String,
}

pub fn processes() -> Vec<Process> {
    let mut out = vec![];
    unsafe {
        let Ok(h) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return out };
        let mut e = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(h, &mut e);
        while more.is_ok() {
            let end = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(e.szExeFile.len());
            let name = String::from_utf16_lossy(&e.szExeFile[..end]);
            let file = std::path::Path::new(&name).file_stem().unwrap_or_default().to_string_lossy().into();
            out.push(Process { pid: e.th32ProcessID, parent: e.th32ParentProcessID, file });
            more = Process32NextW(h, &mut e);
        }
        let _ = CloseHandle(h);
    }
    out
}

/// ShackPatch must not hear itself, nor another copy of itself.
pub fn is_us(file: &str) -> bool {
    let own = std::env::current_exe().ok();
    let own = own.as_ref().and_then(|p| p.file_stem()).map(|s| s.to_string_lossy());
    file.eq_ignore_ascii_case("shackpatch") || own.is_some_and(|o| o.eq_ignore_ascii_case(file))
}

fn is_called(file: &str, name: &str) -> bool {
    file.eq_ignore_ascii_case(name) || known_as(file).eq_ignore_ascii_case(name)
}

/// The running copies of a program: its processes that were not started by another one of them.
/// A browser has many processes, and Windows takes the rest of the family along with the first.
/// A copy whose family includes process `me` is left out.
pub fn copies(name: &str, all: &[Process], me: u32) -> Vec<u32> {
    let find = |pid: u32| all.iter().find(|p| p.pid == pid);
    let mut above = vec![];
    let mut at = find(me);
    while let Some(p) = at.filter(|p| !above.contains(&p.pid)) {
        above.push(p.pid);
        at = find(p.parent);
    }
    let same = |p: &&Process| is_called(&p.file, name) && !is_us(&p.file);
    let first = |p: &&Process| find(p.parent).filter(|q| q.pid != p.pid && same(q)).is_none();
    all.iter().filter(same).filter(first).map(|p| p.pid).filter(|p| !above.contains(p)).collect()
}

/// Which of these programs run now.
pub fn running(wanted: BTreeSet<String>) -> Vec<String> {
    if wanted.is_empty() {
        return vec![];
    }
    let all = processes();
    wanted.into_iter().filter(|p| !copies(p, &all, std::process::id()).is_empty()).collect()
}

/// Told by Windows, on one of its own threads, that the capture is ready.
#[implement(IActivateAudioInterfaceCompletionHandler)]
struct Ready(Sender<()>);

impl IActivateAudioInterfaceCompletionHandler_Impl for Ready_Impl {
    fn ActivateCompleted(&self, _: Ref<IActivateAudioInterfaceAsyncOperation>) -> windows::core::Result<()> {
        let _ = self.0.send(());
        Ok(())
    }
}

/// Opens the sound of a process and all it started, at 48 kHz in stereo. Windows converts.
fn open(pid: u32) -> Result<IAudioClient> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        // Not on the stack: Windows does not say how long it needs these, so if it does not answer they
        // stay for ever.
        let mut params = Box::new(AUDIOCLIENT_ACTIVATION_PARAMS {
            ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
            Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
                ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                    TargetProcessId: pid,
                    ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
                },
            },
        });
        let blob = BLOB { cbSize: size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32, pBlobData: (&raw mut *params).cast() };
        let inner = PROPVARIANT_0_0 { vt: VT_BLOB, Anonymous: PROPVARIANT_0_0_0 { blob }, ..Default::default() };
        // PROPVARIANT frees what it points to when dropped, and `params` is not Windows' to free.
        let variant = Box::new(ManuallyDrop::new(PROPVARIANT { Anonymous: PROPVARIANT_0 { Anonymous: ManuallyDrop::new(inner) } }));
        let (tx, rx) = channel();
        let ready: IActivateAudioInterfaceCompletionHandler = Ready(tx).into();
        let op = ActivateAudioInterfaceAsync(VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, &IAudioClient::IID, Some(&**variant), &ready)?;
        if rx.recv_timeout(Duration::from_secs(5)).is_err() {
            Box::leak(params);
            Box::leak(variant);
            bail!("Windows did not answer");
        }
        let (mut result, mut client) = (Default::default(), None::<IUnknown>);
        op.GetActivateResult(&mut result, &mut client)?;
        result.ok()?;
        let client: IAudioClient = client.context("Windows gave nothing")?.cast()?;
        let format = WAVEFORMATEX {
            wFormatTag: 3, // floating point
            nChannels: 2,
            nSamplesPerSec: WIRE_RATE,
            nAvgBytesPerSec: WIRE_RATE * 8,
            nBlockAlign: 8,
            wBitsPerSample: 32,
            cbSize: 0,
        };
        let flags = AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM;
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 2_000_000, 0, &format, None)?;
        Ok(client)
    }
}

/// Whether this Windows can do it. Tries once, on a process that plays nothing: this one. The
/// capture is never started.
pub fn works() -> bool {
    static WORKS: OnceLock<bool> = OnceLock::new();
    *WORKS.get_or_init(|| open(std::process::id()).is_ok())
}

/// One running copy.
struct Copy {
    pid: u32,
    client: IAudioClient,
    packets: IAudioCaptureClient,
    waiting: VecDeque<Pair>,
    started: bool,
}

// Windows allows these from any thread of the process.
unsafe impl Send for Copy {}

impl Copy {
    fn new(pid: u32) -> Result<Copy> {
        let client = open(pid)?;
        unsafe {
            let packets = client.GetService()?;
            client.Start()?;
            Ok(Copy { pid, client, packets, waiting: VecDeque::new(), started: false })
        }
    }

    /// Fetches what there is. Returns the number of glitches.
    fn fetch(&mut self) -> windows::core::Result<u64> {
        let mut glitches = 0;
        unsafe {
            while self.packets.GetNextPacketSize()? > 0 {
                let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0, 0);
                self.packets.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
                if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null() {
                    self.waiting.extend(std::iter::repeat_n([0.0; 2], frames as usize));
                } else {
                    self.waiting.extend(std::slice::from_raw_parts(data.cast::<Pair>(), frames as usize));
                }
                // The very first packet always has this mark.
                if flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32 != 0 && self.started {
                    glitches += 1;
                }
                self.started = true;
                self.packets.ReleaseBuffer(frames)?;
            }
        }
        Ok(glitches)
    }
}

impl Drop for Copy {
    fn drop(&mut self) {
        let _ = unsafe { self.client.Stop() };
    }
}

/// What all running copies of a program play, mixed.
pub struct Program {
    name: String,
    copies: Vec<Copy>,
    /// Copies that another thread is opening, because Windows may take seconds for that.
    opening: Vec<(u32, Receiver<Result<Copy>>)>,
    looked: Instant,
    /// Until when there is sound, or silence instead.
    done_ns: u64,
    pub glitches: u64,
}

impl Program {
    pub fn open(name: &str, now_ns: u64) -> Result<Program> {
        ensure!(works(), "this Windows cannot take the sound of one program");
        // The thread that uses what another one opened has to be known to Windows too.
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let mut p = Program { name: name.into(), copies: vec![], opening: vec![], looked: Instant::now(), done_ns: now_ns, glitches: 0 };
        p.look();
        Ok(p)
    }

    fn running(&self) -> Vec<u32> {
        copies(&self.name, &processes(), std::process::id())
    }

    fn look(&mut self) {
        self.looked = Instant::now();
        let running = self.running();
        self.copies.retain(|c| running.contains(&c.pid));
        self.opening.retain(|(pid, _)| running.contains(pid));
        for pid in running {
            if self.copies.iter().any(|c| c.pid == pid) || self.opening.iter().any(|(p, _)| *p == pid) {
                continue;
            }
            let (tx, rx) = channel();
            std::thread::spawn(move || tx.send(Copy::new(pid)));
            self.opening.push((pid, rx));
        }
    }

    /// Follows copies that start and stop. An error if there is one, and none can be heard.
    pub fn check(&mut self) -> Result<()> {
        if self.looked.elapsed() > LOOK {
            self.look();
        }
        let mut refused = None;
        for (pid, rx) in std::mem::take(&mut self.opening) {
            match rx.try_recv() {
                Ok(Ok(c)) => self.copies.push(c),
                Ok(Err(e)) => refused = Some((pid, e)),
                Err(_) => self.opening.push((pid, rx)),
            }
        }
        match refused {
            // It may have ended just now. And one that cannot be heard is tried again at the next look,
            // without taking the sound of the others away.
            Some((pid, e)) if self.copies.is_empty() && self.running().contains(&pid) => Err(e),
            _ => Ok(()),
        }
    }

    /// The next frame, or None if it is not there yet. The first copy sets the pace. Without any
    /// there is silence.
    pub fn next(&mut self, now_ns: u64) -> Option<Pair> {
        if self.copies.first().is_some_and(|c| c.waiting.is_empty()) {
            let mut first = true;
            self.copies.retain_mut(|c| {
                // After an error nothing comes any more: the program has ended, or Windows started its
                // sound again. If the program still runs, `look` opens it again.
                let Ok(glitches) = c.fetch() else { return false };
                self.glitches += glitches;
                let over = if first { 0 } else { c.waiting.len().saturating_sub(LONGEST) };
                first = false;
                c.waiting.drain(..over);
                true
            });
        }
        let mut mix: Option<Pair> = None;
        if self.copies.first().is_some_and(|c| !c.waiting.is_empty()) {
            for f in self.copies.iter_mut().filter_map(|c| c.waiting.pop_front()) {
                let [l, r] = mix.unwrap_or_default();
                mix = Some([l + f[0], r + f[1]]);
            }
            self.done_ns = now_ns;
        } else if silence_due(&mut self.done_ns, now_ns) {
            mix = Some([0.0; 2]);
        }
        mix
    }
}

/// Whether a sample of silence has to be made, when there is sound until `done_ns`.
fn silence_due(done_ns: &mut u64, now_ns: u64) -> bool {
    let until = now_ns.saturating_sub(PATIENCE_NS);
    if until.saturating_sub(*done_ns) > BACKLOG_NS {
        // This PC slept. There is no point in making up for the hours.
        *done_ns = until;
    }
    let due = *done_ns < until;
    *done_ns += if due { 1_000_000_000 / WIRE_RATE as u64 } else { 0 };
    due
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn after_a_night_of_sleep_silence_goes_on_from_now() {
        const S: u64 = 1_000_000_000;
        let mut done = 0;
        let mut made = |now| (0..200_000).take_while(|_| silence_due(&mut done, now)).count();
        assert_eq!(made(PATIENCE_NS), 0);
        assert_eq!(made(PATIENCE_NS + S / 100), 481);
        let night = 8 * 3600 * S;
        assert_eq!(made(night), 0);
        assert_eq!(made(night + S / 100), 481);
    }

    fn all(list: &[(u32, u32, &str)]) -> Vec<Process> {
        list.iter().map(|(pid, parent, file)| Process { pid: *pid, parent: *parent, file: file.to_string() }).collect()
    }

    #[test]
    fn a_family_of_processes_is_one_copy() {
        let p = all(&[(4, 0, "System"), (10, 4, "explorer"), (20, 10, "chrome"), (21, 20, "chrome"), (22, 20, "chrome"), (30, 10, "wsjtx"), (31, 10, "WSJTX"), (32, 30, "jt9")]);
        assert_eq!(copies("Google Chrome", &p, 99), [20]);
        assert_eq!(copies("WSJT-X", &p, 99), [30, 31]);
        // Also by file name, for a program that got its proper name in a later version.
        assert_eq!(copies("wsjtx", &p, 99), [30, 31]);
        assert_eq!(copies("Fldigi", &p, 99), Vec::<u32>::new());
    }

    /// The whole way with real sound: a program that plays into a real cable, a cord to a
    /// transmitter here and one to another PC, while the program closes and comes back. The other
    /// PC records all of it, for `tools/analyse_wav.py`.
    #[test]
    #[ignore = "plays into VB-CABLE; docs/for-developers.md says how to run it"]
    fn a_real_program_closes_and_comes_back() {
        use crate::app::board::{Board, State, Why};
        use crate::app::config::{Config, Dest, Source, SourceSettings, TestSettings, program_input};
        use shackpatch::link::Status;
        use std::process::{Child, Command, Stdio};
        use std::thread::sleep;

        let exe = std::env::var("SHACKPATCH_EXE").expect("SHACKPATCH_EXE is the program to play with");
        let dir = std::env::temp_dir().join(format!("shackpatch-real-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let as_program = |name: &str| {
            let p = dir.join(name).with_extension("exe");
            std::fs::copy(&exe, &p).unwrap();
            p
        };
        let (wsjtx, other, tones) = (as_program("wsjtx"), as_program("another"), as_program("tones"));
        let start = |p: &std::path::Path, a: &[&str]| {
            Command::new(p).args(a).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap()
        };
        let play = |p, port: u16, hz: u32| -> [Child; 2] {
            let (at, tone) = (format!("127.0.0.1:{port}"), format!("tone:{hz}"));
            let player = start(p, &["recv", "--listen", &at, "--sink", "CABLE Input"]);
            sleep(Duration::from_millis(500));
            [player, start(&tones, &["send", "--to", &at, "--source", &tone])]
        };
        let end = |p: [Child; 2]| p.into_iter().for_each(|mut c| {
            let _ = c.kill();
            let _ = c.wait();
        });

        let pc = |name: &str, port| {
            std::fs::create_dir_all(dir.join(name)).unwrap();
            let mut c = Config::default();
            (c.name, c.port) = (Some(name.into()), port);
            c.test = Some(TestSettings {
                silent_destination: true,
                code: Some("482913".into()),
                record_to: Some(dir.join(name)),
                ..TestSettings::default()
            });
            Board::start(dir.join(format!("{name}.json")), c, std::net::Ipv4Addr::LOCALHOST.into(), None)
        };
        let ((a, a_threads), (b, b_threads)) = (pc("a", 47180), pc("b", 47181));
        a.start_station("TEST").unwrap();
        a.add_pc().unwrap();
        *b.look_at.lock().unwrap() = Some(([127, 0, 0, 1], 47180).into());
        let until = |what: &str, yes: &dyn Fn() -> bool| {
            let from = Instant::now();
            while !yes() {
                assert!(from.elapsed() < Duration::from_secs(20), "waited too long: {what}");
                sleep(Duration::from_millis(50));
            }
            println!("{what}: after {:.1} s", from.elapsed().as_secs_f64());
        };
        until("b sees a", &|| b.link_view().found.iter().any(|f| f.adding));
        let found = b.link_view().found[0].clone();
        b.join(&found, "482913");
        let linked = |x: &Board| x.link_view().members.first().is_some_and(|m| m.status == Status::Linked);
        until("both linked", &|| linked(&a) && linked(&b));

        let sound = Source::Capture(program_input("WSJT-X"));
        let (to_b, a_id) = (Dest::Pc(a.link_view().members[0].id.clone()), b.link_view().members[0].id.clone());
        a.set_transmitter(&Dest::Silent, true);
        a.patch(sound.clone(), Dest::Silent).unwrap();
        a.patch(sound.clone(), to_b.clone()).unwrap();
        a.set_source(&sound, SourceSettings { gain_db: -10.0, ..SourceSettings::default() });
        b.patch(Source::Line(a_id, sound.label()), Dest::Silent).unwrap();
        let view = |x: &Board, to: &Dest| x.seen.lock().unwrap().patches.iter().find(|(p, _)| p.to == *to).map(|(_, v)| v.clone());
        let is = |x: &Board, to: &Dest, s: State| view(x, to).is_some_and(|v| v.state == s);
        let near = |db: f32, want: f32| (db - want).abs() < 1.0;
        let tell = |when: &str| {
            for (pc, x, to) in [("a", &a, &Dest::Silent), ("a", &a, &to_b), ("b", &b, &Dest::Silent)] {
                let v = view(x, to).unwrap();
                println!("  {when}, on {pc}: {:?}, in {:.1} dB, out {:.1} dB, {:?}", v.state, v.level_db, v.out_db, v.numbers);
            }
        };

        let noise = play(&other, 47190, 1900);
        until("waiting for the program", &|| is(&a, &to_b, State::Waiting(Why::ProgramClosed)));
        let p = play(&wsjtx, 47191, 700);
        until("it plays, and is heard on b", &|| is(&a, &to_b, State::Live) && view(&b, &Dest::Silent).is_some_and(|v| near(v.out_db, -16.0)));
        sleep(Duration::from_secs(3));
        tell("safe");
        assert!(view(&a, &Dest::Silent).unwrap().out_db <= -120.0);
        a.arm(&Dest::Silent);
        until("armed, on air", &|| view(&a, &Dest::Silent).is_some_and(|v| near(v.out_db, -16.0)));
        sleep(Duration::from_secs(4));
        tell("armed");
        let told = a.cables.lock().unwrap().clone();
        assert!(told.programs.iter().any(|t| t.name == "WSJT-X" && t.copies == 1 && t.plays_on.len() == 1), "{told:?}");
        assert!(told.programs.iter().all(|t| !is_us(&t.name)));

        end(p);
        until("closed", &|| is(&a, &to_b, State::Waiting(Why::ProgramClosed)));
        until("safe again by itself", &|| a.armed().is_empty());
        let p = play(&wsjtx, 47192, 700);
        until("back by itself, on b", &|| is(&a, &to_b, State::Live) && view(&b, &Dest::Silent).is_some_and(|v| near(v.out_db, -16.0)));
        sleep(Duration::from_secs(5));
        tell("back");
        assert!(view(&a, &Dest::Silent).unwrap().out_db <= -120.0 && a.armed().is_empty());
        // Twice at once: both are heard.
        let second = play(&wsjtx, 47193, 1300);
        until("the second copy is heard too", &|| a.cables.lock().unwrap().programs.iter().any(|t| t.copies == 2));
        sleep(Duration::from_secs(4));
        tell("two copies");
        end(second);
        sleep(Duration::from_secs(3));
        tell("one copy again");
        end(p);
        end(noise);
        a.shut_down(a_threads);
        b.shut_down(b_threads);
        println!("recorded in {}", dir.display());
    }

    /// Settings as 0.6.1 saved them, with a cord from the built-in browser of a program and one on the
    /// other PC from the line that it is. Nothing is plugged in again. Real processes, real sound.
    #[test]
    #[ignore = "plays into VB-CABLE; docs/for-developers.md says how to run it"]
    fn an_old_cord_from_a_built_in_browser_for_real() {
        use crate::app::board::{Board, State};
        use crate::app::config::{Config, Dest, Source, computer_name, program_input};
        use shackpatch::link::Status;
        use std::process::{Child, Command, Stdio};
        use std::thread::sleep;

        const CEF: &str = "CefSharp.BrowserSubprocess";
        let exe = std::env::var("SHACKPATCH_EXE").expect("SHACKPATCH_EXE is the program to play with");
        let dir = std::env::temp_dir().join(format!("shackpatch-real-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = |name: &str| dir.join(format!("{name}.exe"));
        let shell = std::env::var("ComSpec").unwrap();
        for (from, name) in [(&exe, CEF), (&exe, "tones"), (&shell, "WebReceiver"), (&shell, "OtherApp")] {
            std::fs::copy(from, path(name)).unwrap();
        }
        let quiet = |c: &mut Command| c.stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        // A program that starts the helper, which is the one that plays.
        let play = |program: &str, port: u16, hz: u32| -> [Child; 2] {
            let at = format!("127.0.0.1:{port}");
            let host = quiet(Command::new(path(program)).args(["/d", "/c"]).arg(path(CEF)).args(["recv", "--listen", &at, "--sink", "CABLE Input"]));
            sleep(Duration::from_millis(700));
            [host, quiet(Command::new(path("tones")).args(["send", "--to", &at, "--source", &format!("tone:{hz}")]))]
        };
        let end = |p: [Child; 2]| {
            for mut c in p {
                let _ = quiet(Command::new("taskkill").args(["/t", "/f", "/pid", &c.id().to_string()])).wait();
                let _ = c.wait();
            }
        };
        let id = |c: &str| format!("{}-{}", c.repeat(16), computer_name());
        let pc = |c: &str, port: u16, from: String, to: String| {
            std::fs::create_dir_all(dir.join(c)).unwrap();
            let record = serde_json::to_string(&dir.join(c)).unwrap();
            let text = format!(
                r#"{{"name":"{c}","id":"{}","pcs":{{}},"port":{port},"buffer_ms":40,"look":"windows","keep_running":true,"told_tray":false,"chosen":true,
                "boards":[{{"name":"Default","patches":[{{"from":{from},"to":{to}}}]}}],"board":0,"send_twice":true,"sources":{{}},
                "devices":{{"in:Sound from {CEF} (one program)":{{"color":2}}}},"updates":{{"check":true}},
                "test":{{"silent_destination":true,"code":"482913","record_to":{record}}}}}"#,
                c.repeat(16)
            );
            let file = dir.join(format!("{c}.json"));
            std::fs::write(&file, text).unwrap();
            let (config, note) = Config::load(&file, None, true);
            assert_eq!(note, None);
            Board::start(file, config, std::net::Ipv4Addr::LOCALHOST.into(), None)
        };
        let from_a = format!(r#"{{"kind":"capture","name":"Sound from {CEF} (one program)"}}"#);
        let from_b = format!(r#"{{"kind":"line","name":"Sound from {CEF}","pc":{}}}"#, serde_json::to_string(&id("a")).unwrap());
        let to_b = format!(r#"{{"kind":"peer","pc":{}}}"#, serde_json::to_string(&id("b")).unwrap());
        let (a, a_threads) = pc("a", 47180, from_a, to_b);
        let (b, b_threads) = pc("b", 47181, from_b, r#"{"kind":"silent"}"#.into());
        a.start_station("TEST").unwrap();
        a.add_pc().unwrap();
        *b.look_at.lock().unwrap() = Some(([127, 0, 0, 1], 47180).into());
        let until = |what: &str, yes: &dyn Fn() -> bool| {
            let from = Instant::now();
            while !yes() {
                assert!(from.elapsed() < Duration::from_secs(20), "waited too long: {what}");
                sleep(Duration::from_millis(50));
            }
            println!("{what}: after {:.1} s", from.elapsed().as_secs_f64());
        };
        until("b sees a", &|| b.link_view().found.iter().any(|f| f.adding));
        let found = b.link_view().found[0].clone();
        b.join(&found, "482913");
        until("both linked", &|| [&a, &b].iter().all(|x| x.link_view().members.first().is_some_and(|m| m.status == Status::Linked)));
        let level = |x: &Board| x.seen.lock().unwrap().patches.iter().find(|(p, _)| p.to == Dest::Silent).map(|(_, v)| (v.state.clone(), v.out_db));

        let first = play("WebReceiver", 47190, 700);
        until("the old cord carries sound to b", &|| level(&b).is_some_and(|(s, db)| s == State::Live && db > -20.0));
        // A new cord goes by the name of the program, and leaves out the browser of another one.
        let told = || a.cables.lock().unwrap().programs.clone();
        until("the program is on the list", &|| told().iter().any(|t| t.name == "WebReceiver"));
        a.patch(Source::Capture(program_input("WebReceiver")), Dest::Silent).unwrap();
        until("the new cord carries sound", &|| level(&a).is_some_and(|(s, db)| s == State::Live && db > -20.0));
        sleep(Duration::from_secs(3));
        let second = play("OtherApp", 47191, 1900);
        sleep(Duration::from_secs(5));
        println!("{:#?}", told());
        println!("{:?}", a.cables.lock().unwrap().record_sets);
        let old = told().into_iter().find(|t| t.name == CEF).unwrap();
        assert_eq!((old.copies, old.part_of), (1, vec!["OtherApp".to_string(), "WebReceiver".into()]));
        for (pc, x) in [("a", &a), ("b", &b)] {
            println!("{pc}: {:?}", level(x));
        }
        end(first);
        end(second);
        a.shut_down(a_threads);
        b.shut_down(b_threads);
        println!("recorded in {}", dir.display());
    }

    #[test]
    fn never_takes_the_sound_of_shackpatch() {
        let p = all(&[(10, 4, "explorer"), (20, 10, "wsjtx"), (30, 20, "shackpatch"), (40, 10, "wsjtx"), (50, 10, "ShackPatch")]);
        assert_eq!(copies("shackpatch", &p, 30), Vec::<u32>::new());
        // The first copy started ShackPatch, so its sound would include ShackPatch's.
        assert_eq!(copies("WSJT-X", &p, 30), [40]);
        assert_eq!(copies("explorer", &p, 30), Vec::<u32>::new());
    }
}
