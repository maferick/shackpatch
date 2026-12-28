//! The main view: the strip for the lines to other PCs, inputs on the left, outputs on the
//! right, and the cords between them.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use eframe::egui::{
    self, Align2, Color32, CursorIcon, Galley, Id, Key, Pos2, Rect, Response, RichText, Sense, Shape, Stroke,
    StrokeKind, Ui, epaint::CubicBezierShape, pos2, text::LayoutJob, vec2,
};
use egui_phosphor::regular as icon;
use shackpatch::link::Status;
use shackpatch::wire::Age;

use super::details::Open;
use super::cables::{PROGRAMS, TOO_OLD};
use super::rows::{Mood, Outgoing, Row, Tag};
use super::station::Card;
use super::theme::*;
use super::{Snapshot, Window};
use crate::app::board::PcView;
use crate::app::config::{Dest, Patch, Source};
use crate::app::patching::segments;

const ROW: f32 = 48.0;
const GAP: f32 = 8.0;
const HEAD: f32 = 34.0;
const JACK: f32 = 9.5;
/// Width of the part of a row where the jack can be grabbed.
const GRAB: f32 = 40.0;
/// Space around the rows on the strip.
const INSET: f32 = 12.0;
const WIDEST: f32 = 1240.0;
/// Height of a row, the space below it, and the heading of a PC, when there are several PCs.
const SLIM: f32 = 34.0;
const SLIM_GAP: f32 = 6.0;
const PC_HEAD: f32 = 44.0;
/// Space between the PCs.
const BETWEEN: f32 = 6.0;
/// Height of a line of text on the strip.
const NOTE: f32 = 26.0;

/// The end of a cord the user is holding.
#[derive(Clone, PartialEq)]
pub enum Held {
    Source(Source),
    Dest(Dest),
}

/// What test scripts call a source or destination. Lines and PCs go by the name of the PC.
fn source_mark(s: &Snapshot, x: &Source) -> String {
    match x {
        Source::Line(pc, l) => format!("{}/{l}", s.pc_name(pc)),
        _ => x.label(),
    }
}

fn dest_mark(s: &Snapshot, d: &Dest) -> String {
    match d {
        Dest::Pc(pc) => format!("Send {}", s.pc_name(pc)),
        Dest::Playback(n) => n.clone(),
        Dest::Silent => "Silent".into(),
    }
}

/// One line of text, cut off with an ellipsis if it does not fit.
fn fitted(ui: &Ui, text: &str, font: egui::FontId, color: Color32, width: f32) -> Arc<Galley> {
    let mut job = LayoutJob::simple_singleline(text.into(), font, color);
    job.wrap.max_width = width.max(0.0);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    ui.painter().layout_job(job)
}

/// Everything about one row that does not depend on whether it is a source or a destination.
struct Look<'a> {
    rect: Rect,
    /// Sources have their jack on the right, destinations on the left.
    jack_right: bool,
    colors: &'static Palette,
    title: &'a str,
    subtitle: &'a str,
    icon: &'a str,
    tag: Option<Tag>,
    /// The subtitle tells of a problem.
    warn: bool,
    present: bool,
    held: bool,
    /// Level in dBFS; None for no lamp.
    level: Option<f32>,
    /// None: no pin button. Otherwise whether it is pinned.
    pin: Option<bool>,
    /// For a transmitter: armed, and whether there is a cord so that it can be armed.
    transmit: Option<(bool, bool)>,
    /// To read when the mouse rests on the row.
    tip: Option<String>,
}

#[derive(Default)]
struct Touched {
    jack: bool,
    body: bool,
    dropped: bool,
    pin: bool,
    switch: bool,
}

