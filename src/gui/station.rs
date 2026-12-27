//! Pairing in the window: starting a station, adding a PC to it, joining one with a code, and the
//! list of members in the settings.
//!
//! Every text field in the window has an id of its own. The ids that egui makes up depend on what
//! is drawn before the field, so that a notice that appears would take the typing away from it.

use eframe::egui::{self, Align, Id, Layout, Rect, RichText, TextEdit, Ui, UiBuilder};
use shackpatch::link::{Found, MAX_PCS, Status};
use shackpatch::pairing::{HostState, Refusal, TRIES};
use shackpatch::wire::Age;

use super::theme::*;
use super::{Snapshot, Window};

/// What the user is in the middle of.
#[derive(Default)]
pub struct Doing {
    /// The name being typed for a new station.
    pub starting: Option<String>,
    /// Asked to join, so show how, also when no PC is adding one yet.
    pub joining: bool,
    code: String,
    /// Which of several PCs that show a code.
    host: Option<String>,
    sure: Option<Sure>,
}

#[derive(Clone, Copy, PartialEq)]
enum Sure {
    NewKey,
    Leave,
}

/// The part of the strip that is about pairing. At most one shows at a time.
#[derive(Debug, PartialEq)]
pub enum Card {
    Nothing,
    Code,
    Join,
    Name,
    /// Settings of a version without pairing, with this other PC.
    Upgrade(String),
    NoStation,
    /// This member has made a new key, so it is not in this station any more.
    NewKey(String),
    /// Alone in a station.
    Alone,
    /// The only other PC, with this name, is there, but without our key.
    KeyLost(String),
}

impl Card {
    pub fn height(&self) -> f32 {
        match self {
            Card::Nothing => 0.0,
            Card::Upgrade(_) => 116.0,
            Card::Code | Card::Join => 106.0,
            _ => 90.0,
        }
    }
}

fn primary(text: &str) -> egui::Button<'_> {
    egui::Button::new(RichText::new(text).font(strong(15.0)).color(HOLE)).fill(RING.lerp_to_gamma(egui::Color32::WHITE, 0.35))
}

fn refusal(why: Refusal, host: &str) -> String {
    match why {
        Refusal::Wrong => "That is not the right code. Look again and retype it.".into(),
        Refusal::Dead => format!("Too many wrong codes. Click New code on {host} and type that one."),
        Refusal::Over => format!("That code no longer works. Click New code on {host} and type that one."),
        Refusal::NoAnswer => format!("{host} does not answer. Check that it still shows a code."),
        Refusal::Full => format!("The station of {host} has {MAX_PCS} PCs already, and that is the most it can have."),
    }
}

/// The same when no PC shows a code any more, so that there is nothing to retype.
fn no_longer(why: Refusal, host: &str) -> String {
    match why {
        Refusal::Wrong => format!("That code is no longer valid. Click Add a PC on {host} for a new one."),
        why => refusal(why, host),
    }
}

fn clock(left_ns: u64) -> String {
    let s = left_ns.div_ceil(1_000_000_000);
    format!("{}:{:02}", s / 60, s % 60)
}

impl Snapshot {
    /// PCs that show a code now.
    fn hosts(&self) -> Vec<&Found> {
        self.link.found.iter().filter(|f| f.adding && f.age == Age::Same).collect()
    }

    pub fn card(&self, doing: &Doing) -> Card {
        let l = &self.link;
        let alone = l.members.is_empty();
        let new_key_by = self.config.station.as_ref().and_then(|s| s.new_key_by.as_ref());
        let shows_code = |h: &&Found| alone || Some(&h.name) == new_key_by;
        if l.adding.is_some() {
            Card::Code
        } else if doing.joining || l.joining.is_some() {
            Card::Join
        } else if doing.starting.is_some() {
            Card::Name
        } else if self.hosts().iter().any(shows_code) {
            Card::Join
        } else if l.station.is_none() {
            self.config.unpaired.clone().map_or(Card::NoStation, Card::Upgrade)
        } else if let Some(name) = new_key_by {
            Card::NewKey(name.clone())
        } else {
            match &l.members[..] {
                [] => Card::Alone,
                [one] if one.status == Status::OtherKey => Card::KeyLost(one.name.clone()),
                _ => Card::Nothing,
            }
        }
    }

