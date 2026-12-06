// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The one fixed sample data set behind the `placeholders` feature: the memos and tags
//! that the placeholders still stand in for, which the goldens read. The tasks, events, projects,
//! Processing and Home's numbers are real now, so their samples are gone. Pure constants, English, no personal data (an invented week of an
//! invented person). Nothing here is ever written to the card, the settings or a log;
//! the module does not exist without the feature.
//!
//! The sample memos are numbered from [`FIRST_NUMBER`] (9001). That is above any memo count a
//! user is likely to reach, not above every id a card can hold (`RecordingId::MAX` is
//! 9 999 999): the proof that no sample memo reaches the list is by construction (a sample
//! `Memo` is its own type and never a `RecordingId`, the simulator's `World` run checks the list).

use crate::time::{LocalTime, Weekday};

/// The year of the sample week.
pub const YEAR: u16 = 2026;

/// The sample's "today", the reference day of the designs: Thursday 22 October 2026.
pub const TODAY: LocalTime = at(10, 22, 0, 0);

/// The weekday of [`TODAY`].
pub const TODAY_WEEKDAY: Weekday = Weekday::Thu;

/// The number of the first sample memo; the others follow without a gap.
pub const FIRST_NUMBER: u32 = 9001;

/// The five tags (lowercase, as the page's chips show them).
pub const TAGS: [&str; 5] = ["work", "home", "idea", "call", "travel"];

const fn at(month: u8, day: u8, hour: u8, minute: u8) -> LocalTime {
    match LocalTime::new(YEAR, month, day, hour, minute, 0) {
        Some(t) => t,
        None => unreachable!(),
    }
}

/// A memo with everything a later feature would attach to a recording.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Memo {
    pub number: u32,
    /// At most `P_TITLE_MAX` characters.
    pub title: &'static str,
    pub recorded: LocalTime,
    pub length_secs: u32,
    /// Still being processed: the hatched square in the list, an empty summary.
    pub processing: bool,
    /// Each one of [`TAGS`].
    pub tags: &'static [&'static str],
    /// At most `P_BULLETS_MAX` bullets of at most `P_BULLET_MAX` characters.
    pub summary: &'static [&'static str],
    /// Tasks extracted from it (the `n TASKS` pill).
    pub tasks: u8,
    /// Events extracted from it (the `n EVENTS` pill).
    pub events: u8,
}

pub const MEMOS: [Memo; 8] = [
    Memo {
        number: FIRST_NUMBER,
        title: "Kitchen tap leaking",
        recorded: at(10, 19, 8, 14),
        length_secs: 112,
        processing: false,
        tags: &["home"],
        summary: &[
            "Drip under the sink since Sunday",
            "Call the plumber before Friday",
            "Check the warranty folder first",
        ],
        tasks: 2,
        events: 0,
    },
    Memo {
        number: FIRST_NUMBER + 1,
        title: "Sprint review notes",
        recorded: at(10, 20, 10, 5),
        length_secs: 276,
        processing: false,
        tags: &["work"],
        summary: &[
            "Demo went well, two export bugs",
            "Ship the export fix by Thursday",
            "Next review moved to Wednesday",
        ],
        tasks: 1,
        events: 1,
    },
    Memo {
        number: FIRST_NUMBER + 2,
        title: "Idea: morning pages",
        recorded: at(10, 20, 22, 41),
        length_secs: 58,
        processing: false,
        tags: &["idea"],
        summary: &[
            "Record three minutes daily",
            "Summaries become a weekly digest",
        ],
        tasks: 0,
        events: 0,
    },
    Memo {
        number: FIRST_NUMBER + 3,
        title: "Call with the landlord",
        recorded: at(10, 21, 13, 20),
        length_secs: 372,
        processing: false,
        tags: &["call", "home"],
        summary: &[
            "Heating check is in November",
            "Rent reminder is due this week",
        ],
        tasks: 1,
        events: 1,
    },
    Memo {
        number: FIRST_NUMBER + 4,
        title: "Train to the coast",
        recorded: at(10, 21, 18, 47),
        length_secs: 125,
        processing: false,
        tags: &["travel"],
        summary: &[
            "Out Saturday, back Sunday night",
            "Book the seats tonight",
            "Pack the rain jacket",
        ],
        tasks: 2,
        events: 0,
    },
    Memo {
        number: FIRST_NUMBER + 5,
        title: "Groceries for the week",
        recorded: at(10, 22, 7, 58),
        length_secs: 41,
        processing: false,
        tags: &["home"],
        summary: &[
            "Oats, apples, coffee and rice",
            "Something for the Friday dinner",
        ],
        tasks: 0,
        events: 1,
    },
    Memo {
        number: FIRST_NUMBER + 6,
        title: "Dentist follow-up",
        recorded: at(10, 22, 12, 30),
        length_secs: 75,
        processing: false,
        tags: &["call"],
        summary: &[
            "Follow-up offered this afternoon",
            "Ask about the invoice from May",
        ],
        tasks: 0,
        events: 1,
    },
    Memo {
        number: FIRST_NUMBER + 7,
        title: "Thoughts on the talk",
        recorded: at(10, 22, 14, 32),
        length_secs: 161,
        processing: true,
        tags: &["work", "idea"],
        summary: &[],
        tasks: 0,
        events: 0,
    },
];

