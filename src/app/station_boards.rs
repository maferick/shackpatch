//! The boards of the station, as this PC keeps them. The station has the names and says which one
//! is in use (`shared`); the cords on them are this PC's own.

use std::collections::BTreeSet;
use std::time::{SystemTime, UNIX_EPOCH};

use shackpatch::shared::{MAX_BOARDS, Shared, Standing, good_name, same_name};

use super::config::{Config, Patch, SavedBoard, Source, random};

/// What came of news from another PC.
#[derive(Debug, Default, PartialEq)]
pub struct News {
    /// This PC uses another board than before.
    pub switched: bool,
    /// The station went to this board: its name, and the id of the PC where it was picked.
    pub picked: Option<(String, String)>,
    /// Boards that are gone here too.
    pub removed: Vec<String>,
}

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

impl Config {
    /// The board in use.
    pub fn board_now(&self) -> &SavedBoard {
        &self.boards[self.board]
    }

    /// The name of the board that the station uses, if this PC is on another one.
    pub fn astray(&self) -> Option<&str> {
        let current = self.shared.current()?;
        (self.board_now().station.as_ref() != Some(&current.id)).then_some(&current.name)
    }

    /// Takes over what another PC knows about the boards of the station. None if that is nothing new.
    pub fn hear(&mut self, heard: &Shared) -> Option<News> {
        let before = self.shared.clone();
        if self.station.is_none() || !self.shared.merge(heard, now_ms()) {
            return None;
        }
        let (mut switched, removed) = self.settle();
        let mut picked = None;
        let new = self.shared.pick() != before.pick() || before.current().is_none();
        if let Some(b) = self.shared.current().filter(|_| new).cloned() {
            let was = self.board;
            self.go_to(&b.id);
            switched |= self.board != was;
            let by = self.shared.pick().map(|p| p.by.clone()).unwrap_or_default();
            picked = Some((b.name, by));
        }
        Some(News { switched, picked, removed })
    }

    fn go_to(&mut self, id: &str) {
        if let Some(i) = self.boards.iter().position(|b| b.station.as_deref() == Some(id)) {
            let had = self.patches().clone();
            self.start_using(i, had);
        }
    }

    /// `had` are the cords that are in now.
    fn start_using(&mut self, i: usize, had: Vec<Patch>) {
        self.board = i;
        let b = &mut self.boards[i];
        if std::mem::take(&mut b.unused) {
            b.patches = had;
        }
    }

    /// Where to go when the board in use is gone: with the station, or else to a board of this PC.
    fn go_home(&mut self, had: Vec<Patch>) {
        let current = self.shared.current().map(|b| b.id.clone());
        let with_station = self.boards.iter().position(|b| current.is_some() && b.station == current);
        let own = self.boards.iter().position(|b| b.station.is_none());
        self.start_using(with_station.or(own).unwrap_or(0), had);
    }

    /// Makes the boards here the ones that `shared` names. Tells whether the board in use had to
    /// go, and the names of those that went.
    pub fn settle(&mut self) -> (bool, Vec<String>) {
        let in_now = self.patches().clone();
        let mut at = None;
        let (mut boards, mut gone) = (vec![], vec![]);
        let ids: BTreeSet<String> = self.boards.iter().filter_map(|b| b.station.clone()).collect();
        for (i, mut b) in std::mem::take(&mut self.boards).into_iter().enumerate() {
            if let Some(id) = &b.station {
                match self.shared.get(id) {
                    Some(s) if s.standing == Standing::InUse => b.name = s.name.clone(),
                    Some(s) if s.standing == Standing::Removed => {
                        // To this PC, a board with the same name is the same board.
                        if let Some(s) = self.shared.named(&b.name).filter(|s| !ids.contains(&s.id)) {
                            (b.name, b.station) = (s.name.clone(), Some(s.id.clone()));
                        } else {
                            gone.push(b.name.clone());
                            self.removed.push(b);
                            continue;
                        }
                    }
                    // It was never used here, so there is nothing to keep.
                    _ if b.unused => continue,
                    _ => b.station = None,
                }
            }
            if i == self.board {
                at = Some(boards.len());
            }
            boards.push(b);
        }
        for s in self.shared.boards() {
            let id = Some(s.id.clone());
            if boards.iter().any(|b| b.station == id) {
                continue;
            }
            // It came back, or this PC has a board that becomes this one, or it is new here.
            //
            // A board of this PC only becomes the station's if that starts nothing: it is in use now,
            // and so is the one of the station. Or it was this station's before. Any other board with
            // the same name stays what it is, because its user kept it apart, and no other PC may
            // switch it on.
            let station = self.station.as_ref().map(|s| &s.name);
            let current = self.shared.current().is_some_and(|c| c.id == s.id);
            let fits = |(i, b): (usize, &SavedBoard)| {
                let same = b.station.is_none() && same_name(&b.name, &s.name);
                same && (current && at == Some(i) || b.was_of.is_some() && b.was_of.as_ref() == station)
            };
            if let Some(i) = self.removed.iter().position(|b| b.station == id) {
                let mut b = self.removed.remove(i);
                b.patches.retain(|p| self.still_a_source(p));
                boards.push(SavedBoard { name: s.name.clone(), ..b });
            } else if let Some(i) = boards.iter().enumerate().position(fits) {
                let b = &mut boards[i];
                (b.name, b.station, b.was_of) = (s.name.clone(), id, None);
            } else {
                boards.push(SavedBoard { name: s.name.clone(), station: id, unused: true, ..SavedBoard::default() });
            }
        }
        let shared = &self.shared;
        self.removed.retain(|b| b.station.as_ref().and_then(|id| shared.get(id)).is_some_and(|s| s.standing == Standing::Removed));
        if boards.is_empty() {
            boards = Config::default().boards;
        }
        for i in 0..boards.len() {
            let taken = |n: &str| boards.iter().enumerate().any(|(k, b)| k != i && same_name(&b.name, n));
            if boards[i].station.is_none() && taken(&boards[i].name) {
                let name = &boards[i].name;
                let names = (1..).map(|n| if n == 1 { format!("{name} (this PC)") } else { format!("{name} (this PC {n})") });
                let free = names.into_iter().find(|n| !taken(n)).expect("there are more numbers than boards");
                boards[i].name = free;
            }
        }
        self.boards = boards;
        match at {
            Some(i) => self.board = i,
            None => self.go_home(in_now),
        }
        (at.is_none(), gone)
    }

