//! The settings panel.

use std::net::ToSocketAddrs;

use eframe::egui::{self, Id, RichText, TextEdit, Ui};

use super::theme::*;
use super::{Snapshot, Window};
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

pub fn note(ui: &mut Ui, text: &str) {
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

    /// `beside`: the board shows next to it.
    pub fn settings(&mut self, ui: &mut Ui, s: &Snapshot, beside: bool) {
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
            let r = ui.add(TextEdit::singleline(&mut self.draft.name).id(Id::unique("name")).char_limit(40).desired_width(f32::INFINITY));
            self.mark("name", r.rect);
            if finished(ui, &r) {
                let name = self.draft.name.clone();
                self.board.set_name(&name);
                if name.trim().is_empty() {
                    self.draft.name = computer_name();
                }
            }
            note(ui, "The other PCs see this name.");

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

            title(ui, "Station");
            self.station_settings(ui, s, beside);
            for text in s.misfits() {
                note(ui, &text);
            }

            title(ui, "Sound to the other PCs");
            let mut twice = s.config.send_twice;
            let r = ticks(ui, |ui| ui.checkbox(&mut twice, "Send everything twice"));
            self.mark("send twice", r.rect);
            if r.changed() {
                self.board.change(|c| c.send_twice = twice);
            }
            note(ui, "If some of the sound gets lost on the way, the second copy fills the gap. This helps on a poor network, such as Wi-Fi. When both copies get lost you still hear a gap, and it does not help a PC that is too busy.");
            note(ui, "It doubles the network traffic: about 1.6 megabit per second for each line, instead of 0.8. Lines that arrive here are up to the PC that sends them.");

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
            note(ui, "It starts by the clock, without this window.");
            self.closing_settings(ui, s.config.keep_running);

            title(ui, "New versions");
            self.update_settings(ui, s);

            ui.add_space(14.0);
            let r = egui::CollapsingHeader::new(RichText::new("Advanced").font(strong(15.0)))
                .show(ui, |ui| self.advanced(ui, s));
            self.mark("advanced", r.header_response.rect);

            title(ui, "About");
            self.about(ui);
            ui.add_space(8.0);
        });
    }

    fn firewall(&mut self, ui: &mut Ui, s: &Snapshot) {
        match s.firewall {
            Some(Verdict::Allowed) => {
                ui.colored_label(pal(ui.ctx()).good_text, "Other PCs are allowed to reach ShackPatch.");
            }
            Some(_) => {
                ui.colored_label(pal(ui.ctx()).warn_text, "Windows is keeping other PCs out.");
                self.allow_button(ui);
            }
            None => note(ui, "Not checked."),
        }
    }

    pub fn allow_button(&mut self, ui: &mut Ui) {
        let r = ui.button("Let other PCs in");
        self.mark("allow", r.rect);
        let r = r.on_hover_text(
            "Windows asks for your permission. Then PCs on the same network as this one can reach ShackPatch, and nothing else here. On a laptop that also goes for other places where you use it.",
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
        ui.label("Network port (the same number is best on all PCs)");
        let r = ui.add(TextEdit::singleline(&mut self.draft.port).id(Id::unique("port")).desired_width(80.0));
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
        ui.label("Address of another PC, if it is not found by itself");
        ui.horizontal(|ui| {
            let edit = TextEdit::singleline(&mut self.draft.address).id(Id::unique("address")).hint_text("192.168.1.20").desired_width(170.0);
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
                *self.board.look_at.lock().unwrap() = Some(a);
                self.say(&format!("Looking for ShackPatch at {a}."));
                self.draft.address.clear();
            }
            _ => self.say("That is not an address this PC can find."),
        }
    }
}
