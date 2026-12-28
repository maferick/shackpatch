//! The window.

mod about;
mod away;
mod cables;
mod details;
mod panel;
mod rows;
mod script;
mod settings;
mod station;
mod theme;

use std::collections::{BTreeMap, BTreeSet};
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use eframe::egui::{self, Align, Layout, RichText, Stroke, Ui};
use egui_phosphor::regular as icon;

use crate::app::board::{Board, Drops, LinkView, PatchView};
use crate::app::cables::Cables;
use crate::app::config::{Config, Dest, Patch, Source};
use crate::app::firewall::Verdict;
use crate::app::update::{self, newer};
use crate::app::tray::{self, Wish};
use crate::app::{autostart, cpu_seconds, fault, now_ns, single, stalls};
use shackpatch::release::{Feed, Version};
use details::{Naming, Open};
use panel::Held;
use rows::Mood;
use script::Script;
use settings::Draft;
use station::Doing;
use theme::*;

pub struct Options {
    pub config: Option<PathBuf>,
    /// Start as an icon by the clock.
    pub in_tray: bool,
    pub listen_on: Option<IpAddr>,
    pub test: bool,
    pub screenshot: Option<PathBuf>,
    pub screenshot_after_s: f64,
    pub exit_after_screenshot: bool,
    pub script: Option<PathBuf>,
    pub opengl: bool,
}

/// Everything one frame shows, copied so that drawing never holds a lock.
pub struct Snapshot {
    config: Arc<Config>,
    link: LinkView,
    cables: Cables,
    captures: Vec<String>,
    playbacks: Vec<String>,
    patches: BTreeMap<Patch, PatchView>,
    levels: BTreeMap<Source, f32>,
    mono: BTreeSet<String>,
    armed: BTreeSet<Dest>,
    drops: Drops,
    minutes_up: u64,
    firewall: Option<Verdict>,
    problems: Vec<String>,
    /// A newer version that is out.
    newer: Option<Version>,
    update: update::State,
}

/// Keeps the window from drawing itself more often than the eye needs. Without a graphics card a
/// frame costs so much processor time that the sound would suffer.
#[derive(Default)]
struct Pace {
    last_ns: AtomicU64,
    /// The user is working in this window.
    in_front: AtomicBool,
    hidden: AtomicBool,
}

impl Pace {
    fn drew(&self, in_front: bool) {
        self.last_ns.store(now_ns(), Relaxed);
        self.in_front.store(in_front, Relaxed);
    }

    /// Asks for a frame because something changed: at most ten a second, four behind other windows.
    fn redraw(&self, ctx: &egui::Context) {
        let pause = match () {
            _ if self.hidden() => 1_000_000_000,
            _ if self.in_front.load(Relaxed) => 100_000_000,
            _ => 250_000_000,
        };
        let wait = (self.last_ns.load(Relaxed) + pause).saturating_sub(now_ns());
        // Without any delay egui draws two frames.
        ctx.request_repaint_after(Duration::from_nanos(wait.max(1_000_000)));
    }

    /// Only the icon by the clock is there.
    fn hidden(&self) -> bool {
        self.hidden.load(Relaxed)
    }

    fn hide(&self, yes: bool) {
        self.hidden.store(yes, Relaxed);
    }
}

pub struct Window {
    board: Arc<Board>,
    script: Script,
    test: bool,
    /// Never takes the keyboard.
    quiet: bool,
    settings_open: bool,
    /// Says where the window goes.
    explaining: bool,
    /// The program is to end, whatever the window would do.
    quitting: bool,
    notices_open: bool,
    /// Asked to update, and has to say that the sound may stop.
    sure_update: bool,
    draft: Draft,
    buffer_draft: Option<u32>,
    held: Option<Held>,
    open: Option<Open>,
    /// Text in the name field of the open panel.
    alias: String,
    naming: Option<Naming>,
    board_name: String,
    /// The new board is for the whole station.
    for_station: bool,
    /// See `Board::switches_there`.
    switches: u64,
    doing: Doing,
    /// Lamps for every input while the user is choosing.
    listen: bool,
    more_inputs: bool,
    more_outputs: bool,
    sounds: bool,
    programs: bool,
    levels: BTreeMap<String, f32>,
    message: Option<(String, Instant)>,
    start_note: Option<String>,
    /// Shown until the user has read it.
    fell: Option<String>,
    /// The transmitters that the frame before this one showed as armed.
    saw_armed: BTreeSet<Dest>,
    frames: u64,
    /// Like `frames`, but also counts when there was nothing to draw.
    turns: u64,
    pace: Arc<Pace>,
    /// Frames, time and processor time at the last report.
    measured: (u64, Instant, f64),
}

