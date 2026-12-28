//! What the PCs of a station know together about boards: which names there are, and which one the
//! station uses. What is plugged in on a board is each PC's own business and never travels.
//!
//! Every PC has the whole list and tells it with every hello. Two lists become one by taking the
//! latest news about each board, and the latest pick. That gives the same result in whatever order
//! the news arrives, so a PC that was off catches up by itself, and there is no PC in charge.
//!
//! "Latest" is by the clock of the PC where it happened, but always later than everything that PC
//! had heard of. So among PCs that are linked a wrong clock does no harm. A time that no clock can
//! have, wrong or not, is ignored: otherwise one PC could put its changes after everybody else's for
//! ever.

use std::cmp::Reverse;

use serde::{Deserialize, Serialize};

use crate::release::Version;

/// How many boards a station can have.
pub const MAX_BOARDS: usize = 20;
/// Longest name of a board.
pub const MAX_NAME: usize = 30;
/// Two PCs that were apart can bring more together than `MAX_BOARDS`, but not without end.
const MOST_TOGETHER: usize = 2 * MAX_BOARDS;
/// How many boards that ended are remembered, so that a PC that was off does not bring them back.
const MOST_ENDED: usize = 40;
/// Hundred years. Nothing counts that is so much later than the clock here. That is far more than any
/// clock goes wrong, also one that fell back to 1970. This limit moves on with the clock, so that
/// there is always room for later news.
const AHEAD_MS: u64 = 100 * 365 * 86_400_000;

/// In this order, the later wins if two PCs changed a board at the same moment.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Standing {
    #[default]
    InUse,
    /// It is not the station's any more, but the PCs keep what they have on it.
    LetGo,
    Removed,
}

fn in_use(s: &Standing) -> bool {
    *s == Standing::InUse
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StationBoard {
    /// Stays the same when the name changes.
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "in_use")]
    pub standing: Standing,
    /// When this was last changed, in milliseconds since 1970.
    pub at: u64,
}

impl StationBoard {
    fn order(&self) -> (u64, Standing, &str) {
        (self.at, self.standing, &self.name)
    }
}

/// Somebody picked a board for the whole station.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pick {
    /// Id of the board.
    pub board: String,
    pub at: u64,
    /// Id of the PC where it was picked.
    pub by: String,
}