    /// PCs nearby that cannot link because of their version.
    pub fn misfits(&self) -> Vec<String> {
        let mut out: Vec<String> = self.link.found.iter().filter_map(|f| match f.age {
            Age::Same => None,
            Age::Older => Some(format!("{} runs an older ShackPatch that cannot link to this one. Install the new version there.", f.name)),
            Age::Newer => Some(format!("{} runs a newer ShackPatch. Install that version on this PC too.", f.name)),
        }).collect();
        out.dedup();
        out.truncate(3);
        out
    }

    fn member_text(&self, status: Status) -> &'static str {
        match status {
            Status::Linked | Status::ShowsAnother => "linked",
            Status::OtherKey => "on, but without the station key",
            Status::CannotHearUs => "cannot hear this PC",
            Status::Looking | Status::NotAMember => "not seen now",
        }
    }

    /// For tests.
    pub fn report_station(&self) {
        let l = &self.link;
        println!("   station {:?}, adding {:?}, joining {:?}", l.station, l.adding, l.joining);
        l.members.iter().for_each(|m| println!("   member {:?} {:?}", m.name, m.status));
        l.found.iter().for_each(|f| println!("   nearby {:?} at {} {:?} adding {}", f.name, f.addr, f.age, f.adding));
    }
}

impl Window {
    /// Draws the card on the strip.
    pub fn station_card(&mut self, ui: &mut Ui, s: &Snapshot, card: &Card, rect: Rect) {
        ui.scope_builder(UiBuilder::new().max_rect(rect), |ui| {
            colors(ui.visuals_mut(), &STRIP);
            ui.visuals_mut().override_text_color = Some(STRIP.ink);
            ui.spacing_mut().item_spacing.y = 6.0;
            match card {
                Card::Nothing => {}
                Card::Code => self.code_card(ui, s),
                Card::Join => self.join_card(ui, s),
                Card::Name => self.name_card(ui, s),
                Card::Upgrade(peer) => {
                    ui.label(RichText::new(format!("This PC and {peer} need to be paired once.")).font(strong(15.0)));
                    small(ui, "Only paired PCs can reach each other now, and nobody else on the network can listen in or send sound.");
                    small(ui, "Your boards, names and pins stay as they are. Start on one PC, then join on the other.");
                    self.two_ways(ui);
                }
                Card::NoStation => {
                    ui.label(RichText::new("This PC is not in a station yet.").font(strong(15.0)));
                    small(ui, "PCs in the same station link by themselves, and nobody else gets in. Start a station here, or join one from another PC.");
                    self.two_ways(ui);
                }
                Card::NewKey(name) => {
                    ui.label(RichText::new(format!("{name} has made a new station key.")).font(strong(15.0)));
                    small(ui, &format!("To link with it again, click Add a PC on {name} and type the code here."));
                    ui.horizontal(|ui| {
                        self.join_button(ui, true);
                        // While others still link with the old key, staying with them is a choice.
                        let stay = if s.link.members.is_empty() { "Not now" } else { "Stay with the others" };
                        let r = ui.button(stay);
                        self.mark("not now", r.rect);
                        if r.clicked() {
                            self.board.key_replaced_by(None);
                        }
                    });
                }
                Card::Alone => {
                    let station = s.link.station.as_deref().unwrap_or_default();
                    ui.label(RichText::new(format!("This PC is the only one in station {station}.")).font(strong(15.0)));
                    small(ui, "Add a PC shows a code to type on another PC. After that they link by themselves.");
                    self.add_or_join(ui);
                }
                Card::KeyLost(peer) => {
                    ui.label(RichText::new(format!("{peer} is on, but does not have the key of this station.")).font(strong(15.0)));
                    small(ui, &format!("Add it again here, or type a code that {peer} shows."));
                    self.add_or_join(ui);
                }
            }
        });
    }

