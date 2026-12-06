// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `SENDING ›`: when recordings go online and what stops it now (`SendingView`).
//!
//! One source for the device's big card and the page's settings section: the three moments of transcription
//! and the reasons that hold sending back, found by the conditions the session
//! itself asks (`transcribe::session::holds_back` and the cooldown). The words are here, so the card
//! (`nota_ui::screens::card`) and the page draw the same text.
//!
//! `OutletCard`, `Stamp` and `OutletNote` hold the outlet card's words ; `ConnCard` the data of one
//! connection on the card's connection page and the page's Connections group.

use crate::connect::{Kind, Slot, Status as ConnStatus};
use crate::date::CivilDate;
use crate::format::month_name;
use crate::outlet::answer::{Class, Problem as Refusal};
use crate::outlet::state::{Line, Note, Status};
use crate::params::P_TX_BAT_MIN;
use crate::time::LocalTime;
use crate::transcribe::answer::Problem;
use crate::transcribe::session::SkipReason;

/// The first heading: what the three moments are.
pub const SENT_FOR: &str = "SENT FOR TRANSCRIPTION";
/// After a kept recording, at a wake with waiting memos, during web mode on the home network.
pub const MOMENTS: [&str; 3] = [
    "After a recording",
    "At a wake with memos",
    "In web mode at home",
];
/// The heading of the state while nothing stops sending, and its sentence.
pub const NOW: &str = "NOW";
pub const NOTHING_STOPS: &str = "Nothing stops it.";
/// The heading of the state while something does.
pub const STOPPED_BY: &str = "STOPPED NOW BY";

/// The most reasons at once: `TRANSCRIBE` off, no key, a service problem, no network, a low cell,
/// battery saver and the cooldown.
pub const STOPS_MAX: usize = 7;

/// A time of day as the cooldown's end is shown (`14:47`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hm {
    pub hour: u8,
    pub minute: u8,
}

/// One reason that holds sending back now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    /// `TRANSCRIBE` is off.
    TranscribeOff,
    NoKey,
    /// The service refused the key or the account has no credit.
    Problem(Problem),
    NoNetwork,
    /// The battery is below `P_TX_BAT_MIN`.
    BatteryLow,
    /// Battery saver with the **shown** level (10 % steps).
    Saver(u8),
    /// The last session could not join a moment ago (`P_TX_JOIN_COOLDOWN`); `None`: the end is not
    /// known to the clock.
    Cooldown(Option<Hm>),
}

impl Stop {
    /// The BODY lines of the reason on the card and the page.
    pub fn lines(self) -> Vec<String> {
        let one = |text: &str| vec![text.to_string()];
        match self {
            Stop::TranscribeOff => one("TRANSCRIBE is off"),
            Stop::NoKey => one("No API key"),
            Stop::Problem(Problem::KeyRejected) => one("API key refused"),
            Stop::Problem(Problem::NoCredit) => one("No credit left"),
            Stop::NoNetwork => one("No saved network"),
            Stop::BatteryLow => one(&format!("Battery below {P_TX_BAT_MIN} %")),
            Stop::Saver(percent) => one(&format!("Battery saver ({percent} %)")),
            Stop::Cooldown(Some(Hm { hour, minute })) => vec![
                "No network found,".to_string(),
                format!("tries again at {hour:02}:{minute:02}"),
            ],
            Stop::Cooldown(None) => vec![
                "No network found,".to_string(),
                "tries again later".to_string(),
            ],
        }
    }

    /// The reason a session's skip stands for (`None` for the ones that are no stop of sending:
    /// nothing queued, the hotspot, a session just ending). `shown` is the level on show,
    /// `cooldown_end` the cooldown's end as a time of day.
    pub fn of_skip(
        reason: SkipReason,
        shown: Option<u8>,
        cooldown_end: Option<Hm>,
    ) -> Option<Stop> {
        match reason {
            SkipReason::Off => Some(Stop::TranscribeOff),
            SkipReason::NoKey => Some(Stop::NoKey),
            SkipReason::ServiceProblem(problem) => Some(Stop::Problem(problem)),
            SkipReason::NoNetwork => Some(Stop::NoNetwork),
            SkipReason::BatteryLow => Some(Stop::BatteryLow),
            SkipReason::BatterySaver => shown.map(Stop::Saver),
            SkipReason::Cooldown => Some(Stop::Cooldown(cooldown_end)),
            SkipReason::NothingQueued | SkipReason::Hotspot | SkipReason::Ending => None,
        }
    }
}

/// The reasons that hold sending back now, in the order of the session's conditions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Stops {
    list: [Option<Stop>; STOPS_MAX],
}