impl Pick {
    fn order(&self) -> (u64, &str, Reverse<&str>) {
        (self.at, &self.by, Reverse(&self.board))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Shared {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    list: Vec<StationBoard>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pick: Option<Pick>,
}

/// A name for a board, made fit to use and show. Also for names from other PCs, so without the
/// characters that are invisible or turn text around.
pub fn good_name(name: &str) -> String {
    let odd = |c: &char| {
        c.is_control() || matches!(*c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
    };
    let clean: String = name.chars().filter(|c| !odd(c)).collect();
    let short: String = clean.trim().chars().take(MAX_NAME).collect();
    short.trim_end().into()
}

pub fn same_name(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// Whether a PC with this version knows about station boards, and about sound that is sent twice.
/// Empty is a version too old to say.
pub fn knows_boards(version: &str) -> bool {
    Version::parse(version) >= Version::parse("0.4.0")
}

impl Shared {
    pub fn is_empty(&self) -> bool {
        self.list.is_empty() && self.pick.is_none()
    }

    pub fn boards(&self) -> impl Iterator<Item = &StationBoard> {
        self.list.iter().filter(|b| b.standing == Standing::InUse)
    }

    pub fn get(&self, id: &str) -> Option<&StationBoard> {
        self.list.iter().find(|b| b.id == id)
    }

    pub fn named(&self, name: &str) -> Option<&StationBoard> {
        self.boards().find(|b| same_name(&b.name, name))
    }

    /// The board the station uses, if one was picked and it is still there.
    pub fn current(&self) -> Option<&StationBoard> {
        let id = &self.pick.as_ref()?.board;
        self.boards().find(|b| b.id == *id)
    }

    pub fn pick(&self) -> Option<&Pick> {
        self.pick.as_ref()
    }

    pub fn full(&self) -> bool {
        self.boards().count() >= MAX_BOARDS
    }

    /// Later than everything known here.
    fn after_all(&self, now_ms: u64) -> u64 {
        let known = self.list.iter().map(|b| b.at).chain(self.pick.iter().map(|p| p.at)).max();
        now_ms.max(known.map_or(0, |k| k.saturating_add(1)))
    }

    /// Makes, renames or ends a board, or brings it back.
    pub fn set(&mut self, id: &str, name: &str, standing: Standing, now_ms: u64) {
        let b = StationBoard { id: id.into(), name: name.into(), standing, at: self.after_all(now_ms) };
        self.list.retain(|x| x.id != id);
        self.list.push(b);
        self.tidy();
    }

    pub fn pick_board(&mut self, id: &str, by: &str, now_ms: u64) {
        self.pick = Some(Pick { board: id.into(), at: self.after_all(now_ms), by: by.into() });
    }

    /// Takes over what is later in the list of another PC. True if anything was.
    pub fn merge(&mut self, other: &Shared, now_ms: u64) -> bool {
        let before = self.clone();
        let mut other = other.clone();
        other.no_later_than(now_ms);
        for b in &other.list {
            let room = self.boards().count() < MOST_TOGETHER;
            match self.list.iter_mut().find(|x| x.id == b.id) {
                Some(x) if b.order() > x.order() => *x = b.clone(),
                Some(_) => {}
                None if b.standing != Standing::InUse || room => self.list.push(b.clone()),
                None => {}
            }
        }
        if let Some(p) = &other.pick
            && self.pick.as_ref().is_none_or(|x| p.order() > x.order())
        {
            self.pick = Some(p.clone());
        }
        self.tidy();
        *self != before
    }

    /// Two boards with one name, made while two PCs were apart, are one board. All PCs choose the
    /// same one to go on with.
    fn tidy(&mut self) {
        self.list.sort_by(|a, b| a.id.cmp(&b.id));
        for i in 0..self.list.len() {
            let b = self.list[i].clone();
            let first = self.boards().find(|x| same_name(&x.name, &b.name)).map(|x| x.id.clone());
            if let Some(first) = first.filter(|f| b.standing == Standing::InUse && *f != b.id) {
                self.list[i].standing = Standing::Removed;
                if let Some(p) = self.pick.as_mut().filter(|p| p.board == b.id) {
                    p.board = first;
                }
            }
        }
        let when = |b: &StationBoard| (Reverse(b.at), b.id.clone());
        let mut ended: Vec<_> = self.list.iter().filter(|b| b.standing != Standing::InUse).map(when).collect();
        if ended.len() > MOST_ENDED {
            ended.sort_unstable();
            let last = &ended[MOST_ENDED - 1];
            self.list.retain(|b| b.standing == Standing::InUse || when(b) <= *last);
        }
    }

    /// Drops what no clock can have said.
    pub fn no_later_than(&mut self, now_ms: u64) {
        let last = now_ms.saturating_add(AHEAD_MS);
        self.list.retain(|b| b.at <= last);
        self.pick.take_if(|p| p.at > last);
    }

    /// For a station that goes on with a new key: nobody else knows this list yet, so it needs no
    /// history, and whatever times are in it no longer matter.
    pub fn start_over(&mut self, now_ms: u64) {
        self.list.retain(|b| b.standing == Standing::InUse);
        self.list.iter_mut().map(|b| &mut b.at).chain(self.pick.iter_mut().map(|p| &mut p.at)).for_each(|at| *at = now_ms);
    }

    /// Makes a list from another PC, or from the settings, fit to use.
    pub fn clean(&mut self) {
        let good_id = |id: &str| (1..=32).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric());
        self.list.truncate(MOST_TOGETHER + MOST_ENDED);
        for b in &mut self.list {
            b.name = good_name(&b.name);
        }
        self.list.retain(|b| good_id(&b.id) && !b.name.is_empty());
        self.pick.take_if(|p| !good_id(&p.board));
        if let Some(p) = &mut self.pick {
            crate::wire::tidy(&mut p.by);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Standing::*;
    use super::*;

    fn names(s: &Shared) -> Vec<&str> {
        s.boards().map(|b| b.name.as_str()).collect()
    }

    fn current(s: &Shared) -> Option<&str> {
        s.current().map(|b| b.name.as_str())
    }

    /// Both ways, and once more, which must change nothing.
    fn meet(a: &mut Shared, b: &mut Shared) {
        let was = a.clone();
        a.merge(b, 1000);
        b.merge(&was, 1000);
        assert_eq!(a, b);
        assert!(!a.merge(b, 1000) && !b.merge(a, 1000));
    }

    #[test]
    fn the_latest_pick_wins_whatever_the_order_of_the_news() {
        let mut a = Shared::default();
        a.set("1", "Contest", InUse, 100);
        a.set("2", "FT8", InUse, 100);
        a.pick_board("1", "a", 100);
        let (mut b, mut c) = (a.clone(), a.clone());
        // The clock of b is far behind, but it has heard of the first pick.
        b.pick_board("2", "b", 5);
        c.merge(&a, 1000);
        c.merge(&b, 1000);
        a.merge(&b, 1000);
        assert_eq!((current(&a), current(&c)), (Some("FT8"), Some("FT8")));
        assert_eq!(a, c);
        // Apart, at the same moment: any answer is good if it is the same everywhere.
        a.pick_board("1", "a", 900);
        b.pick_board("2", "b", 900);
        meet(&mut a, &mut b);
        assert_eq!(current(&a), Some("FT8"));
    }

    #[test]
    fn changes_made_while_apart_come_together() {
        let mut a = Shared::default();
        a.set("1", "Contest", InUse, 100);
        a.set("2", "FT8", InUse, 101);
        a.set("3", "SSB", InUse, 102);
        a.pick_board("1", "a", 103);
        let mut b = a.clone();
        a.set("1", "Contest CW", InUse, 200);
        a.set("2", "FT8 evening", InUse, 201);
        b.set("2", "FT8", Removed, 199);
        b.set("1", "Field day", InUse, 300);
        b.set("3", "SSB", LetGo, 301);
        meet(&mut a, &mut b);
        // The later news about each board counts.
        assert_eq!(names(&a), ["Field day", "FT8 evening"]);
        assert_eq!(current(&a), Some("Field day"));
        // A board that ended does not come back from a PC that missed it.
        a.set("1", "Field day", Removed, 400);
        meet(&mut a, &mut b);
        assert_eq!((names(&b), current(&b)), (vec!["FT8 evening"], None));
        // Bringing it back on purpose works.
        b.set("1", "Field day", InUse, 500);
        meet(&mut a, &mut b);
        assert_eq!(current(&a), Some("Field day"));
    }

    #[test]
    fn two_new_boards_with_one_name_become_one() {
        let (mut a, mut b) = (Shared::default(), Shared::default());
        a.set("x", "Contest", InUse, 100);
        a.pick_board("x", "a", 100);
        b.set("k", "contest", InUse, 200);
        b.pick_board("k", "b", 200);
        let (a1, b1) = (a.clone(), b.clone());
        meet(&mut a, &mut b);
        assert_eq!((names(&a), current(&a)), (vec!["contest"], Some("contest")));
        // The other way round it is the one that went whose pick is the latest.
        let (mut a, mut b) = (a1, b1);
        a.pick_board("x", "a", 300);
        let mut third = Shared::default();
        third.merge(&b, 1000);
        third.merge(&a, 1000);
        meet(&mut a, &mut b);
        assert_eq!((current(&a), &third), (Some("contest"), &a));
    }

    #[test]
    fn what_another_pc_sends_is_kept_within_bounds() {
        assert_eq!(good_name(&format!(" \u{202e}Con\ntest\u{200b} {}", "x".repeat(99))).chars().count(), MAX_NAME);
        assert_eq!(good_name(" \u{202e}Con\ntest\u{200b} "), "Contest");
        let mut wild = Shared::default();
        for i in 0..5000 {
            wild.list.push(StationBoard { id: format!("{i}"), name: format!("B{i}"), standing: InUse, at: 5 });
        }
        for (id, name, at) in [("a", "", 5), ("../x", "Path", 5), ("b", "End of time", u64::MAX), ("", "None", 5)] {
            wild.list.insert(0, StationBoard { id: id.into(), name: name.into(), standing: InUse, at });
        }
        wild.pick = Some(Pick { board: "1".into(), at: u64::MAX, by: "x".into() });
        wild.clean();
        wild.no_later_than(1000);
        assert!(wild.pick.is_none() && names(&wild).iter().all(|n| n.starts_with('B')));
        let mut a = Shared::default();
        a.set("mine", "Mine", InUse, 1);
        a.merge(&wild, 1000);
        assert!(a.boards().count() <= MOST_TOGETHER && a.full() && a.get("mine").is_some());
        assert!(!a.merge(&wild, 1000));
        for i in 0..200 {
            a.set(&format!("gone{i}"), "Gone", Removed, i);
        }
        assert_eq!(a.list.iter().filter(|b| b.standing == Removed).count(), MOST_ENDED);
        assert!(a.get("gone199").is_some() && a.get("gone0").is_none());
        // Still room for something later.
        let last = a.list.iter().map(|b| b.at).max().unwrap();
        a.pick_board("mine", "a", 0);
        assert!(a.pick.unwrap().at > last && last < 1000);
    }

    #[test]
    fn only_new_versions_know_about_it() {
        assert_eq!(["", "0.2.0", "0.3.9", "0.4.0", "0.10.0", "1.0.0"].map(knows_boards), [false, false, false, true, true, true]);
    }

    #[test]
    fn a_time_at_the_end_of_all_times_does_not_freeze_the_list() {
        const NOW: u64 = 1_800_000_000_000;
        let mut a = Shared::default();
        a.set("1", "Contest", InUse, NOW);
        a.set("2", "FT8", InUse, NOW);
        a.pick_board("1", "a", NOW);
        let before = a.clone();
        // The last moment that version 0.6.0 took, and later ones.
        for at in [(1 << 53) - 1, 1 << 53, u64::MAX, NOW + AHEAD_MS + 1] {
            let mut wild = before.clone();
            wild.list.iter_mut().for_each(|b| (b.name, b.at) = (format!("X{}", b.id), at));
            wild.pick = Some(Pick { board: "2".into(), at, by: "x".into() });
            assert!(!a.merge(&wild, NOW));
            assert_eq!(a, before);
        }
        // The latest time that does count wins, but not for ever.
        let mut wild = before.clone();
        wild.pick = Some(Pick { board: "2".into(), at: NOW + AHEAD_MS, by: "x".into() });
        let mut b = a.clone();
        assert!(a.merge(&wild, NOW) && b.merge(&wild, NOW));
        assert_eq!(current(&a), Some("FT8"));
        a.pick_board("1", "a", NOW + 5);
        assert!(b.merge(&a, NOW + 5));
        assert_eq!(current(&b), Some("Contest"));
        // A clock that fell back to 1970 still hears the others.
        let mut old = Shared::default();
        assert!(old.merge(&before, 0) && old == before);
        // A new station key starts with a clean list.
        a.set("2", "FT8", Removed, NOW);
        a.start_over(NOW + 9);
        assert_eq!((names(&a), current(&a)), (vec!["Contest"], Some("Contest")));
        assert!(a.list.iter().all(|b| b.at == NOW + 9) && a.pick.unwrap().at == NOW + 9);
    }

    #[test]
    fn boards_that_ended_at_the_same_moment_do_not_pile_up() {
        let mut a = Shared::default();
        for round in 0..50 {
            let mut wild = Shared::default();
            for i in 0..50 {
                wild.list.push(StationBoard { id: format!("{round}x{i}"), name: "X".into(), standing: Removed, at: 5 });
            }
            a.merge(&wild, 1000);
        }
        assert_eq!(a.list.len(), MOST_ENDED);
    }
}
