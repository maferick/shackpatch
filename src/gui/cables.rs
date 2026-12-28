//! What the window says about virtual cables.

use eframe::egui::{Align, Label, Layout, RichText, Ui};

use shackpatch::control::Setting;

use super::details::small;
use super::rows::{Row, Side};
use super::rows::Tag;
use super::theme::*;
use super::{Snapshot, Window};
use crate::app::cables::{Cable, Problem, Talker, User};
use crate::app::config::{Dest, Source, split_name};

const GET_CABLE: &str = "https://vb-audio.com/Cable/";
const SOUND_SETTINGS: &str = "ms-settings:sound";

/// The list of programs on the board.
pub const PROGRAMS: &str = "Sound from programs, no cable needed";

/// Said where the programs would be.
pub const TOO_OLD: &str = "This Windows is too old for this. It takes Windows 11, or a late Windows 10.";

/// "A, B and C"
pub fn listed(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

fn names(users: &[User]) -> Vec<String> {
    let mut out: Vec<String> = users.iter().map(|u| u.name.clone()).collect();
    out.dedup();
    out
}

fn verb(names: &[String], one: &str, more: &str) -> String {
    format!("{} {}", listed(names), if names.len() == 1 { one } else { more })
}

/// "CABLE", "CABLE-A", "Line 1"
fn short_name(c: &Cable) -> String {
    let head = split_name(&c.play_name).0;
    head.strip_suffix(" Input").map_or(head.clone(), String::from)
}

fn who_listens(c: &Cable) -> Option<String> {
    (!c.listeners.is_empty()).then(|| verb(&names(&c.listeners), "is listening", "are listening"))
}

fn who_plays(c: &Cable) -> Option<String> {
    let active: Vec<User> = c.players.iter().filter(|u| u.active).cloned().collect();
    if !active.is_empty() {
        return Some(verb(&names(&active), "plays into it", "play into it"));
    }
    (!c.players.is_empty()).then(|| verb(&names(&c.players), "is quiet now", "are quiet now"))
}

/// Short, for a row.
const UNEQUAL: &str = "Its two sides are set differently";

/// A quiet word about a cable that is set the same on both sides, but not to this.
fn advice(c: &Cable) -> Option<&'static str> {
    let rates = (c.play_set?.rate, c.record_set?.rate);
    (rates.0 == rates.1 && rates.0 != 48_000).then_some("The WSJT-X guide recommends 48000 Hz.")
}

/// What Windows has both ends set to.
fn both_settings(c: &Cable) -> Option<String> {
    let end = |name: &str, s: Option<Setting>| Some(format!("{} {}", split_name(name).0, s?));
    let ends: Vec<String> = [end(&c.play_name, c.play_set), end(&c.record_name, c.record_set)].into_iter().flatten().collect();
    (!ends.is_empty()).then(|| format!("Windows setting: {}.", ends.join("; ")))
}

impl Snapshot {
    /// Puts the cable's news on the second line of a row. The main thing is which name to pick in
    /// the other program, until a program has done so.
    pub fn output_line(&self, row: &mut Row<Dest>) {
        let Some(c) = self.cables.leading_to(&row.what).filter(|_| row.present) else { return };
        if Dest::Playback(c.play[0].clone()) != row.what && !self.fed(&row.what) {
            row.subtitle = format!("Same cable as {}", split_name(&c.play_name).0);
            return;
        }
        let pick = split_name(&c.record_name).0;
        let problems = c.problems(self.config.patches());
        row.warn = problems.iter().any(|p| !matches!(p, Problem::Mixed(_)));
        row.subtitle = match problems.first() {
            Some(Problem::Loop) => "A loop: its own sound goes back in".into(),
            Some(Problem::BothEnds) => "Both ends are used here".into(),
            Some(Problem::Default) => "All Windows sounds go in here".into(),
            Some(Problem::Itself(n)) => format!("{n} hears itself"),
            Some(Problem::Double(n)) => format!("{n} arrives twice"),
            Some(Problem::Unequal(..)) => UNEQUAL.into(),
            Some(Problem::Mixed(s)) => format!("Mixes {} sounds", s.len()),
            None => match who_listens(c) {
                Some(who) => who,
                None if self.fed(&row.what) => format!("Nothing listens yet. Pick \"{pick}\" there"),
                None => format!("In your program, pick \"{pick}\""),
            },
        };
    }