impl Look<'_> {
    fn jack(&self) -> Pos2 {
        let x = if self.jack_right { self.rect.max.x - 10.0 - JACK } else { self.rect.min.x + 10.0 + JACK };
        pos2(x, self.rect.center().y)
    }

    fn show(&self, w: &mut Window, ui: &Ui, name: &str) -> Touched {
        let c = self.colors;
        let mut t = Touched::default();
        w.mark(name, self.rect);
        let whole = ui.interact(self.rect, Id::unique(("row", name)), Sense::click_and_drag());
        let mut grab = self.rect;
        if self.jack_right { grab.min.x = grab.max.x - GRAB } else { grab.max.x = grab.min.x + GRAB }
        w.mark(&format!("jack:{name}"), grab);
        let jack = ui.interact(grab, Id::unique(("jack", name)), Sense::click_and_drag());

        let p = ui.painter();
        let hot = whole.hovered() || jack.hovered();
        let edge = match (self.held, self.transmit) {
            (_, Some(_)) => Stroke::new(2.0, RED),
            (true, _) => Stroke::new(2.0, RING),
            _ => Stroke::new(1.0, c.edge),
        };
        p.rect(self.rect, 6.0, if hot { c.hover } else { c.row }, edge, StrokeKind::Inside);

        // From the jack inwards: lamp, then whatever this row has, then the text in what is left.
        let y = self.rect.center().y;
        let inner = self.rect.shrink2(vec2(11.0, 0.0));
        let (mut left, mut right) = (inner.min.x, inner.max.x);
        if self.jack_right { right -= 2.0 * JACK + 9.0 } else { left += 2.0 * JACK + 9.0 }
        if self.transmit.is_none() {
            // The kind of device, on the outside.
            let at = if self.jack_right { left + 9.0 } else { right - 9.0 };
            p.text(pos2(at, y), Align2::CENTER_CENTER, self.icon, body(18.0), if self.present { c.ink } else { c.muted });
            if self.jack_right { left += 27.0 } else { right -= 27.0 }
        }
        if let Some((armed, possible)) = self.transmit {
            // In a narrow row the name matters more; the red frame already says transmit.
            let wide = self.rect.width() > 330.0;
            let rect = Rect::from_min_max(pos2(right - if wide { 130.0 } else { 80.0 }, y - 13.0), pos2(right, y + 13.0));
            t.switch = transmit_switch(w, ui, rect, name, armed, possible, wide, c);
            right = rect.min.x - 9.0;
        }
        if let Some(db) = self.level {
            let rect = Rect::from_min_max(pos2(right - LAMP_WIDTH, y - 7.0), pos2(right, y + 7.0));
            draw_lamp(ui, rect, if self.present { db } else { -120.0 }, c);
            right = rect.min.x - 9.0;
        }
        if let Some(pinned) = self.pin {
            let rect = Rect::from_min_max(pos2(right - 58.0, y - 12.0), pos2(right, y + 12.0));
            w.mark(&format!("pin:{name}"), rect);
            let r = ui.interact(rect, Id::unique(("pin", name)), Sense::click());
            let r = r.on_hover_cursor(CursorIcon::PointingHand);
            let (fill, ink) = if pinned { (c.ink, c.row) } else { (Color32::TRANSPARENT, c.ink) };
            let edge = if r.hovered() { RING } else if pinned { c.ink } else { c.muted };
            p.rect(rect, 6.0, fill, Stroke::new(1.0, edge), StrokeKind::Inside);
            p.text(rect.center(), Align2::CENTER_CENTER, if pinned { "Pinned" } else { "Pin" }, body(13.0), ink);
            t.pin = r.clicked();
            right = rect.min.x - 9.0;
        }

        let width = right - left;
        let title_color = if self.present { c.ink } else { c.muted };
        let second_color = if self.warn { c.warn_text } else { c.muted };
        let slim = self.rect.height() < 40.0;
        // The mark comes first: a name may be cut off, but not what kind of thing it is.
        let mark = self.tag.map(|t| {
            let full = fitted(ui, self.title, strong(15.0), title_color, f32::INFINITY).size().x;
            let long = tag_text(ui, t, true, c);
            if full + long.size().x + TAG_EXTRA <= width { (t, long) } else { (t, tag_text(ui, t, false, c)) }
        });
        let mark_width = mark.as_ref().map_or(0.0, |(_, g)| g.size().x + TAG_EXTRA);
        let mut a = fitted(ui, self.title, strong(15.0), title_color, width - mark_width);
        // Better "WSJT-X" than "Sound fr...": the mark already says that it is a program.
        if let (true, Some(program)) = (a.elided && self.tag == Some(Tag::Program), self.title.strip_prefix("Sound from ")) {
            a = fitted(ui, program, strong(15.0), title_color, width - mark_width);
        }
        let a_width = a.size().x;
        let rest = if slim { width - a.size().x - 10.0 } else { width };
        let b = fitted(ui, self.subtitle, body(13.0), second_color, rest);
        let cut = a.elided || b.elided;
        if slim {
            let end = left + a.size().x + 10.0;
            p.galley(pos2(end, y - b.size().y / 2.0), b, second_color);
            p.galley(pos2(left, y - a.size().y / 2.0), a, title_color);
        } else if self.subtitle.is_empty() {
            p.galley(pos2(left, y - a.size().y / 2.0), a, title_color);
        } else {
            let top = y - (a.size().y + b.size().y) / 2.0;
            let second = top + a.size().y;
            p.galley(pos2(left, top), a, title_color);
            p.galley(pos2(left, second), b, second_color);
            if let Some((tag, g)) = mark {
                draw_tag(ui, pos2(left + a_width + 8.0, (top + second) / 2.0), tag, g, c);
            }
        }

        let at = self.jack();
        p.circle_filled(at, JACK, if self.present { RING } else { c.off });
        p.circle_filled(at, JACK - 3.0, HOLE);
        if jack.hovered() || self.held {
            p.circle_stroke(at, JACK + 3.0, Stroke::new(1.5, RING));
        }

        t.jack = jack.clicked() || jack.drag_started() || whole.drag_started();
        t.body = whole.clicked();
        t.dropped = jack.drag_stopped() || whole.drag_stopped();
        jack.on_hover_cursor(CursorIcon::Grab);
        let whole = whole.on_hover_cursor(CursorIcon::PointingHand);
        let full = cut.then(|| format!("{}\n{}", self.title, self.subtitle));
        let tip: Vec<String> = full.into_iter().chain(self.tip.clone()).collect();
        if !tip.is_empty() {
            whole.on_hover_text(tip.join("\n"));
        }
        t
    }
}

#[allow(clippy::too_many_arguments)]
fn transmit_switch(w: &mut Window, ui: &Ui, rect: Rect, name: &str, armed: bool, possible: bool, wide: bool, c: &Palette) -> bool {
    w.mark(&format!("arm:{name}"), rect);
    let r = ui.interact(rect, Id::unique(("arm", name)), Sense::click());
    let (fill, ink) = if armed { (RED, Color32::WHITE) } else { (Color32::TRANSPARENT, c.red_text) };
    let p = ui.painter();
    p.rect(rect, 6.0, fill, Stroke::new(if r.hovered() { 2.0 } else { 1.0 }, RED), StrokeKind::Inside);
    let track = Rect::from_center_size(pos2(rect.min.x + 18.0, rect.center().y), vec2(20.0, 12.0));
    p.rect(track, 6.0, Color32::TRANSPARENT, Stroke::new(1.5, ink), StrokeKind::Inside);
    let knob = if armed { track.max.x - 6.0 } else { track.min.x + 6.0 };
    p.circle_filled(pos2(knob, track.center().y), 3.5, ink);
    let text = match (wide, armed) {
        (true, true) => "Transmit, armed",
        (true, false) => "Transmit, safe",
        (false, true) => "Armed",
        (false, false) => "Safe",
    };
    p.text(pos2(track.max.x + 6.0, rect.center().y), Align2::LEFT_CENTER, text, strong(13.0), ink);
    let hint = match (armed, possible) {
        (true, _) => "Sound goes to the transmitter. Click to make it safe.",
        (false, true) => "No sound reaches the transmitter. Click to arm it.",
        (false, false) => "Plug a cord in first. Then you can arm it here.",
    };
    let r = r.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(hint);
    r.clicked() && (armed || possible)
}

/// Room around the words of a tag, and between it and the name.
const TAG_EXTRA: f32 = 8.0 + 14.0;

/// Cord colours belong to the user, so a tag has only words, an icon and black and white: a cable
/// is filled in, a program is not.
fn tag_text(ui: &Ui, tag: Tag, long: bool, c: &Palette) -> Arc<Galley> {
    let (icon, text, ink) = match (tag, long) {
        (Tag::Cable, true) => (icon::PLUGS, "Virtual cable", c.row),
        (Tag::Cable, false) => (icon::PLUGS, "Cable", c.row),
        (Tag::Program, true) => (icon::APP_WINDOW, "Program, no cable", c.ink),
        (Tag::Program, false) => (icon::APP_WINDOW, "No cable", c.ink),
    };
    fitted(ui, &format!("{icon} {text}"), body(12.0), ink, f32::INFINITY)
}