    fn two_ways(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            let r = ui.add(primary("Start a station"));
            self.mark("start station", r.rect);
            if r.clicked() {
                self.doing.starting = Some(String::new());
            }
            self.join_button(ui, false);
        });
    }

    fn add_or_join(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            let r = ui.add(primary("Add a PC"));
            self.mark("add pc", r.rect);
            if r.clicked() {
                self.add_pc();
            }
            self.join_button(ui, false);
        });
    }

    /// False if there is no room.
    fn add_pc(&mut self) -> bool {
        let result = self.board.add_pc();
        if let Err(why) = &result {
            self.say(why);
        }
        result.is_ok()
    }

    fn join_button(&mut self, ui: &mut Ui, first: bool) {
        let text = "Join with a code";
        let r = if first { ui.add(primary(text)) } else { ui.button(text) };
        self.mark("join with code", r.rect);
        if r.clicked() {
            self.doing = Doing { joining: true, ..Doing::default() };
        }
    }

    fn name_card(&mut self, ui: &mut Ui, s: &Snapshot) {
        let Some(mut name) = self.doing.starting.take() else { return };
        ui.label(RichText::new("What is the name of the station?").font(strong(15.0)));
        small(ui, "Your call sign, for example. It only helps you to tell stations apart.");
        let mut keep = true;
        ui.horizontal(|ui| {
            let edit = TextEdit::singleline(&mut name).id(Id::unique("station name")).char_limit(40).hint_text(s.config.display_name()).desired_width(220.0);
            let r = ui.add(edit);
            self.mark("station name", r.rect);
            let entered = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let r = ui.add(primary("Start"));
            self.mark("start", r.rect);
            if r.clicked() || entered {
                keep = false;
                if let Err(e) = self.board.start_station(&name) {
                    self.say(&format!("{e:#}."));
                }
            }
            let r = ui.button("Back");
            self.mark("back", r.rect);
            keep &= !r.clicked();
        });
        self.doing.starting = keep.then_some(name);
    }

    fn code_card(&mut self, ui: &mut Ui, s: &Snapshot) {
        let Some((code, state)) = &s.link.adding else { return };
        let (head, text) = match state {
            HostState::Waiting { left_ns, tries_left } => {
                ui.horizontal(|ui| {
                    let (a, b) = code.split_at_checked(3).unwrap_or((code, ""));
                    let r = ui.label(RichText::new(format!("{a} {b}")).font(strong(52.0)).color(STRIP.ink));
                    self.mark("shown code", r.rect);
                    ui.add_space(18.0);
                    ui.vertical(|ui| {
                        ui.label(RichText::new("Type this code on the new PC.").font(strong(15.0)));
                        small(ui, "ShackPatch asks for it there by itself, or after a click on Join with a code.");
                        ui.horizontal(|ui| {
                            let r = ui.button("Stop");
                            self.mark("stop adding", r.rect);
                            if r.clicked() {
                                self.board.stop_adding();
                            }
                            let mut left = format!("Works for {} more.", clock(*left_ns));
                            if *tries_left < TRIES {
                                let tries = if *tries_left == 1 { "1 try".into() } else { format!("{tries_left} tries") };
                                left += &format!(" A wrong code was typed, {tries} left.");
                            }
                            ui.label(RichText::new(left).color(if *tries_left < TRIES { STRIP.warn_text } else { STRIP.muted }));
                        });
                    });
                });
                return;
            }
            HostState::Added(name) => (format!("{name} has joined the station."), "The code is used up. For another PC you get a new one."),
            HostState::Dead => ("The wrong code was typed three times, so this code is dead.".into(), "If that was not you, somebody else on your network tried to get in. Nobody did."),
            HostState::Expired => ("The code has run out.".into(), "A code works for two minutes."),
        };
        ui.label(RichText::new(head).font(strong(15.0)));
        small(ui, text);
        ui.horizontal(|ui| {
            if !matches!(state, HostState::Added(_)) {
                let r = ui.add(primary("New code"));
                self.mark("new code", r.rect);
                if r.clicked() {
                    self.add_pc();
                }
            }
            let r = ui.button("Close");
            self.mark("close code", r.rect);
            if r.clicked() {
                self.board.stop_adding();
            }
        });
    }

    fn join_card(&mut self, ui: &mut Ui, s: &Snapshot) {
        let hosts = s.hosts();
        // Of a PC with a new key that shows a code, that is the one.
        let host = hosts.iter().find(|h| Some(&h.id) == self.doing.host.as_ref()).or(hosts.first()).copied();
        let Some(host) = host else {
            ui.label(RichText::new("Join a station").font(strong(15.0)));
            let tried = s.link.joining.as_ref().and_then(|(name, why)| Some(no_longer((*why)?, name)));
            match tried {
                Some(text) => ui.label(RichText::new(text).color(STRIP.warn_text)),
                None => small(ui, "Go to a PC that is in the station and click Add a PC there. This PC notices by itself."),
            };
            self.stop_join_button(ui);
            return;
        };
        ui.horizontal(|ui| {
            let text = match hosts.len() {
                1 => format!("{} shows a code. Type it here.", host.name),
                _ => "Which PC shows the code you want to type?".into(),
            };
            ui.label(RichText::new(text).font(strong(15.0)));
            if hosts.len() > 1 {
                for h in hosts.iter().take(4) {
                    if ui.selectable_label(h.id == host.id, &h.name).clicked() {
                        self.doing.host = Some(h.id.clone());
                    }
                }
            }
        });
        let busy = matches!(s.link.joining, Some((_, None)));
        match &s.link.joining {
            Some((name, Some(why @ (Refusal::Wrong | Refusal::NoAnswer | Refusal::Full)))) => ui.label(RichText::new(refusal(*why, name)).color(STRIP.warn_text)),
            Some((_, None)) => small(ui, "Checking the code…"),
            _ if s.link.station.is_some() => small(ui, "This PC then leaves the station it is in now."),
            _ => small(ui, "You need to do this only once."),
        };
        ui.horizontal(|ui| {
            let edit = TextEdit::singleline(&mut self.doing.code)
                .id(Id::unique("code"))
                .char_limit(12)
                .font(strong(24.0))
                .hint_text(RichText::new("000 000").font(strong(24.0)).color(STRIP.off))
                .desired_width(110.0);
            let r = ui.add(edit);
            self.mark("code", r.rect);
            let entered = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let ready = self.doing.code.chars().filter(char::is_ascii_digit).count() == 6 && !busy;
            let r = ui.add_enabled(ready, primary("Join").min_size(egui::vec2(64.0, 34.0)));
            self.mark("join", r.rect);
            if ready && (r.clicked() || entered) {
                self.board.join(host, &self.doing.code);
                // From here on the board knows that we are joining.
                self.doing = Doing { host: self.doing.host.take(), ..Doing::default() };
            }
            self.stop_join_button(ui);
        });
    }

    fn stop_join_button(&mut self, ui: &mut Ui) {
        if self.doing.joining || self.board.joining() {
            let r = ui.button("Back");
            self.mark("back", r.rect);
            if r.clicked() {
                self.doing = Doing::default();
                self.board.stop_joining();
            }
        }
    }

    /// The part of the settings about the station.
    pub fn station_settings(&mut self, ui: &mut Ui, s: &Snapshot, beside: bool) {
        // The cards are on the board, so go there if the settings cover it.
        let before = s.card(&self.doing);
        let Some(station) = &s.link.station else {
            super::settings::note(ui, "This PC is not in a station.");
            self.two_ways(ui);
            self.after_station_click(s, before, beside);
            return;
        };
        let count = s.link.members.len() + 1;
        let pcs = if count == 1 { "1 PC".into() } else { format!("{count} PCs") };
        ui.label(format!("Station {station}, {pcs} of at most {MAX_PCS}"));
        ui.horizontal(|ui| {
            ui.label(format!("{} (this PC)", s.config.display_name()));
        });
        for m in &s.link.members {
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if matches!(m.status, Status::Looking | Status::OtherKey) {
                        let r = ui.button("Forget");
                        self.mark(&format!("forget:{}", m.name), r.rect);
                        if r.on_hover_text("Takes a PC that is gone for good off this list. It does not shut it out: that takes a new station key.").clicked() {
                            self.board.forget(&m.id);
                        }
                    }
                    ui.label(RichText::new(s.member_text(m.status)).font(body(13.0)).color(pal(ui.ctx()).muted));
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(egui::Label::new(&m.name).truncate());
                    });
                });
            });
        }
        for m in &s.link.members {
            if let Some(text) = super::about::other_version(m.version.as_deref()) {
                super::settings::note(ui, &format!("{} {text}", m.name));
            }
        }
        let r = ui.button("Add a PC");
        self.mark("settings add pc", r.rect);
        if r.clicked() && self.add_pc() {
            self.settings_open &= beside;
        }
        ui.add_space(4.0);
        self.careful(ui, Sure::NewKey, "New station key", "Use this to remove a PC, or when one is lost or stolen. Every other PC is shut out until you add it again with a code.");
        self.careful(ui, Sure::Leave, "Leave this station", "This PC forgets the station. The others go on without it, and it needs a new code to come back.");
        self.after_station_click(s, before, beside);
    }

    fn after_station_click(&mut self, s: &Snapshot, before: Card, beside: bool) {
        if s.card(&self.doing) != before {
            self.settings_open &= beside;
        }
    }

    /// A button that asks once more before it does something that takes work to undo.
    fn careful(&mut self, ui: &mut Ui, what: Sure, name: &str, text: &str) {
        if self.doing.sure != Some(what) {
            let r = ui.button(name);
            self.mark(&name.to_lowercase(), r.rect);
            if r.clicked() {
                self.doing.sure = Some(what);
            }
            super::settings::note(ui, text);
            return;
        }
        ui.label(RichText::new(format!("{name}?")).font(strong(15.0)));
        super::settings::note(ui, text);
        ui.horizontal(|ui| {
            let r = ui.button(if what == Sure::NewKey { "Yes, make a new key" } else { "Yes, leave" });
            self.mark("yes", r.rect);
            if r.clicked() {
                self.doing.sure = None;
                match what {
                    Sure::Leave => self.board.leave_station(),
                    Sure::NewKey => {
                        if let Err(e) = self.board.new_station_key() {
                            self.say(&format!("{e:#}."));
                        }
                    }
                }
            }
            let r = ui.button("No");
            self.mark("no", r.rect);
            if r.clicked() {
                self.doing.sure = None;
            }
        });
    }
}

fn small(ui: &mut Ui, text: &str) -> egui::Response {
    ui.label(RichText::new(text).font(body(14.0)).color(STRIP.muted))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn there_is_nothing_to_retype_when_no_code_is_shown() {
        assert!(refusal(Refusal::Wrong, "RADIO-PC").contains("retype"));
        assert_eq!(no_longer(Refusal::Wrong, "RADIO-PC"), "That code is no longer valid. Click Add a PC on RADIO-PC for a new one.");
        assert_eq!(no_longer(Refusal::Dead, "RADIO-PC"), refusal(Refusal::Dead, "RADIO-PC"));
    }
}