    pub fn input_line(&self, row: &mut Row<Source>) {
        if !matches!(row.what, Source::Capture(_)) || !row.present {
            return;
        }
        let Some(c) = self.cables.out_of(&row.what) else { return };
        let pick = split_name(&c.play_name).0;
        let problems = c.problems(self.config.patches());
        let problem = problems.iter().find(|p| !matches!(p, Problem::Mixed(_)));
        row.warn = problem.is_some();
        row.subtitle = match problem {
            Some(Problem::Loop) => "A loop: its own sound goes back in".into(),
            Some(Problem::BothEnds) => "Both ends are used here".into(),
            Some(Problem::Itself(n)) => format!("{n} hears itself"),
            Some(Problem::Double(n)) => format!("{n} arrives twice"),
            Some(Problem::Unequal(..)) => UNEQUAL.into(),
            Some(_) => "All Windows sounds come out here".into(),
            None => match who_plays(c) {
                Some(who) => who,
                None if self.has_cord(&row.what) => format!("Nothing plays yet. Pick \"{pick}\" there"),
                None => format!("In your program, pick \"{pick}\""),
            },
        };
    }

    /// The program with this name, if it runs.
    pub fn talker(&self, name: &str) -> Option<&Talker> {
        self.cables.programs.iter().find(|t| t.name == name)
    }

    /// A transmitter that this program plays to by itself, so past the switch here.
    fn plays_to_air(&self, t: &Talker) -> Option<String> {
        let d = t.plays_on.iter().map(|d| Dest::Playback(d.clone())).find(|d| self.config.is_transmitter(d))?;
        Some(self.dest_name(&d))
    }

    /// The second line of a program that runs, and whether that is a warning.
    pub fn program_line(&self, t: &Talker) -> (String, bool) {
        let on: Vec<String> = t.plays_on.iter().map(|d| self.dest_name(&Dest::Playback(d.clone()))).collect();
        if let Some(radio) = self.plays_to_air(t) {
            (format!("Plays to {radio} by itself too"), true)
        } else if t.volume == 0 {
            ("Muted in the Windows volume mixer".into(), true)
        } else if !t.part_of.is_empty() {
            (format!("The sound of {}", listed(&t.part_of)), false)
        } else if t.copies > 1 {
            (format!("Runs {} times, heard together", t.copies), false)
        } else if on.is_empty() {
            ("Quiet now".into(), false)
        } else {
            (format!("Plays to {} now", listed(&on)), false)
        }
    }

    /// The heading of a folded list, with how many of them are cables.
    pub fn more_text<T>(side: &Side<T>, one: &str) -> String {
        let n = side.more.len();
        let cables = side.more.iter().filter(|r| r.tag == Some(Tag::Cable)).count();
        let text = if n == 1 { format!("1 more {one}") } else { format!("{n} more {one}s") };
        match cables {
            0 => text,
            _ if cables == n => format!("{text}, virtual cable{}", if n == 1 { "" } else { "s" }),
            1 => format!("{text}, 1 is a virtual cable"),
            c => format!("{text}, {c} are virtual cables"),
        }
    }

    /// What to use instead of a cable for the sound of a program.
    fn without_cable(&self, c: &Cable) -> String {
        format!("\"Sound from {}\"", c.players.first().map_or("<program>", |u| &u.name))
    }

    /// Where to find that. It leaves its list once it is pinned or has a cord.
    fn easier(&self, c: &Cable) -> String {
        let name = c.players.first().map(|u| &u.name);
        let on_board = self.inputs().shown.iter().any(|r| r.tag == Some(Tag::Program) && r.what.program() == name.map(|n| n.as_str()));
        let place = if on_board { "It is on the board already.".into() } else { format!("Look below the inputs, in \"{PROGRAMS}\".") };
        format!("Easier, and without a cable: {}. {place}", self.without_cable(c))
    }