fn draw_tag(ui: &Ui, left: Pos2, tag: Tag, g: Arc<Galley>, c: &Palette) {
    let rect = Rect::from_min_size(left - vec2(0.0, 8.5), vec2(g.size().x + 14.0, 17.0));
    let fill = if tag == Tag::Cable { c.muted } else { Color32::TRANSPARENT };
    ui.painter().rect(rect, 8.5, fill, Stroke::new(1.0, c.muted), StrokeKind::Inside);
    ui.painter().galley(rect.center() - g.size() / 2.0, g, c.ink);
}

const LAMP_WIDTH: f32 = 28.0;

fn draw_lamp(ui: &Ui, rect: Rect, db: f32, c: &Palette) {
    let lit = segments(db);
    for i in 0..5 {
        let color = match i < lit {
            true if i == 4 && db > -1.0 => AMBER,
            true => LAMP,
            false => c.off,
        };
        let x = rect.min.x + i as f32 * 6.0;
        ui.painter().rect_filled(Rect::from_min_size(pos2(x, rect.min.y), vec2(4.0, rect.height())), 1.0, color);
    }
}

fn cord(a: Pos2, b: Pos2) -> CubicBezierShape {
    let reach = ((b.x - a.x).abs() * 0.55).max(46.0);
    CubicBezierShape {
        points: [a, a + vec2(reach, 12.0), b + vec2(-reach, 12.0), b],
        closed: false,
        fill: Color32::TRANSPARENT,
        stroke: Stroke::NONE.into(),
    }
}

/// `under` is drawn just wider, to keep crossing cords and dark backgrounds apart.
fn draw_cord(ui: &Ui, curve: &CubicBezierShape, color: Color32, under: Color32, width: f32, dashed: bool) {
    let points = curve.flatten(Some(0.2));
    let p = ui.painter();
    if dashed {
        p.extend(Shape::dashed_line(&points, Stroke::new(width - 1.0, color), 8.0, 6.0));
    } else {
        p.line(points.clone(), Stroke::new(width + 1.6, under));
        p.line(points, Stroke::new(width, color));
    }
}

fn draw_plug(ui: &Ui, at: Pos2, color: Color32) {
    ui.painter().circle_filled(at, JACK - 2.5, color);
}

fn distance(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let t = ((p - a).dot(ab) / ab.length_sq().max(1e-6)).clamp(0.0, 1.0);
    p.distance(a + ab * t)
}

/// Where things ended up this frame.
#[derive(Default)]
struct Places {
    sources: BTreeMap<Source, (Rect, Pos2)>,
    dests: BTreeMap<Dest, (Rect, Pos2)>,
    /// Jacks of the lines being sent.
    sent: BTreeMap<Patch, (Rect, Pos2)>,
    /// Dropping a source anywhere here sends it to that PC.
    send_areas: Vec<(Dest, Rect)>,
    clicked: Option<Held>,
    dropped: bool,
    open: Option<Open>,
}

impl Places {
    fn dest_at(&self, at: Pos2) -> Option<(Dest, Pos2)> {
        if let Some((d, (_, j))) = self.dests.iter().find(|(_, (r, _))| r.contains(at)) {
            return Some((d.clone(), *j));
        }
        let (pc, _) = self.send_areas.iter().find(|(_, r)| r.contains(at))?;
        Some((pc.clone(), self.dests.get(pc)?.1))
    }

    fn source_at(&self, at: Pos2) -> Option<(Source, Pos2)> {
        self.sources.iter().find(|(_, (r, _))| r.contains(at)).map(|(s, (_, j))| (s.clone(), *j))
    }
}

/// Measures of the two columns.
struct Columns {
    left: f32,
    right: f32,
    width: f32,
}

impl Columns {
    fn source(&self, y: f32) -> Rect {
        Rect::from_min_size(pos2(self.left, y), vec2(self.width, ROW))
    }

    fn dest(&self, y: f32) -> Rect {
        Rect::from_min_size(pos2(self.right - self.width, y), vec2(self.width, ROW))
    }
}

impl Window {
    /// Follows the level at once going up, and slowly going down.
    fn level(&mut self, ui: &Ui, key: String, now: f32) -> f32 {
        let fall = ui.input(|i| i.stable_dt).min(0.2) * 40.0;
        let l = self.levels.entry(key).or_insert(-120.0);
        *l = now.max(*l - fall).max(-120.0);
        // Still sinking: one more frame soon.
        if segments(*l) > segments(now) {
            self.pace.redraw(ui.ctx());
        }
        *l
    }

