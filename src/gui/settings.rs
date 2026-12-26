//! The settings panel.

use std::net::ToSocketAddrs;

use eframe::egui::{self, RichText, TextEdit, Ui};
use shackpatch::link::Status;

use super::theme::*;
use super::rows::Mood;
use super::{Snapshot, Window, link_button};
use crate::app::autostart;
use crate::app::config::{DEFAULT_PORT, Look, computer_name};
use crate::app::firewall::Verdict;

/// Text being typed, applied when the user finishes a field.
#[derive(Default)]
pub struct Draft {
    name: String,
    port: String,
    address: String,
    autostart: bool,
    /// The settings were just opened and the fields need filling.
    loaded: bool,
}

fn title(ui: &mut Ui, text: &str) {
    ui.add_space(10.0);
    ui.label(RichText::new(text).font(strong(15.0)));
}

fn note(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).font(body(13.0)).color(pal(ui.ctx()).muted));
}

/// True when the user finished editing this field.
fn finished(ui: &Ui, r: &egui::Response) -> bool {
    r.lost_focus() && !ui.input(|i| i.key_pressed(egui::Key::Escape))
}

impl Window {
    pub fn open_settings(&mut self) {
        self.settings_open = !self.settings_open;
        self.draft.loaded = false;
    }

    pub fn settings(&mut self, ui: &mut Ui, s: &Snapshot) {
        if !self.draft.loaded {
            self.draft = Draft {
                name: s.config.display_name(),
                port: s.config.port.to_string(),
                address: String::new(),
                autostart: autostart::is_on(),
                loaded: true,
            };
        }
        ui.horizontal(|ui| {
            ui.label(RichText::new("Settings").font(strong(20.0)));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let r = ui.button("Close");
                self.mark("close settings", r.rect);
                if r.clicked() {
                    self.settings_open = false;
                }
            });
        });
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            title(ui, "This PC");
            let r = ui.add(TextEdit::singleline(&mut self.draft.name).char_limit(40).desired_width(f32::INFINITY));
            self.mark("name", r.rect);
            if finished(ui, &r) {
                let name = self.draft.name.clone();
                self.board.set_name(&name);
                if name.trim().is_empty() {
                    self.draft.name = computer_name();
                }
            }
            note(ui, "The other PC sees this name.");

            title(ui, "Look");
            let mut look = s.config.look;
            ticks(ui, |ui| ui.horizontal(|ui| {
                for (l, text) in [(Look::Windows, "Like Windows"), (Look::Light, "Light"), (Look::Dark, "Dark")] {
                    let r = ui.radio_value(&mut look, l, text);
                    self.mark(&format!("look:{l:?}"), r.rect);
                }
            }));
            if look != s.config.look {
                self.board.change(|c| c.look = look);
                set_look(ui.ctx(), look);
            }

            title(ui, "The other PC");
            self.other_pc(ui, s);

            title(ui, "Cables on this PC");
            self.cable_overview(ui, s);

            title(ui, "Windows Firewall");
            self.firewall(ui, s);

            title(ui, "Starting up");
            let r = ticks(ui, |ui| ui.checkbox(&mut self.draft.autostart, "Start with Windows"));
            self.mark("autostart", r.rect);
            if r.changed() {
                if let Err(e) = autostart::set(self.draft.autostart) {
                    self.say(&format!("Windows refused that: {e}"));
                }
                self.draft.autostart = autostart::is_on();
            }

            ui.add_space(14.0);
            let r = egui::CollapsingHeader::new(RichText::new("Advanced").font(strong(15.0)))
                .show(ui, |ui| self.advanced(ui, s));
            self.mark("advanced", r.header_response.rect);
        });
    }

    fn other_pc(&mut self, ui: &mut Ui, s: &Snapshot) {
        let chosen = s.link.peer.as_ref().and_then(|p| p.id.as_deref());
        if s.link.peer.is_some() {
            let (text, mood) = s.line_text();
            let text = if mood == Mood::Good { format!("Linked to {}", s.peer_name()) } else { text };
            let c = pal(ui.ctx());
            ui.colored_label(if mood == Mood::Good { c.good_text } else { c.warn_text }, text);
            ui.horizontal(|ui| {
                let r = ui.button("Unlink");
                self.mark("unlink", r.rect);
                if r.clicked() {
                    self.board.choose_peer(None);
                }
            });
        }
        let others: Vec<_> = s.link.found.iter().filter(|f| Some(f.id.as_str()) != chosen).collect();
        if others.is_empty() {
            if s.link.status != Status::Linked {
                note(ui, "Start ShackPatch on the other PC. It shows up here by itself when both are on the same network.");
            }
            return;
        }
        note(ui, "Found on your network:");
        for f in others {
            ui.horizontal(|ui| {
                let r = ui.button("Link");
                self.mark(&format!("link:{}", f.name), r.rect);
                r.clone().on_hover_text(f.addr.to_string());
                if r.clicked() {
                    link_button(&self.board, f);
                }
                ui.add(egui::Label::new(&f.name).truncate());
            });
        }
    }

    fn firewall(&mut self, ui: &mut Ui, s: &Snapshot) {
        match s.firewall {
            Some(Verdict::Allowed) => {
                ui.colored_label(pal(ui.ctx()).good_text, "The other PC is allowed to reach ShackPatch.");
            }
            Some(_) => {
                ui.colored_label(pal(ui.ctx()).warn_text, "Windows is keeping the other PC out.");
                self.allow_button(ui);
            }
            None => note(ui, "Not checked."),
        }
    }

    pub fn allow_button(&mut self, ui: &mut Ui) {
        let r = ui.button("Allow ShackPatch on this network");
        self.mark("allow", r.rect);
        let r = r.on_hover_text(
            "Windows asks for your permission. Only PCs on your own network get access, and only to ShackPatch.",
        );
        if r.clicked()
            && let Err(e) = self.board.ask_firewall()
        {
            self.say(&e.to_string());
        }
    }

    fn advanced(&mut self, ui: &mut Ui, s: &Snapshot) {
        ui.label("Buffer");
        let mut ms = s.config.buffer_ms;
        let shown = self.buffer_draft.get_or_insert(ms);
        let r = ui.add(egui::Slider::new(shown, 20..=300).suffix(" ms"));
        ms = *shown;
        // Restarting the sound for every step of a drag would stutter.
        if !r.dragged() {
            if ms != s.config.buffer_ms {
                self.board.change(|c| c.buffer_ms = ms);
            }
            self.buffer_draft = None;
        }
        self.mark("buffer", r.rect);
        note(ui, "Higher survives a worse network. Lower gives less delay.");

        ui.add_space(6.0);
        ui.label("Network port (the same number is best on both PCs)");
        let r = ui.add(TextEdit::singleline(&mut self.draft.port).desired_width(80.0));
        self.mark("port", r.rect);
        if finished(ui, &r) {
            match self.draft.port.trim().parse::<u16>() {
                Ok(p) if p >= 1024 => self.board.change(|c| c.port = p),
                _ => {
                    self.say("The port must be a number from 1024 to 65535.");
                    self.draft.port = s.config.port.to_string();
                }
            }
        }

        ui.add_space(6.0);
        ui.label("Address of the other PC, if it is not found by itself");
        ui.horizontal(|ui| {
            let edit = TextEdit::singleline(&mut self.draft.address).hint_text("192.168.1.20").desired_width(170.0);
            let r = ui.add(edit);
            self.mark("address", r.rect);
            let entered = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let r = ui.button("Use");
            self.mark("use address", r.rect);
            if r.clicked() || entered {
                self.use_address();
            }
        });
        note(ui, "Add a colon and the port if that PC uses a different one, like 192.168.1.20:47010.");
    }

    fn use_address(&mut self) {
        let text = self.draft.address.trim().to_string();
        let with_port = if text.contains(':') { text.clone() } else { format!("{text}:{DEFAULT_PORT}") };
        let found = with_port.to_socket_addrs().ok().and_then(|mut a| a.find(|a| a.is_ipv4()));
        match found {
            Some(a) if !text.is_empty() => {
                self.board.choose_address(a);
                self.draft.address.clear();
            }
            _ => self.say("That is not an address this PC can find."),
        }
    }
}