impl Snapshot {
    fn take(board: &Board, start_note: &Option<String>) -> Snapshot {
        let config = board.config();
        let link = board.link_view();
        let armed = board.armed();
        let cables = board.cables.lock().unwrap().clone();
        let seen = board.seen.lock().unwrap();
        let problems = [start_note, &seen.port_error, &seen.save_error, &seen.key_error];
        let newer = newer(config.updates.newest.as_ref());
        Snapshot {
            config,
            link,
            cables,
            captures: seen.captures.clone(),
            playbacks: seen.playbacks.clone(),
            patches: seen.patches.clone(),
            levels: seen.levels.clone(),
            mono: seen.mono.clone(),
            armed,
            drops: seen.drops,
            minutes_up: now_ns() / 60_000_000_000,
            firewall: seen.firewall,
            problems: problems.into_iter().flatten().cloned().collect(),
            newer,
            update: board.updates.state.lock().unwrap().clone(),
        }
    }
}

/// A bar across the window.
fn notice<R>(ui: &mut Ui, show: impl FnOnce(&mut Ui) -> R) {
    let c = pal(ui.ctx());
    egui::Frame::new()
        .fill(c.notice)
        .stroke(Stroke::new(1.0, c.notice_edge))
        .corner_radius(6.0)
        .inner_margin(egui::Margin::symmetric(12, 6))
        .show(ui, |ui| ui.horizontal(show));
}

impl Window {
    /// Remembers where a named part of the window is, for test scripts.
    fn mark(&mut self, name: &str, rect: egui::Rect) {
        if self.script.active() {
            self.script.targets.insert(name.into(), rect);
        }
    }

    fn say(&mut self, text: &str) {
        self.message = Some((text.into(), Instant::now()));
    }