    /// Whether what is plugged in here needs a cable at all.
    fn need(&self) -> String {
        let patches = self.config.patches();
        let into = self.cables.list.iter().filter(|c| patches.iter().any(|p| c.is_in(&p.to))).count();
        let out = self.cables.list.iter().find(|c| patches.iter().any(|p| c.is_out(&p.from)));
        let need = match into {
            0 if self.cables.no_program_sound && out.is_some() => "What is plugged in here needs a cable, to get sound out of a program.".into(),
            0 if out.is_some() => "What is plugged in here can do without a cable.".to_string(),
            0 => "Nothing that is plugged in here needs a cable. A program needs one only to listen to ShackPatch.".into(),
            1 => "What is plugged in here needs one cable, so that a program can listen.".into(),
            n => format!("What is plugged in here needs {n} cables, so that programs can listen."),
        };
        match out {
            Some(c) if !self.cables.no_program_sound => {
                format!("{need} For the sound of a program, use {} instead: that needs none.", self.without_cable(c))
            }
            _ => need,
        }
    }

    /// The whole story of a problem.
    pub fn explain(&self, c: &Cable, p: &Problem) -> String {
        let (into, out) = c.cords(self.config.patches());
        let sources = |s: &[Source]| listed(&s.iter().map(|s| self.short_title(s)).collect::<Vec<_>>());
        match p {
            Problem::Loop => "This is a loop: what comes out of the cable goes straight back into it. Pull that cord.".into(),
            Problem::BothEnds => {
                let from: Vec<Source> = into.iter().map(|p| p.from.clone()).collect();
                let to: Vec<String> = out.iter().map(|p| self.dest_name(&p.to)).collect();
                let instead = if self.cables.no_program_sound {
                    "Use one for each direction.".to_string()
                } else {
                    format!("For the sound of the program, use {} instead: that needs no cable.", self.without_cable(c))
                };
                format!(
                    "Both ends of this cable have a cord, so {} goes straight on to {}, and not only to your program. \
                     A cable carries sound one way. {instead}",
                    sources(&from),
                    listed(&to)
                )
            }
            Problem::Default => {
                let air = if let Some(t) = out.iter().find(|p| self.config.is_transmitter(&p.to)) {
                    format!(" They go on air when {} is armed.", self.dest_name(&t.to))
                } else {
                    let away = out.iter().filter(|p| matches!(p.to, Dest::Pc(_)));
                    match &away.map(|p| self.dest_name(&p.to)).collect::<Vec<_>>()[..] {
                        [] => String::new(),
                        pcs => format!(" They also go to {}, and on air if they reach a transmitter there.", listed(pcs)),
                    }
                };
                format!(
                    "Windows plays all its sounds into this cable, because it is the default playback device.{air} \
                     Choose your speakers in Windows instead."
                )
            }
            Problem::Itself(n) if into.iter().any(|p| p.from.program() == Some(n)) => {
                format!("The sound of {n} goes into the cable that {n} listens to, so it hears itself. Pull that cord.")
            }
            Problem::Itself(n) => format!(
                "{n} plays into the cable it listens to, so it hears itself. Pick another output in {n}, such as your speakers."
            ),
            Problem::Double(n) => format!(
                "{n} reaches the same place twice: through this cable and as \"Sound from {n}\". Pull one of the two cords."
            ),
            Problem::Unequal(play, record) => format!(
                "The two sides of this cable are set differently in Windows: {play} Hz where programs play, {record} Hz where \
                 programs listen. Set both the same in Windows sound settings: open \"{}\" and \"{}\" there, and look under \
                 Format or on the tab Advanced. The WSJT-X guide recommends 48000 Hz.",
                split_name(&c.play_name).0,
                split_name(&c.record_name).0
            ),
            Problem::Mixed(from) => {
                format!("{} go into this cable together. The program at the other end hears them mixed.", sources(from))
            }
        }
    }

