//! The small panels that open from a row or a cord, and the menu of boards.

use eframe::egui::{self, Align2, Id, Pos2, RectAlign, Rect, RichText, Sense, Stroke, TextEdit, Ui, vec2};
use egui_phosphor::regular as icon;

use super::rows::Mood;
use super::theme::*;
use super::{Snapshot, Window};
use crate::app::board::Board;
use crate::app::config::{COLORS, Channel, Dest, Patch, Source, split_name};

#[derive(Clone, PartialEq)]
pub enum Open {
    Input(Source),
    Output(Dest),
    /// And where it was clicked.
    Cord(Patch, Pos2),
}

/// What the name field in the board menu is for.
#[derive(Clone, Copy, PartialEq)]
pub enum Naming {
    New,
    Rename,
}

pub fn small(ui: &mut Ui, text: impl Into<String>) {
    let c = pal(ui.ctx()).muted;
    ui.add(egui::Label::new(RichText::new(text).font(body(13.0)).color(c)).wrap());
}

fn head(ui: &mut Ui, text: impl Into<String>) {
    ui.add(egui::Label::new(RichText::new(text).font(strong(15.0))).wrap());
}

impl Window {
    pub fn open_details(&mut self, s: &Snapshot, o: Open) {
        let alias = match &o {
            Open::Input(x) => s.config.device(&x.key()).alias,
            Open::Output(d) => s.config.device(&d.key()).alias,
            Open::Cord(..) => None,
        };
        self.alias = alias.unwrap_or_default();
        self.open = Some(o);
    }

    pub fn details(&mut self, ui: &mut Ui, s: &Snapshot, place: impl Fn(&Open) -> Option<Rect>) {
        let Some(open) = self.open.clone() else { return };
        // The row or cord may be gone.
        let gone = matches!(&open, Open::Cord(p, _) if !s.config.patches().contains(p));
        let Some(anchor) = place(&open).filter(|_| !gone) else {
            self.open = None;
            return;
        };
        let cable = match &open {
            Open::Input(Source::Loopback(_)) | Open::Cord(..) => false,
            Open::Input(x) => s.cables.out_of(x).is_some(),
            Open::Output(d) => s.cables.leading_to(d).is_some(),
        };
        // A cable has more to tell.
        let width = if cable { 330.0 } else { 270.0 };
        let mut stay = true;
        let popup = egui::Popup::new(Id::unique("details"), ui.ctx().clone(), anchor, ui.layer_id())
            .open_bool(&mut stay)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .align(RectAlign::BOTTOM_START)
            .align_alternatives(&[RectAlign::TOP_START, RectAlign::BOTTOM_END, RectAlign::TOP_END, RectAlign::RIGHT_START, RectAlign::LEFT_START])
            .gap(5.0)
            .width(width);
        popup.show(|ui| {
            ui.set_width(width);
            let height = ui.ctx().content_rect().height() - 40.0;
            egui::ScrollArea::vertical().max_height(height).show(ui, |ui| {
                egui::Frame::new().inner_margin(6.0).show(ui, |ui| match &open {
                    Open::Input(x) => self.input_details(ui, s, x),
                    Open::Output(d) => self.output_details(ui, s, d),
                    Open::Cord(p, _) => self.cord_details(ui, s, p),
                });
            });
        });
        if !stay {
            self.open = None;
        }
    }

    fn name_field(&mut self, ui: &mut Ui, key: &str, windows: &str, usual: &str) {
        ui.label("Your name for it");
        let edit = TextEdit::singleline(&mut self.alias).id(Id::unique("alias")).hint_text(usual).char_limit(40);
        let r = ui.add(edit.desired_width(f32::INFINITY));
        self.mark("alias", r.rect);
        if r.changed() {
            let name = self.alias.trim().to_string();
            self.board.device(key, |d| d.alias = (!name.is_empty()).then_some(name));
        }
        small(ui, format!("Windows calls it {windows}"));
    }

    fn pin_box(&mut self, ui: &mut Ui, s: &Snapshot, key: &str) {
        let mut pinned = s.config.device(key).pinned;
        let r = ticks(ui, |ui| ui.checkbox(&mut pinned, "Always show it on the board"));
        self.mark("pinned", r.rect);
        if r.changed() {
            self.board.device(key, |d| d.pinned = pinned);
        }
    }

