//! Test hook: operates the window with real pointer events, and saves pictures of it.
//!
//! A script has one step per line:
//!
//! ```text
//! wait 2                     seconds
//! click src:Test tone        press and release on a named part; a wrong name lists them all
//! until src:Test tone        wait for it to appear, at most 90 seconds
//! drag jack:src:Test tone => dst:Send
//! hover cable:Test tone>Speakers
//! report after patching      print what the window shows
//! rightclick src:Test tone
//! type RADIO-PC              into the text field that has the focus, replacing its contents
//! key Escape
//! shot C:\pictures\one.png
//! size 1040 860             window size
//! scroll -400              turn the wheel where the pointer is; less than 0 goes down
//! minimize                 as with the button in the title bar; restore brings it back
//! x                        as with the X of the window: usually it goes to the clock
//! tray open                click on the icon by the clock. Or: tray safe, tray quit, tray log off
//! close                    ends the program
//! sleep 8                  as if this PC slept for so many hours and wakes up now
//! fault fail patching      lets a part of the program fail; or "hang", and "network"
//! ```
//!
//! `tray` sends this program the messages that Windows sends, without going through the taskbar.
//! For `until`: `icon:Alone`, `icon:Linked`, `icon:Look` and `icon:Armed` say which picture is there,
//! and `window:hidden` or `window:open` how the window is. The window that explains the icon has
//! `away:ok` and `away:quit`. In the settings: `keep running`.
//!
//! Named parts for boards: `boards` opens the menu. In it: `board:<name>`, `share board` (the tick for
//! the whole station), `new board`, `rename board`, `delete board`, and while naming `board name`,
//! `new for station` and `save board`. `using:<name>` is there while that board is in use.
//! On the board: `back to station`. In the settings: `send twice`.
//!
//! `programs` opens and closes the list of programs. A program in it is `src:Sound from WSJT-X`.
//!
//! At the end of the settings: `tribute` is the dedication, `tribute page` its link.
//!
//! After an update, or after it went wrong, the program goes on with `<script>.after.txt`.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use eframe::egui::{
    Color32, ColorImage, Context, Event, Key, Modifiers, MouseWheelSource, MouseWheelUnit, PointerButton, Pos2, RawInput, Rect, TouchPhase, ViewportCommand,
};

#[derive(Clone, Debug)]
enum Step {
    Wait(Duration),
    Until(String),
    Move(String),
    Button(PointerButton, bool),
    Key(Key, Modifiers),
    Text(String),
    Shot(PathBuf),
    Size(f32, f32),
    Scroll(f32),
    Report(String),
    Minimize(bool),
    X,
    Tray(String),
    Sleep(f64),
    Fault(String),
    Close,
}

#[derive(Default)]
pub struct Script {
    steps: VecDeque<Step>,
    /// Where each named part of the window is, as of the last frame.
    pub targets: HashMap<String, Rect>,
    /// Set when the window should print a report with this title.
    pub report: Option<String>,
    waiting_since: Option<Instant>,
    pointer: Pos2,
    path: PathBuf,
    /// The program should end now.
    pub ends: bool,
    /// Something to do with the icon by the clock.
    pub tray: Option<String>,
    /// Why the script stopped early.
    pub failed: Arc<Mutex<Option<String>>>,
}

pub fn log_file(script: &Path) -> PathBuf {
    script.with_extension("txt.log")
}

pub fn log(script: &Path, text: &str) {
    if let Err(e) = std::fs::write(log_file(script), format!("{text}\n")) {
        eprintln!("cannot write the script's log: {e}");
    }
}

fn press_and_release(steps: &mut VecDeque<Step>, target: &str, button: PointerButton) {
    // Moving first gives the window a frame to notice what is under the pointer.
    steps.push_back(Step::Move(target.into()));
    steps.push_back(Step::Move(target.into()));
    steps.push_back(Step::Button(button, true));
    steps.push_back(Step::Button(button, false));
    steps.push_back(Step::Wait(Duration::from_millis(100)));
}