    /// An input may have been split, or joined again, while the cord was away.
    fn still_a_source(&self, p: &Patch) -> bool {
        let split = |n: &String| self.device(&Source::Capture(n.clone()).key()).split;
        match &p.from {
            Source::Capture(n) => !split(n),
            Source::Left(n) | Source::Right(n) => split(n),
            _ => true,
        }
    }

    /// The station's boards become boards of this PC only. Call while the settings still name the
    /// station: if this PC gets back into it, they are its boards again.
    pub fn part_from_boards(&mut self) {
        self.shared = Shared::default();
        self.removed.clear();
        let name = self.station.as_ref().map(|s| s.name.clone());
        // Never the one in use.
        self.board -= self.boards[..self.board].iter().filter(|b| b.unused).count();
        self.boards.retain(|b| !b.unused);
        for b in self.boards.iter_mut().filter(|b| b.station.is_some()) {
            (b.station, b.was_of) = (None, name.clone());
        }
    }

    /// A name for a board that is not `except`. Err says what is wrong with it.
    pub fn check_name(&self, name: &str, except: Option<usize>) -> Result<String, String> {
        let name = good_name(name);
        if name.is_empty() {
            Err("Give the board a name first.".into())
        } else if self.boards.iter().enumerate().any(|(i, b)| Some(i) != except && same_name(&b.name, &name)) {
            Err(format!("There already is a board called {name}."))
        } else {
            Ok(name)
        }
    }

    pub fn room_for_station_board(&self) -> Result<(), String> {
        if self.station.is_none() {
            Err("This PC is not in a station.".into())
        } else if self.shared.full() {
            Err(format!("The station has {MAX_BOARDS} boards, and that is the most it can have. Delete one first."))
        } else {
            Ok(())
        }
    }

    /// Gives the board in use to the whole station, which goes to it.
    pub fn share_board(&mut self, me: &str) {
        if self.board_now().station.is_some() {
            return;
        }
        let id = format!("{:016x}", random());
        let name = self.board_now().name.clone();
        self.boards[self.board].station = Some(id.clone());
        self.shared.set(&id, &name, Standing::InUse, now_ms());
        self.shared.pick_board(&id, me, now_ms());
        self.settle();
    }

    /// Changes a board of the station for all PCs.
    pub fn set_station_board(&mut self, id: &str, name: &str, standing: Standing) {
        self.shared.set(id, name, standing, now_ms());
        self.settle();
    }

    /// Uses this board. If it is one of the station, the station goes along.
    pub fn use_board(&mut self, i: usize, me: &str) {
        let had = self.patches().clone();
        self.start_using(i.min(self.boards.len() - 1), had);
        if let Some(id) = self.board_now().station.clone() {
            self.shared.pick_board(&id, me, now_ms());
        }
    }

    /// Goes to the station's board without disturbing the others.
    pub fn back_to_station(&mut self) {
        if let Some(id) = self.shared.current().map(|b| b.id.clone()) {
            self.go_to(&id);
        }
    }

    /// Takes the board in use away. One of the station goes on all PCs, and the station goes to the
    /// next one it has.
    pub fn take_board(&mut self, me: &str) -> SavedBoard {
        let b = self.board_now().clone();
        if let Some(id) = &b.station {
            let was_current = self.shared.current().is_some_and(|c| c.id == *id);
            self.shared.set(id, &b.name, Standing::Removed, now_ms());
            let mut others: Vec<_> = self.shared.boards().map(|s| (s.name.to_lowercase(), s.id.clone())).collect();
            others.sort();
            if let Some((_, next)) = others.first().filter(|_| was_current) {
                self.shared.pick_board(next, me, now_ms());
            }
            self.settle();
        } else {
            let had = self.boards.remove(self.board).patches;
            self.go_home(had);
        }
        b
    }
}