    fn input_details(&mut self, ui: &mut Ui, s: &Snapshot, x: &Source) {
        let key = x.key();
        let windows = match x {
            Source::Capture(n) | Source::Left(n) | Source::Right(n) => n.clone(),
            _ => x.label(),
        };
        // What the row is called without a name of its own.
        let whole = split_name(&s.config.title(&Source::Capture(windows.clone()))).0;
        let usual = match x {
            Source::Left(_) => format!("{whole} left"),
            Source::Right(_) => format!("{whole} right"),
            _ => split_name(&windows).0,
        };
        self.name_field(ui, &key, &windows, &usual);
        if let Some(c) = s.cables.out_of(x).filter(|_| !matches!(x, Source::Loopback(_))) {
            self.cable_details(ui, s, c, false);
        }
        ui.separator();

        let mut set = s.config.settings_for(x);
        let before = set;
        ui.horizontal(|ui| {
            ui.label("Loudness");
            let r = ui.add(egui::Slider::new(&mut set.gain_db, -70.0..=20.0).suffix(" dB").step_by(1.0));
            self.mark("loudness", r.rect);
        });
        if matches!(x, Source::Capture(_) | Source::Loopback(_)) {
            ui.label("Channel");
            ticks(ui, |ui| ui.horizontal(|ui| {
                for (c, text) in [(Channel::Both, "Both, mixed"), (Channel::Left, "Left"), (Channel::Right, "Right")] {
                    let r = ui.radio_value(&mut set.channel, c, text);
                    self.mark(&format!("channel:{c:?}"), r.rect);
                }
            }));
        }
        if set != before {
            self.board.set_source(x, set);
        }
        if let Source::Capture(n) = x {
            let mono = s.mono.contains(n);
            let r = ui.add_enabled(!mono, egui::Button::new("Split into left and right"));
            self.mark("split", r.rect);
            if r.clicked() {
                self.board.set_split(n, true);
                self.open = None;
            }
            small(ui, if mono { "This input has only one channel." } else { "Two rows, each with its own jack. For a radio with a receiver on each side." });
        }
        if let Source::Left(n) | Source::Right(n) = x {
            let r = ui.button("Join left and right again");
            self.mark("join", r.rect);
            if r.clicked() {
                self.board.set_split(n, false);
                self.open = None;
            }
            small(ui, "Back to one row. Cords from the two rows are pulled.");
        }
        ui.separator();

        ui.label("Colour of its cords");
        ui.horizontal(|ui| {
            for i in 0..COLORS {
                let (rect, r) = ui.allocate_exact_size(vec2(26.0, 26.0), Sense::click());
                self.mark(&format!("color:{}", CORD_NAMES[i as usize]), rect);
                let c = pal(ui.ctx());
                ui.painter().circle_filled(rect.center(), 9.0, cord_color(Some(i)));
                if s.config.color(x) == Some(i) {
                    ui.painter().circle_stroke(rect.center(), 11.5, Stroke::new(2.0, c.ink));
                }
                if r.on_hover_text(CORD_NAMES[i as usize]).clicked() {
                    self.board.device(&key, |d| d.color = Some(i));
                }
            }
        });
        self.pin_box(ui, s, &key);
    }

    fn output_details(&mut self, ui: &mut Ui, s: &Snapshot, d: &Dest) {
        let windows = d.device_name();
        self.name_field(ui, &d.key(), &windows, &split_name(&windows).0);
        if let Some(c) = s.cables.leading_to(d) {
            self.cable_details(ui, s, c, true);
        }
        ui.separator();
        let mut on = s.config.is_transmitter(d);
        // Unticking would let the sound through at once.
        let fixed = on && s.fed(d);
        let r = ticks(ui, |ui| ui.add_enabled(!fixed, egui::Checkbox::new(&mut on, "This goes to the transmitter")));
        self.mark("transmitter", r.rect);
        if r.changed() {
            self.board.set_transmitter(d, on);
        }
        small(ui, if fixed {
            "Pull its cord before you change this."
        } else {
            "It then stays silent until you arm it, every time ShackPatch starts."
        });
        ui.separator();
        self.pin_box(ui, s, &d.key());
    }