    fn header(&mut self, ui: &mut Ui, s: &Snapshot) {
        ui.horizontal_centered(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let text = format!("{}  Settings", icon::GEAR);
                let r = ui.add(egui::Button::new(text).selected(self.settings_open));
                self.mark("settings", r.rect);
                if r.clicked() {
                    self.open_settings();
                }
                self.board_menu(ui, s);
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.add(egui::Label::new(RichText::new(s.config.display_name()).font(strong(20.0))).truncate());
                });
            });
        });
    }

    /// Things that need the user's attention, each with the button that solves it.
    fn banners(&mut self, ui: &mut Ui, s: &Snapshot) {
        for p in &s.problems {
            notice(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.add(egui::Label::new(p).wrap())
            });
        }
        if let Some(text) = self.fell.clone() {
            notice(ui, |ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let r = ui.button("OK");
                    self.mark("fell:ok", r.rect);
                    if r.clicked() {
                        self.fell = None;
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(egui::Label::new(text).wrap());
                    });
                });
            });
        }
        if matches!(s.firewall, Some(Verdict::Blocked | Verdict::NotAllowed)) {
            notice(ui, |ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    self.allow_button(ui);
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(egui::Label::new("Windows Firewall is keeping other PCs out.").wrap());
                    });
                });
            });
        }
        self.station_board_line(ui, s);
        self.update_line(ui, s);
    }

    fn footer(&mut self, ui: &mut Ui, s: &Snapshot) {
        let c = pal(ui.ctx());
        // One after the other, and the last one a bit longer.
        let next = {
            let mut waiting = self.board.notices.lock().unwrap();
            let enough = Duration::from_millis(if waiting.is_empty() { 8000 } else { 2500 });
            self.message.take_if(|(_, at)| at.elapsed() > enough);
            (self.message.is_none() && !waiting.is_empty()).then(|| waiting.remove(0))
        };
        if let Some(n) = next {
            self.say(&n);
        }
        ui.horizontal_centered(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let text = RichText::new("Unplug everything").color(c.red_text);
                let button = egui::Button::new(text).stroke(Stroke::new(1.0, RED));
                let any = !s.config.patches().is_empty();
                let r = ui.add_enabled(any, button);
                self.mark("unplug everything", r.rect);
                if r.clicked() {
                    let all = s.config.patches().clone();
                    let n = all.len();
                    self.board.pull(&all, if n == 1 { "Pulled 1 cord.".into() } else { format!("Pulled {n} cords.") });
                    self.open = None;
                    self.held = None;
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| self.news(ui, s));
            });
        });
    }

    /// The left part of the footer: what just happened, what to do next, or how things are.
    fn news(&mut self, ui: &mut Ui, s: &Snapshot) {
        let c = pal(ui.ctx());
        let line = |ui: &mut Ui, text: &str, color| {
            ui.add(egui::Label::new(RichText::new(text).color(color)).truncate());
        };
        match &self.held {
            Some(Held::Source(x)) => {
                line(ui, &format!("Now click where {} should go. Esc puts the cord back.", s.short_title(x)), c.ink);
                return;
            }
            Some(Held::Dest(d)) => {
                line(ui, &format!("Now click what should go to {}. Esc puts the cord back.", s.dest_name(d)), c.ink);
                return;
            }
            None => {}
        }
        if let Some(what) = self.board.undo_offer() {
            ui.label(what);
            let r = ui.button(RichText::new("Undo").font(strong(15.0)));
            self.mark("undo", r.rect);
            if r.clicked() {
                self.board.undo();
            }
            if let Some((m, _)) = &self.message {
                ui.add(egui::Label::new(RichText::new(m).color(c.warn_text)).truncate());
            }
        } else if let Some((m, _)) = &self.message {
            ui.add(egui::Label::new(RichText::new(m).color(c.warn_text)).truncate());
        } else {
            let (text, mood) = s.summary();
            line(ui, &text, if mood == Mood::Bad { c.warn_text } else { c.ink });
        }
    }

    /// Prints what the window shows, for tests.
    fn report(&mut self, s: &Snapshot, title: &str) {
        println!("== {} {title}", s.config.display_name());
        println!("   board {:?}, the station uses {:?}", s.config.board_now().name, s.config.shared.current().map(|b| &b.name));
        for b in &s.config.boards {
            println!("   has {:?} {} with {} cords", b.name, if b.station.is_some() { "of the station" } else { "of its own" }, b.patches.len());
        }
        println!("   says {:?}, then {:?}", self.message.as_ref().map(|m| &m.0), self.board.notices.lock().unwrap());
        s.problems.iter().chain(&self.fell).for_each(|p| println!("   bar {p:?}"));
        s.report_station();
        s.report_updates();
        let net = &self.board.net;
        println!("   refused {} datagrams, lost {} on purpose", net.refused.load(Relaxed), net.lost.load(Relaxed));
        for pc in s.link.pcs() {
            println!("   line to {:?}: {}", pc.name, s.line_text(pc).0);
            for r in s.incoming(pc) {
                println!("   incoming {:?} from {:?} color {:?} present {}", r.title, pc.name, s.color_of(&r.what), r.present);
                if let Some(set) = s.setting_there(&r.what) {
                    println!("     set to {set} there");
                }
            }
        }
        let tag = |t: Option<rows::Tag>| t.map_or(String::new(), |t| format!(" [{t:?}]"));
        for r in s.inputs().shown {
            println!("   input {:?}{}: {}{}", r.title, tag(r.tag), r.subtitle, if r.warn { "  (!)" } else { "" });
        }
        for r in s.outputs().shown {
            println!("   output {:?}{}: {}{}", r.title, tag(r.tag), r.subtitle, if r.warn { "  (!)" } else { "" });
        }
        for r in s.programs() {
            println!("   program {:?}: {}{}", r.title, r.subtitle, if r.warn { "  (!)" } else { "" });
        }
        for c in &s.cables.list {
            println!("   cable {:?} -> {:?}, listeners {:?}, players {:?}", c.play, c.record, c.listeners, c.players);
            c.problems(s.config.patches()).iter().for_each(|p| println!("     {p:?}: {}", s.explain(c, p)));
        }
        for p in s.config.patches() {
            let v = s.patches.get(p);
            println!(
                "   cord {:?} -> {:?}: {:?} color {:?} in {:.0} dB out {:.0} dB",
                s.short_title(&p.from),
                s.dest_name(&p.to),
                s.health(p).text,
                s.color_of(&p.from),
                v.map_or(-120.0, |v| v.level_db),
                v.map_or(-120.0, |v| v.out_db),
            );
            let numbers = v.map_or(vec![], |v| v.numbers.iter().map(|(name, n)| format!("{name} {n}")).collect());
            println!("     {}", numbers.join(", "));
        }
        let lit: Vec<_> = s.levels.iter().map(|(k, l)| format!("{} {l:.0}", k.key())).collect();
        println!("   listening to: {}", lit.join(", "));
        let (frames, at, cpu) = std::mem::replace(&mut self.measured, (self.frames, Instant::now(), cpu_seconds()));
        let took = at.elapsed().as_secs_f64().max(0.001);
        println!(
            "   {took:.0} s since the last report: {:.1} frames/s, {:.2} processors, in front: {}",
            (self.frames - frames) as f64 / took,
            (cpu_seconds() - cpu) / took,
            self.pace.in_front.load(Relaxed)
        );
        stalls::report().iter().for_each(|l| println!("   {l}"));
        println!("   armed: {:?}, footer: {}", s.armed, s.summary().0);
        let shown = self.board.tray.shown.lock().unwrap().clone();
        println!(
            "   by the clock: {}, {:?}. Window hidden: {}",
            if self.board.tray.there() { "there" } else { "no icon" },
            shown.map(|i| (i.mark, i.tip)),
            self.pace.hidden()
        );
    }
}