    /// What a cable is used for, as "Radio to WSJT-X". None if it is free.
    fn purpose(&self, c: &Cable) -> Option<String> {
        if c.is_free(self.config.patches()) {
            return None;
        }
        let (into, out) = c.cords(self.config.patches());
        let mut from: Vec<String> = into.iter().map(|p| self.short_title(&p.from)).collect();
        let mut to: Vec<String> = out.iter().map(|p| self.dest_name(&p.to)).collect();
        from.extend(names(&c.players));
        to.extend(names(&c.listeners));
        let or_nothing = |l: Vec<String>| if l.is_empty() { "nothing yet".into() } else { listed(&l) };
        Some(format!("{} to {}", or_nothing(from), or_nothing(to)))
    }

    /// Which cable to take for something else, and whether there is none left.
    fn another(&self) -> (String, bool) {
        let list = &self.cables.list;
        let free: Vec<String> = list.iter().filter(|c| c.is_free(self.config.patches())).map(short_name).collect();
        if !free.is_empty() {
            return (format!("{}.", verb(&free, "is free", "are free")), false);
        }
        let used: Vec<String> =
            list.iter().filter_map(|c| Some(format!("{}: {}", short_name(c), self.purpose(c)?))).collect();
        let have = match list.len() {
            1 => "You have one cable, and it is in use".to_string(),
            n => format!("You have {n} cables, all in use"),
        };
        (format!("{have} ({}). You need one more only if two programs must hear different things.", used.join("; ")), true)
    }
}

impl Window {
    /// In a test it only says what it would open.
    pub fn open_outside(&mut self, what: &str) {
        if self.test {
            println!("would open {what}");
        } else if let Err(e) = crate::app::open(what) {
            self.say(&format!("Windows could not open {what}: {e}"));
        }
    }

    pub fn get_cable(&mut self, ui: &mut Ui) {
        let r = ui.button("Get a virtual cable");
        self.mark("get cable", r.rect);
        if r.on_hover_text(format!("Opens {GET_CABLE} in your browser.")).clicked() {
            self.open_outside(GET_CABLE);
        }
    }