    fn cord_details(&mut self, ui: &mut Ui, s: &Snapshot, p: &Patch) {
        let c = pal(ui.ctx());
        ui.horizontal(|ui| {
            let (dot, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
            ui.painter().circle_filled(dot.center(), 7.0, cord_color(s.color_of(&p.from)));
            head(ui, format!("{} to {}", s.short_title(&p.from), s.dest_name(&p.to)));
        });
        let h = s.health(p);
        let color = match h.mood {
            Mood::Good => c.good_text,
            Mood::Bad => c.warn_text,
            Mood::Idle => c.ink,
        };
        ui.add(egui::Label::new(RichText::new(h.text).color(color)).wrap());
        let numbers = s.patches.get(p).map(|v| v.numbers.clone()).unwrap_or_default();
        if !numbers.is_empty() {
            let r = egui::CollapsingHeader::new("The numbers").show(ui, |ui| {
                egui::Grid::new("numbers").num_columns(2).spacing(vec2(18.0, 3.0)).show(ui, |ui| {
                    for (name, value) in numbers {
                        ui.add(egui::Label::new(RichText::new(name).font(body(13.0)).color(c.muted)).extend());
                        ui.add(egui::Label::new(RichText::new(value).font(body(13.0))).extend());
                        ui.end_row();
                    }
                });
            });
            self.mark("numbers", r.header_response.rect);
        }
        let r = ui.button("Pull this cord");
        self.mark("pull", r.rect);
        if r.clicked() {
            let what = format!("Pulled {} to {}.", s.short_title(&p.from), s.dest_name(&p.to));
            self.board.pull(std::slice::from_ref(p), what);
            self.open = None;
        }
    }

    pub fn board_menu(&mut self, ui: &mut Ui, s: &Snapshot) {
        let current = &s.config.boards[s.config.board];
        let text = format!("Board: {}  {}", current.name, icon::CARET_DOWN);
        let r = ui.add(egui::Button::new(text).truncate());
        self.mark("boards", r.rect);
        let r = r.on_hover_text("A board is a set of cords. Switch to change them all at once.");
        if r.clicked() {
            self.naming = None;
        }
        egui::Popup::from_toggle_button_response(&r).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
            ui.set_width(250.0);
            egui::Frame::new().inner_margin(4.0).show(ui, |ui| {
                for (i, b) in s.config.boards.iter().enumerate() {
                    self.board_choice(ui, i, &b.name, b.patches.len(), i == s.config.board);
                }
                ui.separator();
                if let Some(n) = self.naming {
                    self.name_board(ui, n);
                    return;
                }
                ui.horizontal(|ui| {
                    for (text, name, n) in [("Save as new", "new board", Naming::New), ("Rename", "rename board", Naming::Rename)] {
                        let r = ui.button(text);
                        self.mark(name, r.rect);
                        if r.clicked() {
                            self.naming = Some(n);
                            self.board_name = if n == Naming::Rename { current.name.clone() } else { String::new() };
                        }
                    }
                    let r = ui.add_enabled(s.config.boards.len() > 1, egui::Button::new("Delete"));
                    self.mark("delete board", r.rect);
                    if r.clicked() {
                        self.board.delete_board();
                        ui.close();
                    }
                });
                small(ui, "Every change to the cords is kept on the board in use.");
            });
        });
    }

    fn board_choice(&mut self, ui: &mut Ui, i: usize, name: &str, cords: usize, current: bool) {
        let c = pal(ui.ctx());
        let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::click());
        self.mark(&format!("board:{name}"), rect);
        if r.hovered() || current {
            ui.painter().rect_filled(rect, 6.0, if current { c.panel } else { c.hover });
        }
        if current {
            ui.painter().text(rect.left_center() + vec2(8.0, 0.0), Align2::LEFT_CENTER, icon::CHECK, body(15.0), c.ink);
        }
        let mut job = egui::text::LayoutJob::simple_singleline(name.into(), if current { strong(15.0) } else { body(15.0) }, c.ink);
        job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width() - 100.0);
        let g = ui.painter().layout_job(job);
        ui.painter().galley(rect.left_center() + vec2(30.0, -g.size().y / 2.0), g, c.ink);
        let count = if cords == 1 { "1 cord".into() } else { format!("{cords} cords") };
        ui.painter().text(rect.right_center() - vec2(8.0, 0.0), Align2::RIGHT_CENTER, count, body(13.0), c.muted);
        if r.clicked() && !current {
            self.board.switch_board(i);
            self.held = None;
            self.open = None;
            ui.close();
        }
    }

    fn name_board(&mut self, ui: &mut Ui, n: Naming) {
        ui.label(if n == Naming::New { "Name of the new board" } else { "New name for this board" });
        let edit = TextEdit::singleline(&mut self.board_name).id(Id::unique("board name")).char_limit(30).hint_text("FT8");
        let r = ui.add(edit.desired_width(f32::INFINITY));
        self.mark("board name", r.rect);
        let entered = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        ui.horizontal(|ui| {
            let r = ui.button(if n == Naming::New { "Save" } else { "Rename" });
            self.mark("save board", r.rect);
            if r.clicked() || entered {
                let act = if n == Naming::New { Board::save_board_as } else { Board::rename_board };
                match act(&self.board, &self.board_name) {
                    Ok(()) => {
                        self.naming = None;
                        ui.close();
                    }
                    Err(e) => self.say(&e),
                }
            }
            if ui.button("Cancel").clicked() {
                self.naming = None;
            }
        });
        if n == Naming::New {
            small(ui, "It starts with the cords that are in now.");
        }
    }
}
