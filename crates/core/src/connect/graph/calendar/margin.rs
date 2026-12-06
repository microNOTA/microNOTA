// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The events a window read saw beyond the window: [`Margin`] keeps their ids with the day they start, so the read that
//! finds the window has reached them fetches exactly those and no others.
//!
//! The card holds a margin as text, `YYYY-MM-DD <id>` per event (an id has no space), at most `MARGIN_MAX` of them each at
//! most `ID_MAX` bytes. A margin that cannot keep an event (full, or an id too long to fit) says so ([`Margin::lossy`]) and
//! the read then asks the next one to start the delta again, which lists everything in reach once more.

use crate::connect::{ID_MAX, MARGIN_MAX};
use crate::date::CivilDate;

/// The ids beyond the window, nearest day first.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Margin {
    entries: Vec<(CivilDate, String)>,
    lossy: bool,
}

/// `YYYY-MM-DD ` before the id.
const PREFIX: usize = 11;

impl Margin {
    /// The margin the card holds. A line that does not read is dropped and makes the margin lossy.
    pub fn load(lines: &[String]) -> Margin {
        let mut margin = Margin::default();
        for line in lines {
            match line
                .split_once(' ')
                .and_then(|(day, id)| Some((CivilDate::parse(day)?, id)))
                .filter(|(_, id)| !id.is_empty())
            {
                Some((day, id)) => margin.keep(day, id),
                None => margin.lossy = true,
            }
        }
        margin
    }

    /// Keeps `id` for the day it starts, in place of an older entry of the same id. The farthest goes when the margin is
    /// full.
    pub fn keep(&mut self, day: CivilDate, id: &str) {
        self.drop_id(id);
        if id.len() + PREFIX > ID_MAX {
            self.lossy = true;
            return;
        }
        let at = self.entries.partition_point(|(d, _)| *d <= day);
        self.entries.insert(at, (day, id.to_owned()));
        if self.entries.len() > MARGIN_MAX {
            self.entries.pop();
            self.lossy = true;
        }
    }

    pub fn drop_id(&mut self, id: &str) {
        self.entries.retain(|(_, held)| held != id);
    }

    /// The ids that start on or before `to`, at most `max`, nearest first.
    pub fn due(&self, to: CivilDate, max: usize) -> Vec<String> {
        self.entries
            .iter()
            .take_while(|(day, _)| *day <= to)
            .take(max)
            .map(|(_, id)| id.clone())
            .collect()
    }

    pub fn contains(&self, id: &str) -> bool {
        self.entries.iter().any(|(_, held)| held == id)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Something was not kept: the delta must start again.
    pub fn lossy(&self) -> bool {
        self.lossy
    }

    /// The lines for the card.
    pub fn lines(&self) -> Vec<String> {
        self.entries
            .iter()
            .map(|(day, id)| format!("{day} {id}"))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(n: u8) -> CivilDate {
        CivilDate::new(2027, 3, n).unwrap()
    }

    #[test]
    fn the_nearest_day_comes_first_and_an_id_keeps_one_line() {
        let mut m = Margin::default();
        m.keep(day(9), "c");
        m.keep(day(2), "a");
        m.keep(day(5), "b");
        m.keep(day(7), "a");
        assert_eq!(m.lines(), ["2027-03-05 b", "2027-03-07 a", "2027-03-09 c"]);
        assert!(!m.lossy());
    }

    #[test]
    fn only_the_ids_the_window_has_reached_are_due_the_edge_day_included() {
        let mut m = Margin::default();
        for (n, id) in [(2, "a"), (3, "b"), (4, "c"), (4, "d"), (5, "e")] {
            m.keep(day(n), id);
        }
        assert_eq!(m.due(day(1), 10), Vec::<String>::new());
        assert_eq!(m.due(day(3), 10), ["a", "b"]);
        assert_eq!(m.due(day(4), 10), ["a", "b", "c", "d"]);
        assert_eq!(m.due(day(4), 3), ["a", "b", "c"]);
        assert!(m.contains("e"));
        m.drop_id("e");
        assert!(!m.contains("e"));
    }

    #[test]
    fn lines_load_back_and_a_line_that_does_not_read_is_noticed() {
        let lines = vec!["2027-03-05 b".to_owned(), "2027-03-02 a".to_owned()];
        let m = Margin::load(&lines);
        assert_eq!(m.lines(), ["2027-03-02 a", "2027-03-05 b"]);
        assert!(!m.lossy());
        for bad in ["nodate", "2027-13-01 x", "2027-03-01 ", "x 2027-03-01"] {
            assert!(Margin::load(&[bad.to_owned()]).lossy(), "{bad}");
        }
    }

    #[test]
    fn a_full_margin_drops_the_farthest_and_says_so() {
        let mut m = Margin::default();
        for n in 0..MARGIN_MAX {
            m.keep(day(1 + u8::try_from(n % 20).unwrap()), &format!("id{n}"));
        }
        assert!(!m.lossy());
        m.keep(day(1), "near");
        assert!(m.lossy());
        assert_eq!(m.len(), MARGIN_MAX);
        assert!(m.contains("near"));
        assert!(m.lines().iter().all(|l| l.len() <= ID_MAX));
    }
}