    pub fn panel(&mut self, ui: &mut Ui, s: &Snapshot) {
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            let full = ui.available_rect_before_wrap();
            let width = full.width().min(WIDEST);
            let left = full.center().x - width / 2.0;
            let middle = (width * 0.15).clamp(96.0, 190.0);
            let col = Columns { left, right: left + width, width: (width - middle) / 2.0 };
            let background = ui.interact(ui.clip_rect(), Id::unique("background"), Sense::click());
            let mut at = Places::default();
            let mut watch = BTreeSet::new();

            let mut y = self.strip(ui, s, &col, full.min.y, &mut at) + 6.0;
            if !s.config.chosen {
                y = self.choosing(ui, &col, y);
            }
            let a = self.input_column(ui, s, &col, y, &mut at, &mut watch);
            let b = self.output_column(ui, s, &col, y, &mut at);
            ui.allocate_rect(Rect::from_min_max(full.min, pos2(full.max.x, a.max(b) + 6.0)), Sense::hover());
            *self.board.watch.lock().unwrap() = watch;

            self.cords(ui, s, &mut at);
            self.hold(ui, &mut at, background.clicked());
            // Panels first, so that the click that opens one does not count as a click beside it.
            self.details(ui, s, |what| match what {
                Open::Input(x) => at.sources.get(x).map(|p| p.0),
                Open::Output(d) => at.dests.get(d).map(|p| p.0),
                Open::Cord(_, at) => Some(Rect::from_center_size(*at, vec2(8.0, 8.0))),
            });
            if let Some(o) = at.open {
                self.open_details(s, o);
            }
        });
    }

    fn caption(&self, ui: &Ui, at: Pos2, text: &str) {
        ui.painter().text(at + vec2(2.0, HEAD / 2.0 + 2.0), Align2::LEFT_CENTER, text, body(13.5), pal(ui.ctx()).muted);
    }

    /// The heading that opens and closes a folded list.
    fn fold(&self, ui: &Ui, rect: Rect, text: &str, open: bool) -> Response {
        let c = pal(ui.ctx());
        let r = ui.interact(rect, Id::unique(("fold", text)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        let color = if r.hovered() { c.ink } else { c.muted };
        let arrow = if open { icon::CARET_DOWN } else { icon::CARET_RIGHT };
        ui.painter().text(rect.left_center() + vec2(2.0, 0.0), Align2::LEFT_CENTER, format!("{arrow}  {text}"), body(13.5), color);
        r
    }

    /// The dark strip: the lines to the other PCs. Returns where it ends.
    fn strip(&mut self, ui: &mut Ui, s: &Snapshot, col: &Columns, top: f32, at: &mut Places) -> f32 {
        let mut pcs: Vec<PcView> = s.link.pcs().cloned().collect();
        if pcs.is_empty() {
            // Cords can be plugged in already. They go to the first PC that comes.
            pcs.push(PcView {
                id: String::new(),
                name: "the other PC".into(),
                status: Status::NotAMember,
                age: Age::Same,
                lines: vec![],
                version: None,
            });
        }
        let card = s.card(&self.doing);
        let misfits = if pcs.iter().all(|p| p.status == Status::Linked) { vec![] } else { s.misfits() };
        let bottom = if let [pc] = &pcs[..] {
            self.only_pc(ui, s, pc, col, top, &card, &misfits, at)
        } else {
            let mut y = top;
            if card != Card::Nothing || !misfits.is_empty() {
                let height = 10.0 + card.height() + misfits.len() as f32 * NOTE;
                let area = Rect::from_min_size(pos2(col.left, y), vec2(col.right - col.left, height));
                ui.painter().rect_filled(area, 8.0, STRIP.panel);
                self.pairing(ui, s, area, y + 8.0, &card, &misfits);
                y += height + BETWEEN;
            }
            for pc in &pcs {
                y = self.pc_part(ui, s, pc, col, y, at) + BETWEEN;
            }
            y - BETWEEN
        };
        self.mark("strip", Rect::from_min_max(pos2(col.left, top), pos2(col.right, bottom)));
        bottom
    }

    /// What there is to do about pairing, and PCs that cannot link. Returns where it ends.
    fn pairing(&mut self, ui: &mut Ui, s: &Snapshot, area: Rect, top: f32, card: &Card, misfits: &[String]) -> f32 {
        let mut y = top;
        let across = |y, height| Rect::from_min_size(pos2(area.min.x + INSET + 22.0, y), vec2(area.width() - 2.0 * INSET - 22.0, height));
        self.station_card(ui, s, card, across(y, card.height() - 6.0));
        y += card.height();
        for text in misfits {
            let at = across(y, NOTE);
            let g = fitted(ui, text, body(14.0), STRIP.warn_text, at.width());
            ui.painter().galley(pos2(at.min.x, at.center().y - g.size().y / 2.0), g, STRIP.warn_text);
            y += NOTE;
        }
        y
    }

    /// The whole strip when there is one other PC.
    #[allow(clippy::too_many_arguments)]
    fn only_pc(&mut self, ui: &mut Ui, s: &Snapshot, pc: &PcView, col: &Columns, top: f32, card: &Card, misfits: &[String], at: &mut Places) -> f32 {
        let c = &STRIP;
        let (incoming, outgoing) = (s.incoming(pc), s.outgoing(pc));
        let rows = incoming.len().max(outgoing.len() + 1) as f32;
        let height = 40.0 + card.height() + misfits.len() as f32 * NOTE + rows * (ROW + GAP) + INSET - GAP;
        let area = Rect::from_min_size(pos2(col.left, top), vec2(col.right - col.left, height));
        ui.painter().rect_filled(area, 8.0, c.panel);

        let line = Rect::from_min_size(area.min, vec2(area.width(), 40.0)).shrink2(vec2(INSET + 4.0, 0.0));
        let (text, mood) = s.line_text(pc);
        ui.painter().circle_filled(line.left_center() + vec2(5.0, 1.0), 5.0, if mood == Mood::Good { LAMP } else { AMBER });
        let half = line.width() / 2.0 - 20.0;
        let g = fitted(ui, &format!("Line to {}", pc.name), strong(15.0), c.ink, half);
        ui.painter().galley(pos2(line.min.x + 18.0, line.center().y + 1.0 - g.size().y / 2.0), g, c.ink);
        let color = if mood == Mood::Good { c.muted } else { c.warn_text };
        let g = fitted(ui, &text, body(14.0), color, half);
        ui.painter().galley(pos2(line.max.x - g.size().x, line.center().y + 1.0 - g.size().y / 2.0), g, color);

        let y = self.pairing(ui, s, area, area.min.y + 40.0, card, misfits);
        let inner = Columns { left: col.left + INSET, right: col.right - INSET, width: col.width - INSET };
        at.send_areas.push((Dest::Pc(pc.id.clone()), Rect::from_min_max(pos2(inner.right - inner.width, y), area.max)));
        if incoming.is_empty() && pc.status == Status::Linked {
            let text = format!("Nothing arrives from {} yet.", pc.name);
            ui.painter().text(pos2(inner.left + 6.0, y + ROW / 2.0), Align2::LEFT_CENTER, text, body(14.0), c.muted);
        }
        let rect = |r: Rect, i: usize| r.translate(vec2(0.0, i as f32 * (ROW + GAP)));
        self.arriving(ui, s, &incoming, |i| rect(inner.source(y), i), at);
        self.leaving(ui, s, &outgoing, |i| rect(inner.dest(y), i), at);
        let what = Row {
            what: Dest::Pc(pc.id.clone()),
            title: if outgoing.is_empty() { format!("Send to {}", pc.name) } else { "Send another".into() },
            subtitle: if s.link.members.is_empty() { "No other PC yet".into() } else { "Plug in what should go there".into() },
            icon: icon::PLUS,
            tag: None,
            present: pc.status == Status::Linked,
            pinned: false,
            warn: false,
        };
        self.dest_row(ui, s, rect(inner.dest(y), outgoing.len()), &what, None, c, at);
        area.max.y
    }

    /// The part of the strip for one of several PCs. Without lines it is only a heading, and with
    /// lines it can be folded to that. The jack for sending is in the heading, so it is always there.
    fn pc_part(&mut self, ui: &mut Ui, s: &Snapshot, pc: &PcView, col: &Columns, top: f32, at: &mut Places) -> f32 {
        let c = &STRIP;
        let (incoming, outgoing) = (s.incoming(pc), s.outgoing(pc));
        let rows = incoming.len().max(outgoing.len());
        let folded = rows > 0 && s.config.folded.contains(&pc.id);
        let height = if rows == 0 || folded { PC_HEAD } else { PC_HEAD + rows as f32 * (SLIM + SLIM_GAP) + 2.0 };
        let area = Rect::from_min_size(pos2(col.left, top), vec2(col.right - col.left, height));
        self.mark(&format!("pc:{}", pc.name), area);
        ui.painter().rect_filled(area, 8.0, c.panel);

        let slim = |r: Rect| Rect::from_min_size(r.min, vec2(r.width(), SLIM));
        let inner = Columns { left: col.left + INSET, right: col.right - INSET, width: col.width - INSET };
        let send = slim(inner.dest(top + (PC_HEAD - SLIM) / 2.0));
        let head = Rect::from_min_max(area.min, pos2(send.min.x - 8.0, top + PC_HEAD));
        let mid = head.center().y;
        let mut x = area.min.x + INSET;
        if rows > 0 {
            self.mark(&format!("fold:{}", pc.name), head);
            let r = ui.interact(head, Id::unique(("fold pc", &pc.id)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
            let arrow = if folded { icon::CARET_RIGHT } else { icon::CARET_DOWN };
            ui.painter().text(pos2(x, mid), Align2::LEFT_CENTER, arrow, body(14.0), if r.hovered() { c.ink } else { c.muted });
            // With a cord in hand, a click here is a click beside a jack.
            if r.clicked() && self.held.take().is_none() {
                self.board.change(|c| {
                    if !c.folded.remove(&pc.id) {
                        c.folded.insert(pc.id.clone());
                    }
                });
            }
        }
        x += 22.0;
        let (mut text, mood) = s.line_text(pc);
        let (lamp, ink, second) = match mood {
            Mood::Good => (LAMP, c.ink, c.muted),
            Mood::Bad => (AMBER, c.ink, c.warn_text),
            Mood::Idle => (c.off, c.muted, c.muted),
        };
        ui.painter().circle_filled(pos2(x + 5.0, mid), 5.0, lamp);
        x += 18.0;
        let g = fitted(ui, &pc.name, strong(15.0), ink, 170.0);
        let name_width = g.size().x;
        ui.painter().galley(pos2(x, mid - g.size().y / 2.0), g, ink);
        x += name_width + 14.0;
        let mut end = head.max.x;
        if folded {
            let lines = |n: usize| if n == 1 { "1 line".to_string() } else { format!("{n} lines") };
            let inside: Vec<String> = [(incoming.len(), "in"), (outgoing.len(), "out")]
                .iter().filter(|(n, _)| *n > 0).map(|(n, way)| format!("{} {way}", lines(*n))).collect();
            // There is room for one of the two; a problem matters more.
            if mood != Mood::Bad {
                text = inside.join(", ");
            }
            // The cords of everything inside come together in one jack on each side.
            let jack = |at: Pos2| {
                ui.painter().circle_filled(at, JACK, c.off);
                ui.painter().circle_filled(at, JACK - 3.0, HOLE);
            };
            if !incoming.is_empty() {
                let from = pos2(inner.left + inner.width - 10.0 - JACK, mid);
                jack(from);
                end = from.x - JACK - 8.0;
                at.sources.extend(incoming.iter().map(|r| (r.what.clone(), (Rect::NOTHING, from))));
            }
            let to = pos2(send.min.x + 10.0 + JACK, mid);
            at.sent.extend(outgoing.iter().map(|o| (o.cord.clone(), (Rect::NOTHING, to))));
        }
        let g = fitted(ui, &text, body(14.0), second, end - x);
        ui.painter().galley(pos2(x, mid - g.size().y / 2.0), g, second);

        let to = Dest::Pc(pc.id.clone());
        at.send_areas.push((to.clone(), Rect::from_min_max(pos2(send.min.x, area.min.y), area.max)));
        let what = Row {
            what: to,
            title: format!("Send to {}", pc.name),
            subtitle: String::new(),
            icon: icon::PLUS,
            tag: None,
            present: pc.status == Status::Linked,
            pinned: false,
            warn: false,
        };
        self.dest_row(ui, s, send, &what, None, c, at);
        if !folded {
            let y = top + PC_HEAD;
            let rect = |r: Rect, i: usize| slim(r).translate(vec2(0.0, i as f32 * (SLIM + SLIM_GAP)));
            self.arriving(ui, s, &incoming, |i| rect(inner.source(y), i), at);
            self.leaving(ui, s, &outgoing, |i| rect(inner.dest(y), i), at);
        }
        area.max.y
    }

    /// The rows of lines from one PC. `place` says where the first, second and so on go.
    fn arriving(&mut self, ui: &Ui, s: &Snapshot, rows: &[Row<Source>], place: impl Fn(usize) -> Rect, at: &mut Places) {
        for (i, r) in rows.iter().enumerate() {
            let name = format!("src:{}", source_mark(s, &r.what));
            let now = s.levels.get(&r.what).copied().unwrap_or(-120.0);
            let level = self.level(ui, r.what.key(), if r.present { now } else { -120.0 });
            self.source_row(ui, place(i), r, Some(level), None, &STRIP, &name, s.told_there(&r.what), at);
        }
    }

    /// The rows of lines to one PC.
    fn leaving(&mut self, ui: &Ui, s: &Snapshot, rows: &[Outgoing], place: impl Fn(usize) -> Rect, at: &mut Places) {
        for (i, o) in rows.iter().enumerate() {
            let (from, to) = (&o.cord.from, &o.cord.to);
            let rect = place(i);
            let now = s.levels.get(from).copied().unwrap_or(-120.0);
            let level = self.level(ui, format!("sent {} {}", to.key(), from.key()), if o.present { now } else { -120.0 });
            let look = Look {
                rect,
                jack_right: false,
                colors: &STRIP,
                title: &o.title,
                subtitle: &o.subtitle,
                icon: icon::ARROW_UP_RIGHT,
                tag: None,
                warn: false,
                present: o.present,
                held: false,
                level: Some(level),
                pin: None,
                transmit: None,
                tip: None,
            };
            let t = look.show(self, ui, &format!("out:{}/{}", dest_mark(s, to).trim_start_matches("Send "), from.label()));
            at.sent.insert(o.cord.clone(), (rect, look.jack()));
            at.dropped |= t.dropped;
            // There is a cord in this jack already; show that one.
            if self.held.is_none() && (t.jack || t.body) {
                at.open = Some(Open::Cord(o.cord.clone(), look.jack()));
            } else if t.jack || t.body {
                at.clicked = Some(Held::Dest(to.clone()));
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn source_row(&mut self, ui: &Ui, rect: Rect, r: &Row<Source>, level: Option<f32>, pin: Option<bool>, colors: &'static Palette, name: &str, tip: Option<String>, at: &mut Places) {
        let look = Look {
            rect,
            jack_right: true,
            colors,
            title: &r.title,
            subtitle: &r.subtitle,
            icon: r.icon,
            tag: r.tag,
            warn: r.warn,
            present: r.present,
            held: self.held == Some(Held::Source(r.what.clone())),
            level,
            pin,
            transmit: None,
            tip,
        };
        let t = look.show(self, ui, name);
        at.sources.insert(r.what.clone(), (rect, look.jack()));
        at.dropped |= t.dropped;
        let is_line = matches!(r.what, Source::Line(..));
        if t.pin {
            self.board.device(&r.what.key(), |d| d.pinned = !d.pinned);
        } else if t.jack || t.body && (is_line || matches!(self.held, Some(Held::Dest(_)))) {
            at.clicked = Some(Held::Source(r.what.clone()));
        } else if t.body && self.held.is_none() {
            at.open = Some(Open::Input(r.what.clone()));
        } else if t.body {
            self.held = None;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn dest_row(&mut self, ui: &Ui, s: &Snapshot, rect: Rect, r: &Row<Dest>, pin: Option<bool>, colors: &'static Palette, at: &mut Places) {
        let is_pc = matches!(r.what, Dest::Pc(_));
        let fed = !is_pc && s.fed(&r.what);
        let armed = s.armed.contains(&r.what);
        if s.config.is_transmitter(&r.what) && !armed {
            // Safe means silent, so nothing sinks slowly here.
            self.levels.remove(&r.what.key());
        }
        let level = fed.then(|| {
            let into = s.patches.iter().filter(|(p, _)| p.to == r.what).map(|(_, v)| v.out_db);
            self.level(ui, r.what.key(), into.fold(-120.0, f32::max))
        });
        let look = Look {
            rect,
            jack_right: false,
            colors,
            title: &r.title,
            subtitle: &r.subtitle,
            icon: r.icon,
            tag: r.tag,
            warn: r.warn,
            present: r.present,
            held: self.held == Some(Held::Dest(r.what.clone())),
            level,
            pin,
            transmit: s.config.is_transmitter(&r.what).then_some((armed, fed && r.present)),
            tip: None,
        };
        let t = look.show(self, ui, &format!("dst:{}", dest_mark(s, &r.what)));
        at.dests.insert(r.what.clone(), (rect, look.jack()));
        at.dropped |= t.dropped;
        if t.switch {
            // What the user saw when clicking was the frame before this one.
            if self.saw_armed.contains(&r.what) {
                self.board.disarm(|d| *d == r.what, "");
            } else if !armed {
                self.board.arm(&r.what);
            }
        } else if t.pin {
            self.board.device(&r.what.key(), |d| d.pinned = !d.pinned);
        } else if t.jack || t.body && (is_pc || matches!(self.held, Some(Held::Source(_)))) {
            at.clicked = Some(Held::Dest(r.what.clone()));
        } else if t.body && self.held.is_none() && r.what != Dest::Silent {
            at.open = Some(Open::Output(r.what.clone()));
        } else if t.body {
            self.held = None;
        }
    }

    /// The first-run prompt.
    fn choosing(&mut self, ui: &mut Ui, col: &Columns, top: f32) -> f32 {
        let c = pal(ui.ctx());
        let area = Rect::from_min_size(pos2(col.left, top + 4.0), vec2(col.right - col.left, 44.0));
        ui.painter().rect(area, 6.0, c.notice, Stroke::new(1.0, c.notice_edge), StrokeKind::Inside);
        let done = Rect::from_min_max(pos2(area.max.x - 68.0, area.min.y + 7.0), pos2(area.max.x - 8.0, area.max.y - 7.0));
        self.mark("done", done);
        if ui.put(done, egui::Button::new(RichText::new("Done").font(strong(15.0)))).clicked() {
            self.board.change(|c| c.chosen = true);
        }
        let levels = Rect::from_min_max(pos2(done.min.x - 142.0, done.min.y), pos2(done.min.x - 10.0, done.max.y));
        self.mark("show levels", levels);
        let r = ticks(ui, |ui| ui.put(levels, egui::Checkbox::new(&mut self.listen, "Show sound levels")));
        r.on_hover_text("Listens to every input, to help you find the right one. Windows shows the microphone as in use meanwhile.");
        let text = "Pin the devices you use, and click a row to name it. The rest folds away.";
        let g = fitted(ui, text, body(15.0), c.ink, levels.min.x - area.min.x - 24.0);
        let whole = ui.interact(Rect::from_min_max(area.min, pos2(levels.min.x, area.max.y)), Id::unique("prompt"), Sense::hover());
        if g.elided {
            whole.on_hover_text(text);
        }
        ui.painter().galley(pos2(area.min.x + 12.0, area.center().y - g.size().y / 2.0), g, c.ink);
        area.max.y + 2.0
    }

    fn input_column(&mut self, ui: &mut Ui, s: &Snapshot, col: &Columns, top: f32, at: &mut Places, watch: &mut BTreeSet<Source>) -> f32 {
        let c = pal(ui.ctx());
        let side = s.inputs();
        let choosing = !s.config.chosen;
        self.caption(ui, pos2(col.left, top), "Inputs on this PC");
        let mut y = top + HEAD;
        let mut show = |w: &mut Self, ui: &Ui, y: &mut f32, r: &Row<Source>, pin: bool, lit: bool| {
            let level = lit.then(|| {
                watch.insert(r.what.clone());
                w.level(ui, r.what.key(), s.levels.get(&r.what).copied().unwrap_or(-120.0))
            });
            let name = format!("src:{}", r.what.label());
            w.source_row(ui, col.source(*y), r, level, pin.then_some(r.pinned), c, &name, None, at);
            *y += ROW + GAP;
        };
        for r in &side.shown {
            // Before anything is chosen, listening to all of them takes the user's say-so.
            let lit = !choosing || self.listen || r.pinned || s.config.patches().iter().any(|p| p.from == r.what);
            show(self, ui, &mut y, r, choosing, lit);
        }
        if side.shown.is_empty() {
            let text = if side.more.is_empty() { "Windows has no recording devices." } else { "Nothing pinned yet. Open the list below." };
            ui.painter().text(pos2(col.left + 2.0, y + 12.0), Align2::LEFT_CENTER, text, body(14.0), c.muted);
            y += 30.0;
        }
        if !side.more.is_empty() {
            let rect = Rect::from_min_size(pos2(col.left, y), vec2(col.width, HEAD - 4.0));
            self.mark("more inputs", rect);
            let text = Snapshot::more_text(&side, "input");
            if self.fold(ui, rect, &text, self.more_inputs).clicked() {
                self.more_inputs = !self.more_inputs;
            }
            y += HEAD;
            if self.more_inputs {
                side.more.iter().for_each(|r| show(self, ui, &mut y, r, true, true));
            }
        }
        let rect = Rect::from_min_size(pos2(col.left, y), vec2(col.width, HEAD - 4.0));
        self.mark("programs", rect);
        if self.fold(ui, rect, PROGRAMS, self.programs).clicked() {
            self.programs = !self.programs;
        }
        y += HEAD;
        if self.programs {
            let all = s.programs();
            let left: Vec<_> = all.iter().filter(|r| !side.shown.iter().any(|x| x.what == r.what)).collect();
            let text = match (all.is_empty(), left.is_empty()) {
                _ if s.cables.no_program_sound => TOO_OLD,
                (true, _) if s.cables.checked => "No program plays now. Start it, and it comes up here.",
                (false, true) => "Every program that plays is on the board already.",
                _ => "",
            };
            if !text.is_empty() {
                let g = fitted(ui, text, body(13.5), c.muted, col.width - 4.0);
                ui.painter().galley(pos2(col.left + 2.0, y + 2.0), g, c.muted);
                y += 24.0;
            }
            for r in left {
                show(self, ui, &mut y, r, true, !choosing || self.listen || r.pinned);
            }
        }
        let rect = Rect::from_min_size(pos2(col.left, y), vec2(col.width, HEAD - 4.0));
        self.mark("sounds", rect);
        if self.fold(ui, rect, "Computer sound and test tone", self.sounds).clicked() {
            self.sounds = !self.sounds;
        }
        y += HEAD;
        if self.sounds {
            for r in s.sounds() {
                if !side.shown.iter().any(|x| x.what == r.what) {
                    // The tone needs no lamp until it plays.
                    show(self, ui, &mut y, &r, true, r.what != Source::Tone);
                }
            }
        }
        y
    }

    fn output_column(&mut self, ui: &mut Ui, s: &Snapshot, col: &Columns, top: f32, at: &mut Places) -> f32 {
        let c = pal(ui.ctx());
        let side = s.outputs();
        let choosing = !s.config.chosen;
        let x = col.right - col.width;
        self.caption(ui, pos2(x, top), "Outputs on this PC");
        let mut y = top + HEAD;
        for r in &side.shown {
            let pin = (choosing && !s.config.is_transmitter(&r.what) && r.what != Dest::Silent).then_some(r.pinned);
            self.dest_row(ui, s, col.dest(y), r, pin, c, at);
            y += ROW + GAP;
        }
        if side.shown.is_empty() {
            let text = if side.more.is_empty() { "Windows has no playback devices." } else { "Nothing pinned yet. Open the list below." };
            ui.painter().text(pos2(x + 2.0, y + 12.0), Align2::LEFT_CENTER, text, body(14.0), c.muted);
            y += 30.0;
        }
        if !side.more.is_empty() {
            let rect = Rect::from_min_size(pos2(x, y), vec2(col.width, HEAD - 4.0));
            self.mark("more outputs", rect);
            let text = Snapshot::more_text(&side, "output");
            if self.fold(ui, rect, &text, self.more_outputs).clicked() {
                self.more_outputs = !self.more_outputs;
            }
            y += HEAD;
            if self.more_outputs {
                for r in &side.more {
                    self.dest_row(ui, s, col.dest(y), r, Some(r.pinned), c, at);
                    y += ROW + GAP;
                }
            }
        }
        // Someone looking through all outputs may be looking for a way to a program.
        if s.cables.checked && s.cables.list.is_empty() && (choosing || self.more_outputs) && !self.settings_open {
            let rect = Rect::from_min_size(pos2(x + 2.0, y + 4.0), vec2(col.width - 4.0, 26.0));
            let line = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::right_to_left(egui::Align::Center)));
            self.no_cable(line);
            y += 34.0;
        }
        y
    }

    /// Everything about the loose cord in the user's hand.
    fn hold(&mut self, ui: &Ui, at: &mut Places, beside: bool) {
        let pointer = ui.input(|i| i.pointer.latest_pos());
        // Dragging from jack to jack works as well as clicking both.
        if let (true, Some(p)) = (at.dropped, pointer) {
            at.clicked = match &self.held {
                Some(Held::Source(_)) => at.dest_at(p).map(|(d, _)| Held::Dest(d)),
                Some(Held::Dest(_)) => at.source_at(p).map(|(s, _)| Held::Source(s)),
                None => None,
            };
            let own = match &self.held {
                Some(Held::Source(x)) => at.sources.get(x),
                Some(Held::Dest(d)) => at.dests.get(d),
                None => None,
            };
            // Letting go over the starting row was a wobbly click, not a drag.
            if at.clicked.is_none() && !own.is_some_and(|(r, _)| r.contains(p)) {
                self.held = None;
            }
        }
        if let Some(end) = at.clicked.take() {
            self.take(end);
        } else if beside || ui.input(|i| i.key_pressed(Key::Escape)) {
            self.held = None;
        }

        let (Some(held), Some(p)) = (&self.held, pointer) else { return };
        // Over a row that fits, the loose end jumps into its jack.
        let ends = match held {
            Held::Source(x) => at.sources.get(x).filter(|(r, _)| !r.contains(p)).map(|(_, j)| {
                (*j, at.dest_at(p).map_or(p, |(_, j)| j))
            }),
            Held::Dest(d) => at.dests.get(d).filter(|(r, _)| !r.contains(p)).map(|(_, j)| {
                (at.source_at(p).map_or(p, |(_, j)| j), *j)
            }),
        };
        if let Some((a, b)) = ends {
            draw_cord(ui, &cord(a, b), RING, pal(ui.ctx()).panel, 4.0, false);
            draw_plug(ui, a, RING);
            draw_plug(ui, b, RING);
        }
        ui.ctx().request_repaint();
    }

    /// The user picked one end; if the other end is already in hand, plug the cord in.
    fn take(&mut self, end: Held) {
        let pair = match (self.held.take(), end) {
            (Some(Held::Source(a)), Held::Dest(b)) | (Some(Held::Dest(b)), Held::Source(a)) => Some((a, b)),
            // Picking up the same end again puts it back.
            (Some(old), new) if old == new => None,
            (_, new) => {
                self.held = Some(new);
                None
            }
        };
        if let Some((a, b)) = pair
            && let Err(why) = self.board.patch(a, b)
        {
            self.say(&why);
        }
    }

    fn cords(&mut self, ui: &Ui, s: &Snapshot, at: &mut Places) {
        let c = pal(ui.ctx());
        let over_panel = ui.ctx().layer_id_at(ui.input(|i| i.pointer.latest_pos()).unwrap_or_default()) != Some(ui.layer_id());
        let pointer = ui.input(|i| i.pointer.latest_pos()).filter(|p| ui.clip_rect().contains(*p) && !over_panel);
        let mut hovered: Option<(f32, Patch)> = None;
        let mut drawn = vec![];
        for patch in s.config.patches() {
            let Some((_, a)) = at.sources.get(&patch.from).copied() else { continue };
            let end = if matches!(patch.to, Dest::Pc(_)) { at.sent.get(patch) } else { at.dests.get(&patch.to) };
            let Some((_, b)) = end.copied() else { continue };
            let curve = cord(a, b);
            if let Some(p) = pointer {
                let points = curve.flatten(Some(0.5));
                let near = points.windows(2).map(|w| distance(p, w[0], w[1])).fold(f32::MAX, f32::min);
                // The jacks belong to the rows.
                let on_jack = p.distance(a) < JACK + 6.0 || p.distance(b) < JACK + 6.0;
                if near < 7.0 && !on_jack && self.held.is_none() && hovered.as_ref().is_none_or(|(d, _)| near < *d) {
                    hovered = Some((near, patch.clone()));
                }
            }
            drawn.push((patch, curve, a, b));
        }

        let mut tags: Vec<Rect> = vec![];
        for (patch, curve, a, b) in &drawn {
            let color = cord_color(s.color_of(&patch.from));
            let health = s.health(patch);
            // Dashed means: no sound gets through here now.
            let flows = health.short.is_empty() || health.short == "choppy";
            let hot = hovered.as_ref().is_some_and(|(_, p)| p == *patch);
            let shown = if flows { color } else { color.lerp_to_gamma(Color32::WHITE, 0.25) };
            draw_cord(ui, curve, shown, c.panel, if hot { 6.0 } else { 4.0 }, !flows);
            draw_plug(ui, *a, shown);
            draw_plug(ui, *b, shown);
            self.mark(
                &format!("cable:{}>{}", source_mark(s, &patch.from), dest_mark(s, &patch.to)),
                Rect::from_center_size(curve.sample(0.2), vec2(4.0, 4.0)),
            );
        }
        let lines: Vec<Vec<Pos2>> = drawn.iter().map(|(_, c, ..)| c.flatten(Some(0.5))).collect();
        for (i, (patch, curve, ..)) in drawn.iter().enumerate() {
            let health = s.health(patch);
            if health.short.is_empty() {
                continue;
            }
            let ink = if health.mood == Mood::Bad { HOLE } else { c.ink };
            let g = ui.painter().layout_no_wrap(health.short.into(), strong(12.5), ink);
            let size = g.size() + vec2(14.0, 4.0);
            // As near the middle as it can be without covering another cord or tag, since a tag
            // on a crossing could belong to either.
            let spots = [0.5, 0.42, 0.58, 0.34, 0.66, 0.27, 0.73, 0.2, 0.8];
            let room = |r: &Rect| {
                let others = lines.iter().enumerate().filter(|(j, _)| *j != i).flat_map(|(_, l)| l.windows(2));
                let cords = others.map(|w| distance(r.center(), w[0], w[1])).fold(f32::MAX, f32::min);
                let covered = tags.iter().any(|o| o.expand(2.0).intersects(*r));
                if covered { -1.0 } else { (cords / 22.0).min(1.0) }
            };
            let spots = spots.map(|t| Rect::from_center_size(curve.sample(t), size));
            let mut rect = spots[0];
            for r in spots {
                if room(&r) > room(&rect) {
                    rect = r;
                }
            }
            tags.push(rect);
            let fill = if health.mood == Mood::Bad { AMBER } else { c.row };
            ui.painter().rect(rect, 9.0, fill, Stroke::new(1.0, if health.mood == Mood::Bad { AMBER } else { c.muted }), StrokeKind::Inside);
            ui.painter().galley(rect.center() - g.size() / 2.0, g, ink);
        }

        if let (Some((_, patch)), Some(p)) = (hovered, pointer) {
            // A small spot under the pointer stands in for the whole cord.
            let spot = Rect::from_center_size(p, vec2(6.0, 6.0));
            let r = ui.interact(spot, Id::unique(("cord", &patch.from, &patch.to)), Sense::click());
            let r = r.on_hover_cursor(CursorIcon::PointingHand);
            if r.clicked() {
                at.open = Some(Open::Cord(patch, p));
            } else if self.open.is_none() {
                let text = format!("{} to {}\n{}", s.short_title(&patch.from), s.dest_name(&patch.to), s.health(&patch).text);
                r.on_hover_text(text);
            }
        }
    }
}
