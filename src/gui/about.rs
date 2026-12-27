//! About this program, other people's work in it, and newer versions.

use std::sync::OnceLock;

use eframe::egui::{Align, Label, Layout, RichText, ScrollArea, Ui, ViewportCommand, vec2};
use shackpatch::release::{self, PROJECT, Version};

use super::settings::note;
use super::theme::*;
use super::{Snapshot, Window};
use crate::app::board::State;
use crate::app::update::{ARMED, Looked, Stage};

/// Made by tools/notices.py.
const NOTICES: &str = include_str!("../../THIRD-PARTY-NOTICES.md");

/// The dedication: heading, text and site.
const FOR: [&str; 3] = [
    "For PA0BWL",
    "ShackPatch was made for Wil, PA0BWL, on the air since 1971 and still chasing weak signals. From his son, PA0BWL junior. 73",
    "pa0bwl.com",
];

/// The notices as plain lines, without the marks that make headings and links on GitHub.
fn notices() -> &'static Vec<(String, bool)> {
    static LINES: OnceLock<Vec<(String, bool)>> = OnceLock::new();
    LINES.get_or_init(|| {
        let mut out = vec![];
        for line in NOTICES.lines().filter(|l| !l.starts_with("<!--") && !l.starts_with("```")) {
            let heading = line.starts_with('#');
            let line = if heading { line.trim_start_matches(['#', ' ']) } else { line };
            out.push((line.trim_end().replace("**", "").replacen("    ", "  ", 1), heading));
        }
        out
    })
}

/// "linked, runs version 0.3.0" for a member that is on and runs something else than this PC.
pub fn other_version(theirs: Option<&str>) -> Option<String> {
    let own = Version::own();
    match theirs? {
        "" => Some(format!("runs an older version. This PC runs {own}.")),
        v if v == own.to_string() => None,
        v => Some(format!("runs version {v}. This PC runs {own}.")),
    }
}

impl Snapshot {
    /// Sound goes through one of the cords now.
    fn sounding(&self) -> bool {
        self.patches.values().any(|v| v.state == State::Live)
    }

    /// For tests.
    pub fn report_updates(&self) {
        let u = &self.update;
        println!(
            "   newer {:?}, stage {:?}, looked {:?}, just updated {}, later {}",
            self.newer.map(|v| v.to_string()),
            u.stage,
            u.looked,
            u.updated,
            u.later
        );
        for m in &self.link.members {
            println!("   member {:?} version {:?}: {:?}", m.name, m.version, other_version(m.version.as_deref()));
        }
    }
}

impl Window {
    pub fn about(&mut self, ui: &mut Ui) {
        ui.label(format!("ShackPatch {}", Version::own()));
        note(ui, &format!("Built {} from {}", env!("SHACKPATCH_DATE"), env!("SHACKPATCH_COMMIT")));
        ui.label("Made by maferick");
        ui.label("MIT licence");
        let r = ui.button("Project page on GitHub");
        self.mark("project page", r.rect);
        if r.on_hover_text(format!("Opens {PROJECT} in your browser.")).clicked() {
            self.open_outside(PROJECT);
        }
        let r = ui.button("Other people's work in this program");
        self.mark("notices", r.rect);
        if r.clicked() {
            self.notices_open = true;
        }

        let [heading, text, site] = FOR;
        ui.add_space(6.0);
        ui.separator();
        ui.add_space(2.0);
        let top = ui.label(RichText::new(heading).font(strong(15.0))).rect;
        ui.add(Label::new(text).wrap());
        let r = ui.button(site);
        self.mark("tribute", top.union(r.rect));
        self.mark("tribute page", r.rect);
        let page = format!("https://{site}");
        if r.on_hover_text(format!("Opens {page} in your browser.")).clicked() {
            self.open_outside(&page);
        }
    }