/// The sample memo with that number.
pub fn memo(number: u32) -> Option<&'static Memo> {
    MEMOS.iter().find(|m| m.number == number)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::params::{P_BULLETS_MAX, P_BULLET_MAX, P_TITLE_MAX};
    use crate::recording::RecordingId;

    fn every_text() -> Vec<&'static str> {
        let mut texts: Vec<&str> = Vec::new();
        for m in &MEMOS {
            texts.push(m.title);
            texts.extend(m.summary);
            texts.extend(m.tags);
        }
        texts.extend(TAGS);
        texts
    }

    #[test]
    fn the_set_has_the_sizes_of_the_plan() {
        assert_eq!(MEMOS.len(), 8);
        assert_eq!(TAGS.len(), 5);
        assert_eq!(MEMOS.iter().filter(|m| m.processing).count(), 1);
    }

    #[test]
    fn numbers_run_from_9001_and_stay_within_the_memo_number_range() {
        assert_eq!(FIRST_NUMBER, 9001);
        for (i, m) in MEMOS.iter().enumerate() {
            assert_eq!(m.number, FIRST_NUMBER + i as u32);
            assert!(m.number <= RecordingId::MAX);
        }
        assert_eq!(
            memo(FIRST_NUMBER).map(|m| m.title),
            Some("Kitchen tap leaking")
        );
        assert_eq!(memo(FIRST_NUMBER - 1), None);
        assert_eq!(memo(FIRST_NUMBER + 8), None);
    }

    #[test]
    fn every_string_fits_its_limit() {
        for m in &MEMOS {
            assert!(m.title.chars().count() <= P_TITLE_MAX, "{}", m.title);
            assert!(m.summary.len() <= P_BULLETS_MAX, "{}", m.title);
            for bullet in m.summary {
                assert!(bullet.chars().count() <= P_BULLET_MAX, "{bullet}");
            }
            assert_eq!(m.summary.is_empty(), m.processing, "{}", m.title);
        }
    }

    #[test]
    fn every_text_is_plain_english_without_personal_data() {
        for text in every_text() {
            assert!(text.is_ascii(), "{text}");
            assert!(!text.is_empty() && text.trim() == text, "{text:?}");
            assert!(!text.contains('@') && !text.contains("http"), "{text}");
            let digits = text.chars().filter(char::is_ascii_digit).count();
            assert_eq!(
                digits, 0,
                "no numbers that could be a phone or a code: {text}"
            );
        }
    }

    #[test]
    fn tags_are_distinct_lowercase_and_all_used() {
        for tag in TAGS {
            assert_eq!(tag, tag.to_ascii_lowercase());
            assert!(MEMOS.iter().any(|m| m.tags.contains(&tag)), "{tag} unused");
        }
        let mut sorted = TAGS.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), TAGS.len());
        for m in &MEMOS {
            assert!(!m.tags.is_empty(), "{}", m.title);
            for tag in m.tags {
                assert!(TAGS.contains(tag), "{tag} is not a sample tag");
            }
        }
    }

    #[test]
    fn memos_are_recorded_in_number_order_within_the_sample_week() {
        let monday = at(10, 19, 0, 0);
        assert_eq!(monday.weekday(), Weekday::Mon);
        assert_eq!(TODAY.weekday(), TODAY_WEEKDAY);
        for pair in MEMOS.windows(2) {
            assert!(pair[0].recorded < pair[1].recorded, "{}", pair[1].title);
        }
        for m in &MEMOS {
            assert!(
                m.recorded >= monday && m.recorded < at(10, 23, 0, 0),
                "{}",
                m.title
            );
            assert!(m.length_secs > 0 && m.length_secs < 3600);
        }
    }
}