impl Stops {
    pub const fn none() -> Stops {
        Stops {
            list: [None; STOPS_MAX],
        }
    }

    /// Adds a reason; a reason beyond [`STOPS_MAX`] cannot happen (every kind is listed once).
    pub fn push(&mut self, stop: Stop) {
        if let Some(slot) = self.list.iter_mut().find(|slot| slot.is_none()) {
            *slot = Some(stop);
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = Stop> + '_ {
        self.list.iter().flatten().copied()
    }

    pub fn is_empty(&self) -> bool {
        self.list[0].is_none()
    }

    /// The BODY lines of every reason in order.
    pub fn lines(&self) -> Vec<String> {
        self.iter().flat_map(Stop::lines).collect()
    }

    /// The reasons of `skips` (in the session's order) with the numbers they show.
    pub fn of_skips(
        skips: impl Iterator<Item = SkipReason>,
        shown: Option<u8>,
        cooldown_end: Option<Hm>,
    ) -> Stops {
        let mut stops = Stops::none();
        for stop in skips.filter_map(|reason| Stop::of_skip(reason, shown, cooldown_end)) {
            stops.push(stop);
        }
        stops
    }
}

// --- the outlet's page -------------------------------

/// The card has three pages: the transcription's, the outlet's and the connections'.
pub const PAGES: usize = 3;
/// The heading of the second page.
pub const OUTLET: &str = "OUTLET";
/// The note of an outlet that is off, and where it is turned on.
pub const TURN_IT_ON: &str = "TURN IT ON";
pub const ON_THE_PAGE: &str = "On the page";
/// The headings of the note: the last delivery, the problem that stopped them, the dropped events.
pub const LAST_DELIVERY: &str = "LAST DELIVERY";
pub const OUTLET_STOPPED_BY: &str = "STOPPED BY";
pub const DROPPED: &str = "DROPPED, OUTBOX FULL";
/// What a stopped delivery waits for.
pub const TEST_ON_THE_PAGE: &str = "Test it on the page";

/// The day of the last delivery in the user's zone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Day {
    Today,
    Yesterday,
    /// Older than yesterday: the date (`21 Oct`).
    On {
        day: u8,
        month: u8,
    },
}

/// When the last delivery happened, as the card says it (`Today 14:32`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stamp {
    pub day: Day,
    pub at: Hm,
}

impl Stamp {
    /// The local time `at` seen from the local time `now`.
    pub fn of(at: &LocalTime, now: &LocalTime) -> Stamp {
        let date = |t: &LocalTime| CivilDate::new(t.year(), t.month(), t.day());
        let days_ago = date(at)
            .zip(date(now))
            .map(|(then, today)| today.days() - then.days());
        let day = match days_ago {
            Some(0) => Day::Today,
            Some(1) => Day::Yesterday,
            _ => Day::On {
                day: at.day(),
                month: at.month(),
            },
        };
        Stamp {
            day,
            at: Hm {
                hour: at.hour(),
                minute: at.minute(),
            },
        }
    }

    /// `Today 14:32`, `Yesterday 09:05`, `21 Oct 18:40`.
    pub fn text(self) -> String {
        let Hm { hour, minute } = self.at;
        match self.day {
            Day::Today => format!("Today {hour:02}:{minute:02}"),
            Day::Yesterday => format!("Yesterday {hour:02}:{minute:02}"),
            Day::On { day, month } => {
                format!("{day:02} {} {hour:02}:{minute:02}", month_name(month))
            }
        }
    }
}

/// What the outlet's page says: the two lines of `OutletState::status` (the page's words too) and
/// the last delivery's time where the zone can make one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutletCard {
    pub status: Status,
    /// The time of [`Note::Last`]; `None` where no local time can be made (the clock or the zone
    /// is not set): the card then leaves the time out.
    pub stamp: Option<Stamp>,
}

/// The note under the rule: a heading and its BODY lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutletNote {
    pub head: &'static str,
    pub lines: Vec<String>,
}

impl OutletCard {
    /// `Off`, `On, nothing waiting`, `On, 12 waiting`.
    pub fn state(&self) -> String {
        match self.status.line {
            Line::Off => "Off".to_string(),
            Line::Idle => "On, nothing waiting".to_string(),
            Line::Waiting(count) => format!("On, {count} waiting"),
        }
    }