    /// Takes the place of the board.
    pub fn notices(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Other people's work in this program").font(strong(20.0)));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let r = ui.button("Close");
                self.mark("close notices", r.rect);
                if r.clicked() {
                    self.notices_open = false;
                }
            });
        });
        let lines = notices();
        ui.spacing_mut().item_spacing.y = 2.0;
        let list = ScrollArea::vertical().auto_shrink(false).show_rows(ui, 17.0, lines.len(), |ui, range| {
            for (text, heading) in &lines[range] {
                let text = RichText::new(text).font(if *heading { strong(15.0) } else { body(14.0) });
                let size = vec2(ui.available_width(), 17.0);
                ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
                    ui.set_min_size(size);
                    ui.add(Label::new(text).truncate());
                });
            }
        });
        self.mark("notices text", list.inner_rect);
    }

    /// The part of the settings about newer versions.
    pub fn update_settings(&mut self, ui: &mut Ui, s: &Snapshot) {
        let mut check = s.config.updates.check;
        let r = ticks(ui, |ui| ui.checkbox(&mut check, "Look for a new version once a day"));
        self.mark("check updates", r.rect);
        if r.changed() {
            self.board.change(|c| {
                c.updates.check = check;
                if !check {
                    c.updates.newest = None;
                }
            });
        }
        note(ui, "ShackPatch then asks GitHub for the newest version. It sends nothing about you or this PC. Nothing is installed until you click Update.");
        ui.horizontal(|ui| {
            let busy = s.update.looked == Some(Looked::Busy);
            let r = ui.add_enabled(!busy, eframe::egui::Button::new("Look now"));
            self.mark("look now", r.rect);
            if r.clicked() {
                self.board.updates.look();
            }
            let text = match s.update.looked {
                Some(Looked::Busy) => "Looking…".into(),
                Some(Looked::Newest) => "This is the newest version.".into(),
                Some(Looked::NoAnswer) => "GitHub cannot be reached now.".into(),
                None => s.newer.map_or(String::new(), |v| format!("Version {v} is out.")),
            };
            note(ui, &text);
        });
    }

    /// One line about a newer version, when there is something to say.
    pub fn update_line(&mut self, ui: &mut Ui, s: &Snapshot) {
        let others = if s.link.members.is_empty() { "" } else { " The other PCs need it too." };
        let own = Version::own();
        let v = s.newer.unwrap_or(own);
        let text = match &s.update.stage {
            Stage::Asking => format!("Getting version {v}…"),
            Stage::Getting(percent) => format!("Getting version {v}: {percent}%"),
            Stage::Checking => format!("Checking version {v}…"),
            Stage::Restarting => format!("Starting version {v}…"),
            Stage::Refused(why, _) => why.clone(),
            Stage::Idle if s.update.updated => format!("ShackPatch is now version {own}.{others}"),
            Stage::Idle if s.newer.is_none() || s.update.later => return,
            Stage::Idle if self.sure_update => format!("Sound stops for a few seconds while version {v} starts."),
            Stage::Idle => format!("Version {v} is out.{others}"),
        };
        super::notice(ui, |ui| {
            // Right to left, so the last button comes first.
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                match &s.update.stage {
                    Stage::Refused(_, page) => {
                        if self.update_button(ui, "Close") {
                            self.board.updates.state.lock().unwrap().stage = Stage::Idle;
                        }
                        if *page && self.update_button(ui, "Download page") {
                            self.open_outside(&s.newer.map_or(format!("{PROJECT}/releases"), release::page));
                        }
                    }
                    Stage::Idle if s.update.updated => {
                        if self.update_button(ui, "Close") {
                            self.board.updates.state.lock().unwrap().updated = false;
                        }
                    }
                    Stage::Idle if self.sure_update => {
                        if self.update_button(ui, "Not now") {
                            self.sure_update = false;
                        }
                        if self.update_button(ui, "Update now") {
                            self.update(s);
                        }
                    }
                    Stage::Idle => {
                        if self.update_button(ui, "Later") {
                            self.board.updates.state.lock().unwrap().later = true;
                        }
                        if self.update_button(ui, "Update") {
                            self.sure_update = s.sounding() && s.armed.is_empty();
                            if !self.sure_update {
                                self.update(s);
                            }
                        }
                        if self.update_button(ui, "See what is new") {
                            self.open_outside(&release::page(v));
                        }
                    }
                    _ => {}
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.add(Label::new(text).wrap());
                });
            });
        });
    }

    fn update_button(&mut self, ui: &mut Ui, name: &str) -> bool {
        let r = ui.button(name);
        self.mark(&format!("update:{}", name.to_lowercase()), r.rect);
        r.clicked()
    }

    fn update(&mut self, s: &Snapshot) {
        self.sure_update = false;
        if s.armed.is_empty() {
            self.board.updates.install();
        } else {
            self.board.updates.refuse(ARMED);
        }
    }

    /// Tells the board that the window works, and closes it when a new program is in place.
    pub fn follow_update(&self, ui: &Ui) {
        // The first frames may still be waiting for the graphics card.
        if self.frames == 5 {
            self.board.updates.is_up();
        } else if self.frames < 5 {
            ui.ctx().request_repaint();
        }
        if self.board.updates.closing.load(std::sync::atomic::Ordering::Relaxed) {
            ui.ctx().send_viewport_cmd(ViewportCommand::Close);
        }
    }
}

#[cfg(test)]
mod tests {
    use sha2::{Digest, Sha256};

    use super::*;

    #[test]
    fn members_with_another_version_are_named() {
        assert_eq!(other_version(None), None);
        assert_eq!(other_version(Some(env!("CARGO_PKG_VERSION"))), None);
        assert!(other_version(Some("9.0.0")).unwrap().starts_with("runs version 9.0.0."));
        assert!(other_version(Some("")).unwrap().starts_with("runs an older version."));
    }

    /// The notices are made from this very list of crates. tools/notices.py then checks the licence
    /// of each against the list of those that are fine.
    #[test]
    fn the_notices_are_up_to_date() {
        let lock = include_str!("../../Cargo.lock").replace('\r', "");
        let mut crates: Vec<String> = lock
            .split("[[package]]\n")
            .skip(1)
            .map(|p| {
                let field = |name: &str| p.lines().find_map(|l| l.strip_prefix(name)?.strip_suffix('"')).unwrap();
                format!("{} {}\n", field("name = \""), field("version = \""))
            })
            .filter(|c| !c.starts_with("shackpatch "))
            .collect();
        crates.sort();
        let sum: String = Sha256::digest(crates.concat()).iter().map(|b| format!("{b:02x}")).collect();
        assert!(NOTICES.contains(&format!("<!-- crates: {sum} -->")), "Cargo.lock has changed. Run: python tools/notices.py");
    }

    #[test]
    fn the_notices_read_as_plain_text() {
        let lines = notices();
        assert!(lines.iter().any(|(l, _)| l.contains("audio_thread_priority")));
        assert!(lines.iter().any(|(_, heading)| *heading));
        assert!(lines.iter().all(|(l, _)| !l.contains("**") && l.chars().count() < 160));
        let lower = NOTICES.to_lowercase();
        assert!(!lower.contains("\\users\\") && !lower.contains("/users/"));
    }
}