    /// The one line on the board when there is none.
    pub fn no_cable(&mut self, mut ui: Ui) {
        self.get_cable(&mut ui);
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            let text = RichText::new("No virtual cable. A program needs one only to listen.").font(body(13.5));
            ui.add(Label::new(text.color(pal(ui.ctx()).muted)).truncate());
        });
    }

    fn sound_settings(&mut self, ui: &mut Ui) {
        let r = ui.button("Open Windows sound settings");
        self.mark("sound settings", r.rect);
        if r.clicked() {
            self.open_outside(SOUND_SETTINGS);
        }
    }

    fn problems(&mut self, ui: &mut Ui, s: &Snapshot, c: &Cable, advice: bool) {
        for p in c.problems(s.config.patches()) {
            let pal = pal(ui.ctx());
            let color = if matches!(p, Problem::Mixed(_)) { pal.ink } else { pal.warn_text };
            ui.add(Label::new(RichText::new(s.explain(c, &p)).color(color)).wrap());
            match p {
                Problem::Default | Problem::Unequal(..) => self.sound_settings(ui),
                Problem::BothEnds if !s.cables.no_program_sound => {}
                Problem::BothEnds | Problem::Mixed(_) if advice => {
                    let (text, none_left) = s.another();
                    small(ui, text);
                    if none_left {
                        self.get_cable(ui);
                    }
                }
                _ => {}
            }
        }
    }

    /// In the panel of a cable's row.
    pub fn cable_details(&mut self, ui: &mut Ui, s: &Snapshot, c: &Cable, playback: bool) {
        ui.separator();
        let (how, who) = if playback {
            let pick = &c.record_name;
            (
                format!("To use this in a program, pick \"{pick}\" as that program's microphone or input."),
                who_listens(c).unwrap_or("Nothing is listening to this cable yet".into()),
            )
        } else {
            let pick = &c.play_name;
            (
                format!("To get a program's sound here, pick \"{pick}\" as that program's speakers or output."),
                who_plays(c).unwrap_or("Nothing plays into this cable yet".into()),
            )
        };
        ui.add(Label::new(how).wrap());
        small(ui, format!("{who}."));
        if let Some(text) = both_settings(c) {
            small(ui, text);
        }
        if let Some(text) = advice(c) {
            small(ui, text);
        }
        if !playback && !s.cables.no_program_sound {
            small(ui, s.easier(c));
        }
        if c.mixer {
            small(ui, "VoiceMeeter's own settings decide what comes out of it.");
        }
        self.problems(ui, s, c, true);
    }

    /// In the panel of a program's row.
    pub fn program_details(&mut self, ui: &mut Ui, s: &Snapshot, name: &str) {
        ui.separator();
        let mut warn = |text: String| {
            let color = pal(ui.ctx()).warn_text;
            ui.add(Label::new(RichText::new(text).color(color)).wrap());
        };
        let t = s.talker(name);
        if s.cables.no_program_sound {
            warn(TOO_OLD.into());
        }
        if let Some(radio) = t.and_then(|t| s.plays_to_air(t)) {
            warn(format!("{name} plays to {radio} by itself, past the transmit switch here. Pick another output in {name}."));
        }
        match t.map(|t| t.volume) {
            Some(0) => warn(format!("{name} is muted in the Windows volume mixer, so nothing arrives here either.")),
            Some(v) if v < 100 => warn(format!("{name} is at {v} % in the Windows volume mixer. That makes it softer here too.")),
            _ => {}
        }
        if let Some(t) = t.filter(|t| t.copies > 1) {
            warn(format!("{name} runs {} times, and you hear them together. To keep them apart, give each its own virtual cable.", t.copies));
        }
        if t.is_none() {
            ui.add(Label::new(format!("{name} does not run now. Its sound arrives by itself when it does.")).wrap());
        }
        if let Some(t) = t.filter(|t| !t.part_of.is_empty()) {
            let new: Vec<String> = t.part_of.iter().map(|p| format!("\"Sound from {p}\"")).collect();
            ui.add(Label::new(format!(
                "This is the built-in browser of {}. Cords from it keep working. For a new cord, use {} instead.",
                listed(&t.part_of),
                new.join(" or ")
            )).wrap());
            return;
        }
        small(ui, format!(
            "This is what {name} plays, and nothing else. In {name}, pick an output you do not listen to, such as your \
             speakers with the sound off. Muting that output does not matter here."
        ));
    }

    /// "Cables on this PC" in the settings.
    pub fn cable_overview(&mut self, ui: &mut Ui, s: &Snapshot) {
        let list = &s.cables.list;
        if !s.cables.checked {
            small(ui, "Looking.");
            return;
        }
        if list.is_empty() {
            small(ui, "There is no virtual cable on this PC.");
            ui.add(Label::new(s.need()).wrap());
            self.get_cable(ui);
            return;
        }
        for c in list {
            let purpose = s.purpose(c);
            let text = purpose.as_ref().map_or("free".into(), |p| p.clone());
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(format!("{}:", short_name(c))).font(strong(15.0)));
                ui.label(text);
            });
            let end = |name: &str, s: Option<Setting>| split_name(name).0 + &s.map_or(String::new(), |s| format!(" at {} Hz", s.rate));
            small(ui, format!("In: {}. Out: {}.", end(&c.play_name, c.play_set), end(&c.record_name, c.record_set)));
            self.problems(ui, s, c, false);
            ui.add_space(4.0);
        }
        ui.add(Label::new(s.need()).wrap());
        if list.iter().all(|c| s.purpose(c).is_some()) {
            if s.cables.no_program_sound {
                small(ui, "On this Windows a program needs one cable to listen and another to talk.");
                self.get_cable(ui);
            } else {
                small(ui, "You need another one only if two programs here must hear different things.");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};
    use std::sync::Arc;

    use shackpatch::link::Status;
    use shackpatch::wire::Age;

    use super::*;
    use crate::app::board::{LinkView, PatchView, PcView, State, Why};
    use crate::app::cables::{Cables, End, pair};
    use crate::app::config::{Config, Patch, program_input};

    const LINE: &str = "Line (microHAM USB CODEC)";

    /// A PC with these cables ("A", "B") and these cords.
    fn pc(cables: &[&str], cords: Vec<(Source, Dest)>) -> Snapshot {
        let ends = |side: &str| -> Vec<End> {
            let name = |c: &&str| format!("CABLE-{c} {side} (VB-Audio Cable {c})");
            cables.iter().map(name).map(|n| End { name: n.clone(), windows: n, device: None }).collect()
        };
        let (play, record) = (ends("Input"), ends("Output"));
        let mut config = Config::default();
        config.boards[0].patches = cords.into_iter().map(|(from, to)| Patch { from, to }).collect();
        let names = |v: &[End]| v.iter().map(|e| e.name.clone()).collect::<Vec<_>>();
        Snapshot {
            config: config.into(),
            link: LinkView {
                station: None,
                members: vec![],
                absent: vec![],
                found: vec![],
                adding: None,
                joining: None,
            },
            cables: Cables { checked: true, list: pair(&play, &record), ..Cables::default() },
            captures: names(&record),
            playbacks: names(&play),
            patches: BTreeMap::new(),
            levels: BTreeMap::new(),
            mono: BTreeSet::new(),
            armed: BTreeSet::new(),
            drops: Default::default(),
            minutes_up: 0,
            firewall: None,
            problems: vec![],
            newer: None,
            update: Default::default(),
        }
    }

    fn input(c: &str) -> Dest {
        Dest::Playback(format!("CABLE-{c} Input (VB-Audio Cable {c})"))
    }

    fn line_of(s: &Snapshot, d: &Dest) -> (String, bool) {
        let side = s.outputs();
        let row = side.shown.into_iter().chain(side.more).find(|r| r.what == *d).unwrap();
        (row.subtitle, row.warn)
    }

    #[test]
    fn a_cable_row_names_what_to_pick_until_a_program_listens() {
        let mut s = pc(&["A"], vec![]);
        assert_eq!(line_of(&s, &input("A")), ("In your program, pick \"CABLE-A Output\"".into(), false));
        s = pc(&["A"], vec![(Source::Capture(LINE.into()), input("A"))]);
        assert_eq!(line_of(&s, &input("A")), ("Nothing listens yet. Pick \"CABLE-A Output\" there".into(), false));
    }

    #[test]
    fn a_program_that_only_keeps_both_ends_open_is_listening() {
        let mut s = pc(&["A"], vec![(Source::Capture(LINE.into()), input("A"))]);
        let router = |heard| User { name: "Router".into(), part: None, pid: 1, active: true, heard, volume: 100 };
        (s.cables.list[0].listeners, s.cables.list[0].players) = (vec![router(true)], vec![router(false)]);
        assert_eq!(line_of(&s, &input("A")), ("Router is listening".into(), false));
        s.cables.list[0].players = vec![router(true)];
        assert_eq!(line_of(&s, &input("A")), ("Router hears itself".into(), true));
    }

    #[test]
    fn says_that_the_sides_of_a_cable_differ_and_where_to_change_it() {
        let mut s = pc(&["A"], vec![]);
        let mut set = |play, record| {
            let set = |rate| Some(Setting { rate, bits: 16, channels: 2 });
            (s.cables.list[0].play_set, s.cables.list[0].record_set) = (set(play), set(record));
            let c = &s.cables.list[0];
            let story = c.problems(&[]).first().map(|p| s.explain(c, p));
            (line_of(&s, &input("A")), both_settings(c).unwrap(), story, advice(c))
        };
        // As it was at a real station.
        let (row, both, story, quiet) = set(44_100, 48_000);
        assert_eq!(quiet, None);
        assert_eq!(row, ("Its two sides are set differently".into(), true));
        assert_eq!(both, "Windows setting: CABLE-A Input 44100 Hz, 16 bit, 2 channels; CABLE-A Output 48000 Hz, 16 bit, 2 channels.");
        assert_eq!(
            story.unwrap(),
            "The two sides of this cable are set differently in Windows: 44100 Hz where programs play, 48000 Hz where programs \
             listen. Set both the same in Windows sound settings: open \"CABLE-A Input\" and \"CABLE-A Output\" there, and look \
             under Format or on the tab Advanced. The WSJT-X guide recommends 48000 Hz."
        );
        let fine = ("In your program, pick \"CABLE-A Output\"".to_string(), false);
        let (row, _, story, quiet) = set(44_100, 44_100);
        assert_eq!((row, story, quiet), (fine.clone(), None, Some("The WSJT-X guide recommends 48000 Hz.")));
        let (row, _, story, quiet) = set(48_000, 48_000);
        assert_eq!((row, story, quiet), (fine, None, None));
    }

    #[test]
    fn says_which_cable_is_free_or_that_one_more_is_needed() {
        let into = |c| (Source::Capture(LINE.into()), input(c));
        assert_eq!(pc(&["A", "B"], vec![into("A")]).another(), ("CABLE-B is free.".into(), false));
        let (text, none_left) = pc(&["A", "B"], vec![into("A"), into("B")]).another();
        assert!(none_left);
        assert_eq!(
            text,
            "You have 2 cables, all in use (CABLE-A: Line to nothing yet; CABLE-B: Line to nothing yet). You need one more only if two programs must hear different things."
        );
    }

    #[test]
    fn says_whether_a_cable_is_needed_and_marks_what_goes_through_one() {
        let out = || Source::Capture("CABLE-A Output (VB-Audio Cable A)".into());
        let wsjtx = || Source::Capture(program_input("WSJT-X"));
        let line = || Source::Capture(LINE.into());
        let radio = || Dest::Playback("Speakers (Radio)".into());
        assert!(pc(&["A"], vec![(wsjtx(), radio())]).need().starts_with("Nothing that is plugged in here needs a cable."));
        assert_eq!(pc(&["A"], vec![(line(), input("A")), (wsjtx(), radio())]).need(), "What is plugged in here needs one cable, so that a program can listen.");
        let mut s = pc(&["A"], vec![(out(), radio())]);
        assert!(s.need().contains("use \"Sound from <program>\" instead"));
        s.cables.no_program_sound = true;
        assert!(!s.need().contains("Sound from"));

        let s = pc(&["A"], vec![(out(), radio()), (wsjtx(), radio()), (line(), radio())]);
        let tags: Vec<_> = s.inputs().shown.into_iter().map(|r| (r.title, r.tag)).collect();
        assert!(tags.contains(&("CABLE-A Output".into(), Some(Tag::Cable))));
        assert!(tags.contains(&("Sound from WSJT-X".into(), Some(Tag::Program))));
        assert!(tags.contains(&("Line".into(), None)));
        // Also when the cable is not there, and folded away.
        let gone = pc(&[], vec![(out(), radio())]);
        assert_eq!(gone.inputs().shown[0].tag, Some(Tag::Cable));
        let mut s = pc(&["A", "B"], vec![]);
        Arc::make_mut(&mut s.config).chosen = true;
        assert_eq!(Snapshot::more_text(&s.inputs(), "input"), "2 more inputs, virtual cables");
    }

    #[test]
    fn says_where_the_program_is_by_the_name_on_screen() {
        let mut s = pc(&["A"], vec![]);
        assert!(s.easier(&s.cables.list[0]).ends_with("Look below the inputs, in \"Sound from programs, no cable needed\"."));
        s.cables.list[0].players.push(User { name: "WSJT-X".into(), part: None, pid: 1, active: true, heard: true, volume: 100 });
        Arc::make_mut(&mut s.config).devices.entry(Source::Capture(program_input("WSJT-X")).key()).or_default().pinned = true;
        Arc::make_mut(&mut s.config).chosen = true;
        assert_eq!(s.easier(&s.cables.list[0]), "Easier, and without a cable: \"Sound from WSJT-X\". It is on the board already.");
    }

    #[test]
    fn a_program_past_the_transmit_switch_gives_a_warning() {
        let radio = Dest::Playback("Speakers (Radio)".into());
        let mut s = pc(&[], vec![]);
        let mut t = Talker { name: "WSJT-X".into(), copies: 1, part_of: vec![], plays_on: vec!["Speakers (Radio)".into()], volume: 100 };
        assert_eq!(s.program_line(&t), ("Plays to Speakers now".into(), false));
        Arc::make_mut(&mut s.config).devices.entry(radio.key()).or_default().transmit = true;
        assert_eq!(s.program_line(&t), ("Plays to Speakers by itself too".into(), true));
        t.plays_on.clear();
        t.volume = 0;
        assert_eq!(s.program_line(&t), ("Muted in the Windows volume mixer".into(), true));
    }

    #[test]
    fn the_default_device_is_only_said_to_go_on_air_if_it_can() {
        let mut s = pc(&["A"], vec![]);
        let story = |s: &Snapshot| s.explain(&s.cables.list[0], &Problem::Default);
        assert!(!story(&s).contains("on air"));
        let tx = Dest::Playback("Speakers (Radio)".into());
        s = pc(&["A"], vec![(Source::Capture("CABLE-A Output (VB-Audio Cable A)".into()), tx.clone())]);
        Arc::make_mut(&mut s.config).devices.entry(tx.key()).or_default().transmit = true;
        assert!(story(&s).contains("They go on air when Speakers is armed."));
    }
    #[test]
    fn the_strip_says_which_pc_has_the_older_shackpatch() {
        let s = pc(&[], vec![]);
        let mut other = member("b", "RADIO-PC");
        other.status = Status::Looking;
        let mut says = |age| {
            other.age = age;
            s.line_text(&other).0
        };
        assert_eq!(says(Age::Newer), "RADIO-PC runs a newer ShackPatch than this PC");
        assert_eq!(says(Age::Older), "RADIO-PC runs an older ShackPatch than this PC");
        assert_eq!(says(Age::Same), "Looking for RADIO-PC…");
        other.status = Status::ShowsAnother;
        other.version = Some("0.2.0".into());
        assert_eq!(s.line_text(&other).0, "Update RADIO-PC: 0.2.0 links to one PC at a time");
    }

    fn member(id: &str, name: &str) -> PcView {
        PcView { id: id.into(), name: name.into(), status: Status::Linked, age: Age::Same, lines: vec![], version: None }
    }

    #[test]
    fn with_several_pcs_everything_says_which_one() {
        let voice = |pc: &str| Source::Line(pc.into(), "Voice".into());
        let out = Dest::Playback("Speakers".into());
        let mut s = pc(&[], vec![(voice("b"), out.clone()), (voice("c"), out), (Source::Tone, Dest::Pc("c".into()))]);
        s.link.members = vec![member("b", "RADIO-PC")];
        assert_eq!((s.several(), s.short_title(&voice("b"))), (false, "Voice".into()));
        s.link.members.push(PcView { status: Status::Looking, ..member("c", "LAPTOP") });
        assert_eq!([voice("b"), voice("c")].map(|v| s.short_title(&v)), ["Voice from RADIO-PC", "Voice from LAPTOP"]);
        assert_eq!(s.incoming(&s.link.members[1]).len(), 1);
        assert_eq!(s.outgoing(&s.link.members[0]).len(), 0);
        for (p, state) in s.config.patches().clone().into_iter().zip([State::Live, State::Waiting(Why::OtherPc), State::Waiting(Why::OtherPc)]) {
            s.patches.insert(p, PatchView { state, level_db: 0.0, out_db: 0.0, trouble: false, numbers: vec![] });
        }
        assert!(s.summary().0.contains("2 waiting for LAPTOP."), "{}", s.summary().0);
    }
}