    /// The note, if the state has one: an `Off` outlet says where to turn it on; a first start
    /// has nothing to add.
    pub fn note(&self) -> Option<OutletNote> {
        let note = |head, lines: Vec<String>| Some(OutletNote { head, lines });
        let one = |text: &str| vec![text.to_string()];
        match self.status.note {
            Note::None if self.status.line == Line::Off => note(TURN_IT_ON, one(ON_THE_PAGE)),
            Note::None => None,
            Note::Problem(problem) => note(
                OUTLET_STOPPED_BY,
                vec![refusal(problem).to_string(), TEST_ON_THE_PAGE.to_string()],
            ),
            Note::Gap(None) => note(DROPPED, one("Some events")),
            Note::Gap(Some(1)) => note(DROPPED, one("1 event")),
            Note::Gap(Some(count)) => note(DROPPED, vec![format!("{count} events")]),
            Note::Last { class, .. } => note(LAST_DELIVERY, self.last(class)),
        }
    }

    fn last(&self, class: Class) -> Vec<String> {
        let at = self.stamp.map(Stamp::text);
        match (class, at) {
            (Class::Delivered, Some(at)) => vec![at],
            (Class::Delivered, None) => vec!["Delivered".to_string()],
            (Class::TryAgain, Some(at)) => vec![format!("{at} failed,"), "tries again".to_string()],
            (Class::TryAgain, None) => vec!["Failed, tries again".to_string()],
            (Class::Problem(_), Some(at)) => vec![format!("{at} refused")],
            (Class::Problem(_), None) => vec!["Refused".to_string()],
        }
    }
}

/// One connection as the card's connection page and the page's Connections group show it: which row, the provider, the status and the time of the last read in the user's zone. The words are
/// the strings tables' (`nota_ui::strings`), so the card and the page can word the same states.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConnCard {
    pub slot: Slot,
    /// The provider; `None` while the row is not connected.
    pub kind: Option<Kind>,
    pub status: ConnStatus,
    /// The time of `status`'s last read, where the clock and the zone can make a local time (else the card leaves it out).
    pub read: Option<Stamp>,
}

impl ConnCard {
    /// Both rows not connected: a device with no connection.
    pub const NONE: [ConnCard; 2] = [
        ConnCard::not_connected(Slot::Cal),
        ConnCard::not_connected(Slot::Task),
    ];

    pub const fn not_connected(slot: Slot) -> ConnCard {
        ConnCard {
            slot,
            kind: None,
            status: ConnStatus::NOT_CONNECTED,
            read: None,
        }
    }
}

/// The five problems in the card's words.
pub const fn refusal(problem: Refusal) -> &'static str {
    match problem {
        Refusal::Token => "Token refused",
        Refusal::NotFound => "URL not found",
        Refusal::Certificate => "Certificate refused",
        Refusal::TooLarge => "Request too large",
        Refusal::Unreadable => "Answer unreadable",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_approved_lines() {
        let at = Some(Hm {
            hour: 14,
            minute: 47,
        });
        assert_eq!(Stop::TranscribeOff.lines(), ["TRANSCRIBE is off"]);
        assert_eq!(Stop::NoKey.lines(), ["No API key"]);
        assert_eq!(Stop::NoNetwork.lines(), ["No saved network"]);
        assert_eq!(Stop::BatteryLow.lines(), ["Battery below 15 %"]);
        assert_eq!(Stop::Saver(20).lines(), ["Battery saver (20 %)"]);
        assert_eq!(
            Stop::Cooldown(at).lines(),
            ["No network found,", "tries again at 14:47"]
        );
    }

    #[test]
    fn a_cooldown_minute_is_padded() {
        let at = Some(Hm { hour: 7, minute: 5 });
        assert_eq!(Stop::Cooldown(at).lines()[1], "tries again at 07:05");
    }

    #[test]
    fn the_skips_that_are_no_stop_are_dropped() {
        let skips = [
            SkipReason::NothingQueued,
            SkipReason::Hotspot,
            SkipReason::Ending,
        ];
        assert!(Stops::of_skips(skips.into_iter(), Some(20), None).is_empty());
    }

    #[test]
    fn saver_needs_a_shown_level_and_keeps_the_order() {
        let skips = [SkipReason::BatteryLow, SkipReason::BatterySaver];
        let stops = Stops::of_skips(skips.into_iter(), Some(10), None);
        assert_eq!(
            stops.iter().collect::<Vec<_>>(),
            [Stop::BatteryLow, Stop::Saver(10)]
        );
        assert_eq!(
            Stops::of_skips([SkipReason::BatterySaver].into_iter(), None, None),
            Stops::none()
        );
    }

    #[test]
    fn every_kind_fits() {
        let mut stops = Stops::none();
        for stop in [
            Stop::TranscribeOff,
            Stop::NoKey,
            Stop::Problem(Problem::NoCredit),
            Stop::NoNetwork,
            Stop::BatteryLow,
            Stop::Saver(20),
            Stop::Cooldown(None),
        ] {
            stops.push(stop);
        }
        assert_eq!(stops.iter().count(), STOPS_MAX);
    }
}