impl eframe::App for Window {
    fn raw_input_hook(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
        self.script.feed(ctx, input);
        // The frame that follows marks what it draws.
        self.script.targets.clear();
        let icon = self.board.tray.shown.lock().unwrap().as_ref().map(|i| format!("icon:{:?}", i.mark));
        let window = if self.pace.hidden() { "window:hidden" } else { "window:open" };
        self.mark(window, egui::Rect::ZERO);
        icon.iter().for_each(|i| self.mark(i, egui::Rect::ZERO));
        if let Some(what) = self.script.tray.take()
            && !self.board.tray.pretend(&what)
        {
            eprintln!("the icon has no \"{what}\"");
        }
    }

    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        if fault::down() {
            return;
        }
        self.follow(ctx);
        self.follow_station(ctx);
        if let Some(title) = self.script.report.take() {
            let s = Snapshot::take(&self.board, &self.start_note);
            self.report(&s, &title);
        }
        // Changes ask for a frame of their own. This one is for messages that expire.
        ctx.request_repaint_after(Duration::from_secs(1));
    }

    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        self.frames += 1;
        if fault::down() {
            // Nothing else can be trusted now. This is there for a moment, or behind a message.
            ui.label("Something went wrong. ShackPatch is starting again.");
            return;
        }
        if self.pace.hidden() {
            self.pace.drew(false);
            return;
        }
        self.board.drew();
        let s = Snapshot::take(&self.board, &self.start_note);
        let pretend = s.config.test.as_ref().and_then(|t| t.in_front);
        self.pace.drew(pretend.unwrap_or_else(|| ui.input(|i| i.focused)));
        let c = pal(ui.ctx());
        let bar = |fill, x, y| egui::Frame::new().fill(fill).inner_margin(egui::Margin::symmetric(x, y));
        egui::Panel::top("header")
            .exact_size(52.0)
            .show_separator_line(false)
            .frame(bar(c.panel, 18, 8))
            .show(ui, |ui| self.header(ui, &s));
        egui::Panel::bottom("footer").exact_size(48.0).frame(bar(c.panel, 18, 6)).show(ui, |ui| self.footer(ui, &s));
        // Next to the board if there is room, otherwise in its place.
        let beside = ui.available_width() >= 1040.0;
        if self.settings_open && beside {
            egui::Panel::right("settings")
                .exact_size(340.0)
                .resizable(false)
                .frame(bar(c.panel, 18, 12))
                .show(ui, |ui| self.settings(ui, &s, true));
        }
        egui::CentralPanel::default().frame(bar(c.panel, 18, 4)).show(ui, |ui| {
            self.banners(ui, &s);
            if self.notices_open {
                self.board.watch.lock().unwrap().clear();
                self.notices(ui);
            } else if self.settings_open && !beside {
                self.board.watch.lock().unwrap().clear();
                self.settings(ui, &s, false);
            } else {
                self.panel(ui, &s);
            }
        });
        self.explain(ui.ctx());
        self.saw_armed = s.armed;
    }
}

