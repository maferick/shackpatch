//! What the X of the window does: usually the window goes, and ShackPatch stays by the clock.

use eframe::egui::{self, Color32, ColorImage, Context, RichText, Ui, ViewportCommand};

use super::Window;
use super::theme::*;
use crate::app::autostart;
use crate::app::tray::Wish;
use crate::app::tray_icon::{Mark, draw};

impl Window {
    /// Runs before every frame, and also while the window is hidden or minimized and nothing is
    /// drawn. Whatever must not wait for somebody to look belongs here.
    pub fn follow(&mut self, ctx: &Context) {
        self.turns += 1;
        self.follow_update(ctx);
        match self.board.tray.wish() {
            Some(Wish::Open) => self.come_back(ctx),
            Some(Wish::Quit) => self.quitting = true,
            None => {}
        }
        self.quitting |= self.script.ends;
        let closing = ctx.input(|i| i.viewport().close_requested());
        if self.quitting && !closing {
            ctx.send_viewport_cmd(ViewportCommand::Close);
            ctx.request_repaint();
        }
        if closing && !self.quitting && self.stays() {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            if self.board.config().told_tray || self.explaining {
                self.go_away(ctx);
            } else {
                self.explaining = true;
                self.come_back(ctx);
            }
        }
    }

    /// Whether anything would stop if the program ended.
    fn stays(&self) -> bool {
        let c = self.board.config();
        c.keep_running && (c.station.is_some() || !c.patches().is_empty())
    }

    fn go_away(&mut self, ctx: &Context) {
        self.explaining = false;
        self.board.change(|c| c.told_tray = true);
        if !self.board.tray.there() {
            // Nothing to come back from, so keep the button on the taskbar.
            return ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
        }
        self.pace.hide(true);
        ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        let armed: Vec<String> = self.board.armed().iter().map(|d| self.board.config().dest_title(d)).collect();
        if !armed.is_empty() {
            let text = format!("{} stays ARMED. Right-click the red TX icon to make it safe.", armed.join(" and "));
            self.board.tray.tell(&text);
        }
    }

    /// This frame is drawn before the window shows, so there is no flash of an old one.
    fn come_back(&mut self, ctx: &Context) {
        self.pace.hide(false);
        ctx.send_viewport_cmd(ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
        if !self.quiet {
            ctx.send_viewport_cmd(ViewportCommand::Focus);
        }
        ctx.request_repaint();
    }

    /// The first time: where ShackPatch goes.
    pub fn explain(&mut self, ctx: &Context) {
        if !self.explaining {
            return;
        }
        let modal = egui::Modal::new(egui::Id::unique("away"))
            .frame(egui::Frame::popup(&ctx.global_style()).inner_margin(18))
            .show(ctx, |ui| {
            ui.set_width(430.0);
            ui.label(RichText::new("ShackPatch keeps running").font(strong(20.0)));
            ui.label("The sound goes on when this window is closed. You find ShackPatch as an icon by the clock:");
            ui.horizontal(|ui| {
                let mark = self.board.tray.shown.lock().unwrap().as_ref().map_or(Mark::Linked, |s| s.mark);
                picture(ui, mark);
                ui.add(egui::Label::new("Click it to open this window. Right-click it to quit.").wrap());
            });
            ui.label("Not there? Click the small arrow ^ next to the clock. You can drag the icon from there to the taskbar.");
            if !self.board.armed().is_empty() {
                ui.colored_label(pal(ui.ctx()).red_text, "Your transmitter stays armed.");
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let r = ui.button(RichText::new("OK, close the window").font(strong(15.0)));
                self.mark("away:ok", r.rect);
                if r.clicked() {
                    self.go_away(ui.ctx());
                }
                let r = ui.button("Quit ShackPatch");
                self.mark("away:quit", r.rect);
                if r.clicked() {
                    self.quitting = true;
                    ui.ctx().request_repaint();
                }
            });
        });
        if modal.should_close() {
            self.explaining = false;
        }
    }

    /// In the settings, under "Starting up".
    pub fn closing_settings(&mut self, ui: &mut Ui, keep: bool) {
        let mut on = keep;
        let r = ticks(ui, |ui| ui.checkbox(&mut on, "Keep running when the window is closed"));
        self.mark("keep running", r.rect);
        if r.changed() {
            self.board.change(|c| c.keep_running = on);
        }
        super::settings::note(ui, "ShackPatch is then an icon by the clock. Right-click it to quit.");
    }

    /// The window works, so this version may bring the "Start with Windows" of an older one up to
    /// date.
    pub fn is_up(&self) {
        self.board.updates.is_up();
        if !self.test {
            autostart::renew();
        }
    }
}

fn picture(ui: &mut Ui, mark: Mark) {
    let ctx = ui.ctx().clone();
    let size = (32.0 * ctx.pixels_per_point()).round() as usize;
    let id = egui::Id::unique(("tray picture", format!("{mark:?}"), size));
    let texture = ctx.data(|d| d.get_temp::<egui::TextureHandle>(id)).unwrap_or_else(|| {
        let image = ColorImage::from_rgba_unmultiplied([size, size], &draw(mark, size));
        let t = ctx.load_texture("tray", image, egui::TextureOptions::LINEAR);
        ctx.data_mut(|d| d.insert_temp(id, t.clone()));
        t
    });
    let (rect, _) = ui.allocate_exact_size(egui::vec2(32.0, 32.0), egui::Sense::hover());
    let whole = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
    ui.painter().image(texture.id(), rect, whole, Color32::WHITE);
}