impl Script {
    pub fn read(path: &Path) -> Result<Script> {
        let text = std::fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?;
        let mut s = Script { path: path.into(), ..Script::default() };
        for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
            let (verb, rest) = line.split_once(' ').unwrap_or((line, ""));
            match verb {
                "wait" => s.steps.push_back(Step::Wait(Duration::try_from_secs_f64(rest.parse()?)?)),
                "until" => s.steps.push_back(Step::Until(rest.into())),
                "click" => press_and_release(&mut s.steps, rest, PointerButton::Primary),
                "rightclick" => press_and_release(&mut s.steps, rest, PointerButton::Secondary),
                "drag" => {
                    let (from, to) = rest.split_once(" => ").context("drag needs \"from => to\"")?;
                    s.steps.extend([Step::Move(from.into()), Step::Move(from.into())]);
                    s.steps.push_back(Step::Button(PointerButton::Primary, true));
                    s.steps.extend([Step::Move(to.into()), Step::Move(to.into())]);
                    s.steps.push_back(Step::Button(PointerButton::Primary, false));
                    s.steps.push_back(Step::Wait(Duration::from_millis(100)));
                }
                "hover" => {
                    s.steps.push_back(Step::Move(rest.into()));
                    s.steps.push_back(Step::Wait(Duration::from_millis(700)));
                }
                "type" => {
                    s.steps.push_back(Step::Key(Key::A, Modifiers::COMMAND));
                    s.steps.push_back(Step::Text(rest.into()));
                }
                "key" => {
                    let key = Key::from_name(rest).with_context(|| format!("unknown key {rest}"))?;
                    s.steps.push_back(Step::Key(key, Modifiers::NONE));
                }
                "shot" => s.shot(rest.into()),
                "size" => {
                    let (w, h) = rest.split_once(' ').context("size needs two numbers")?;
                    s.steps.push_back(Step::Size(w.parse()?, h.parse()?));
                    s.steps.push_back(Step::Wait(Duration::from_millis(500)));
                }
                "scroll" => {
                    s.steps.push_back(Step::Scroll(rest.parse()?));
                    s.steps.push_back(Step::Wait(Duration::from_millis(500)));
                }
                "report" => s.steps.push_back(Step::Report(rest.into())),
                "minimize" => s.steps.push_back(Step::Minimize(true)),
                "restore" => s.steps.push_back(Step::Minimize(false)),
                "x" => s.steps.push_back(Step::X),
                "tray" => {
                    s.steps.push_back(Step::Tray(rest.into()));
                    s.steps.push_back(Step::Wait(Duration::from_millis(500)));
                }
                "sleep" => s.steps.push_back(Step::Sleep(rest.parse()?)),
                "fault" => s.steps.push_back(Step::Fault(rest.into())),
                "close" => s.steps.push_back(Step::Close),
                _ => bail!("unknown script step: {line}"),
            }
        }
        Ok(s)
    }

    pub fn picture_after(path: PathBuf, seconds: f64, then_close: bool) -> Result<Script> {
        let mut s = Script::default();
        s.steps.push_back(Step::Wait(Duration::try_from_secs_f64(seconds)?));
        s.shot(path);
        if then_close {
            s.steps.push_back(Step::Close);
        }
        Ok(s)
    }

    fn shot(&mut self, path: PathBuf) {
        self.steps.push_back(Step::Shot(path));
        self.steps.push_back(Step::Wait(Duration::from_millis(500)));
    }

    pub fn active(&self) -> bool {
        !self.steps.is_empty()
    }

    /// Ends the run: later steps would act on a window that is not as expected.
    fn fail(&mut self, ctx: &Context, why: String) {
        log(&self.path, &why);
        *self.failed.lock().unwrap() = Some(why);
        self.steps.clear();
        self.ends = true;
        ctx.request_repaint();
    }

    /// Runs at most one step per frame.
    pub fn feed(&mut self, ctx: &Context, input: &mut RawInput) {
        if !self.active() {
            return;
        }
        // While waiting, the window redraws as often as it does in normal use.
        if !matches!(self.steps.front(), Some(Step::Wait(d)) if *d >= Duration::from_secs(1)) {
            ctx.request_repaint_after(Duration::from_millis(15));
        }
        // The real mouse must not interfere.
        input.events.retain(|e| {
            !matches!(e, Event::PointerMoved(_) | Event::PointerGone | Event::PointerButton { .. } | Event::MouseMoved(_))
        });
        input.focused = true;
        match self.steps.front().cloned() {
            Some(Step::Wait(d)) if self.waiting_since.get_or_insert_with(Instant::now).elapsed() < d => return,
            Some(Step::Wait(_)) | None => {}
            Some(Step::Until(name)) if !self.targets.contains_key(&name) => {
                if self.waiting_since.get_or_insert_with(Instant::now).elapsed() < Duration::from_secs(90) {
                    return;
                }
                return self.fail(ctx, format!("\"{name}\" never appeared"));
            }
            Some(Step::Until(_)) => {}
            Some(Step::Move(name)) => match self.targets.get(&name) {
                Some(r) => {
                    if !ctx.content_rect().contains(r.center()) {
                        return self.fail(ctx, format!("\"{name}\" is outside the window"));
                    }
                    self.pointer = r.center();
                    input.events.push(Event::PointerMoved(self.pointer));
                }
                None => {
                    let mut known: Vec<_> = self.targets.keys().collect();
                    known.sort();
                    let why = format!("there is no \"{name}\" in the window. There is: {known:?}");
                    return self.fail(ctx, why);
                }
            },
            Some(Step::Button(button, pressed)) => {
                input.events.push(Event::PointerButton {
                    pos: self.pointer,
                    button,
                    pressed,
                    modifiers: Modifiers::NONE,
                });
            }
            Some(Step::Key(key, modifiers)) => {
                for pressed in [true, false] {
                    input.events.push(Event::Key { key, physical_key: None, pressed, repeat: false, modifiers });
                }
            }
            Some(Step::Text(t)) => input.events.push(Event::Text(t)),
            Some(Step::Shot(path)) => ctx.request_screenshot(move |image| {
                match save_png(&path, &image) {
                    Ok(()) => println!("saved {}", path.display()),
                    Err(e) => eprintln!("cannot save {}: {e:#}", path.display()),
                }
            }),
            Some(Step::Size(w, h)) => ctx.send_viewport_cmd(ViewportCommand::InnerSize([w, h].into())),
            Some(Step::Scroll(y)) => input.events.push(Event::MouseWheel {
                unit: MouseWheelUnit::Point,
                delta: eframe::egui::vec2(0.0, y),
                phase: TouchPhase::Move,
                source: MouseWheelSource::Wheel,
                modifiers: Modifiers::NONE,
            }),
            Some(Step::Report(title)) => self.report = Some(title),
            Some(Step::Minimize(down)) => ctx.send_viewport_cmd(ViewportCommand::Minimized(down)),
            Some(Step::X) => ctx.send_viewport_cmd(ViewportCommand::Close),
            Some(Step::Tray(what)) => self.tray = Some(what),
            Some(Step::Sleep(hours)) => crate::app::pretend_sleep(hours),
            Some(Step::Fault(what)) => crate::app::fault::ask(&what),
            Some(Step::Close) => self.ends = true,
        }
        self.waiting_since = None;
        self.steps.pop_front();
    }
}

fn save_png(path: &Path, image: &ColorImage) -> Result<()> {
    let file = std::io::BufWriter::new(std::fs::File::create(path)?);
    let mut png = png::Encoder::new(file, image.resolution()[0] as u32, image.resolution()[1] as u32);
    png.set_color(png::ColorType::Rgb);
    let rgb: Vec<u8> = image.pixels().iter().flat_map(|c: &Color32| [c.r(), c.g(), c.b()]).collect();
    png.write_header()?.write_image_data(&rgb)?;
    Ok(())
}