pub fn run(o: Options) -> Result<()> {
    let path = match &o.config {
        Some(p) => std::path::absolute(p)?,
        None => Config::default_path()?,
    };
    let key = single::key(&path);
    fault::watch(o.test);
    let claim = if fault::fell() { single::claim_next(&key) } else { single::claim(&key, !o.in_tray) };
    let Some(claim) = claim? else {
        println!("ShackPatch is already running with these settings.");
        return Ok(());
    };
    let (config, start_note) = Config::load(&path, o.listen_on, o.test);
    let listen_on = o.listen_on.unwrap_or(config.listen_on);
    let feed = match &config.test {
        _ if !o.test => Some(Feed::GitHub),
        t => t.as_ref().and_then(|t| Feed::pretend(t.update_feed.as_ref()?)),
    };
    // After an update the same arguments come back, but a test goes on with another script.
    let after = |p: &PathBuf| if update::after_update() || fault::fell() { p.with_extension("after.txt") } else { p.clone() };
    let script = match (&o.script.as_ref().map(after), &o.screenshot) {
        (Some(p), _) => {
            let _ = std::fs::remove_file(script::log_file(p));
            Script::read(p).inspect_err(|e| script::log(p, &format!("{e:#}")))?
        }
        (None, Some(p)) => {
            Script::picture_after(std::path::absolute(p)?, o.screenshot_after_s, o.exit_after_screenshot)?
        }
        (None, None) => Script::default(),
    };
    let failed = script.failed.clone();
    let quiet = o.test || script.active();
    let title = format!("ShackPatch on {}", config.display_name());
    let look = config.look;
    crate::app::keep_pace();
    let (board, threads) = Board::start(path, config, listen_on, feed);
    let icon = tray::start(&board, &key);
    let end = |board: &Arc<Board>| {
        let b = board.clone();
        let _limit = fault::limit(Duration::from_secs(10), move || b.updates.closing.load(Relaxed));
        board.shut_down(threads);
        board.tray.end(icon);
        // The next program may use the settings now.
        drop(claim);
    };
    // After an update there is something to say, and also when the settings were damaged.
    if o.in_tray && !update::after_update() && !fault::fell() && start_note.is_none() {
        board.updates.is_up();
        if !o.test {
            autostart::renew();
        }
        // The window is made when somebody wants it.
        if board.tray.wait() == Wish::Quit {
            end(&board);
            return Ok(());
        }
    }

    let mut viewport = egui::ViewportBuilder::default();
    if quiet {
        // Out of the way of whoever is using the PC.
        viewport = viewport.with_position([0.0, 0.0]);
    }
    let options = eframe::NativeOptions {
        viewport: viewport
            .with_title(&title)
            .with_app_id("shackpatch")
            .with_icon(theme::icon())
            .with_inner_size([1040.0, 700.0])
            .with_min_inner_size([760.0, 460.0])
            // A scripted window must not take the keyboard away from the user.
            .with_active(!quiet),
        renderer: if o.opengl { eframe::Renderer::Glow } else { eframe::Renderer::Wgpu },
        centered: !quiet,
        ..Default::default()
    };
    let for_window = board.clone();
    let first = !board.config().chosen;
    let result = eframe::run_native(
        "shackpatch",
        options,
        Box::new(move |cc| {
            theme::apply(&cc.egui_ctx, look);
            let ctx = cc.egui_ctx.clone();
            let pace = Arc::new(Pace::default());
            let p = pace.clone();
            let for_icon = cc.egui_ctx.clone();
            let _ = for_window.tray.on_wish.set(Box::new(move || for_icon.request_repaint()));
            let _ = for_window.on_change.set(Box::new(move || p.redraw(&ctx)));
            Ok(Box::new(Window {
                board: for_window,
                script,
                test: o.test,
                quiet,
                settings_open: false,
                explaining: false,
                quitting: false,
                notices_open: false,
                sure_update: false,
                draft: Draft::default(),
                buffer_draft: None,
                held: None,
                open: None,
                alias: String::new(),
                naming: None,
                board_name: String::new(),
                for_station: false,
                switches: 0,
                doing: Doing::default(),
                listen: false,
                more_inputs: false,
                more_outputs: false,
                sounds: false,
                // Someone choosing for the first time should see that this exists.
                programs: first,
                levels: BTreeMap::new(),
                message: None,
                start_note,
                fell: fault::note(),
                saw_armed: BTreeSet::new(),
                frames: 0,
                turns: 0,
                pace,
                measured: (0, Instant::now(), 0.0),
            }))
        }),
    );
    end(&board);
    result.map_err(|e| anyhow!("cannot open the window: {e}"))?;
    if let Err(e) = update::hand_over(&board) {
        if o.test {
            return Err(e);
        }
        crate::app::show_error(&format!("{e:#}"));
    }
    match failed.lock().unwrap().take() {
        Some(why) => Err(anyhow!("script: {why}")),
        None => Ok(()),
    }
}
