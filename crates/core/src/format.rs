// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Text the screens and the page show for dates, times, lengths, counts and memo names.
//! English only, no locale. The forms: dates as
//! `22 Oct`, weekdays as `Thu`, `Thu 22 Oct 14:32` in one line, times `HH:MM`, durations `MM:SS`
//! (`H:MM:SS` from an hour), compact counts (`047`, `2/5`, `3 TASKS`, `999+`), the memo name
//! `Memo 048`. The old forms (`Oct 17 14:32`, `m:ss`, `Rec #42`, `3 of 12`) went with their
//! last user, the page; `is_plausible_time` and `recorded_local` decide whether a
//! timestamp is a date at all. The transcription forms: the glyph's capped count `99+`, the
//! key state words and the status words of the memo detail.

use crate::date::CivilDate;
use crate::organise::answer::OrgReason;
use crate::params::P_RTC_YEAR;
use crate::recording::RecordingId;
use crate::settings::KeyState;
use crate::time::{LocalTime, UnixSecs, Weekday};
use crate::transcribe::answer::{Class, Reach};
use crate::transcribe::state::{MemoState, Reason};
use crate::tz::{unix_from_civil, TzRule};

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

const WEEKDAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

/// Longest length shown, `99:59:59`; anything longer is shown as this.
pub const MAX_LENGTH_SECS: u64 = 99 * 3600 + 59 * 60 + 59;

/// Largest count shown as a number; a larger count is `COUNT_OVER` (counts are
/// compact; a memo *number* is never capped, see [`fmt_number`]).
pub const COUNT_MAX: u32 = 999;

/// What a count above [`COUNT_MAX`] shows as.
pub const COUNT_OVER: &str = "999+";

/// The two lines Home and Standby show when the clock is not set.
pub const CLOCK_NOT_SET: (&str, &str) = ("Clock", "not set");

/// The three letters of a weekday, `Thu`.
pub fn weekday_name(day: Weekday) -> &'static str {
    WEEKDAYS[day.index()]
}

/// The three letters of a month (1 = `Jan`); anything else is `?`, which every face can draw.
pub fn month_name(month: u8) -> &'static str {
    MONTHS
        .get(usize::from(month.wrapping_sub(1)))
        .map_or("?", |m| m)
}

/// `22 Oct`: the day zero-padded to two digits and the month. Always 6 characters.
pub fn fmt_day(t: &LocalTime) -> String {
    format!("{:02} {}", t.day(), month_name(t.month()))
}

/// `Thu`.
pub fn fmt_weekday(t: &LocalTime) -> &'static str {
    weekday_name(t.weekday())
}

/// `Thu 22 Oct`: the weekday and the day in one line (the calendar header). Always 10 characters.
pub fn fmt_weekday_day(t: &LocalTime) -> String {
    format!("{} {}", fmt_weekday(t), fmt_day(t))
}

/// `14:32`: the 24-hour clock, zero-padded. Always 5 characters.
pub fn fmt_clock(t: &LocalTime) -> String {
    format!("{:02}:{:02}", t.hour(), t.minute())
}

/// `16:30`: a time of day given in minutes since midnight (the sample events, the Standby's next
/// event line). Minutes past a day wrap. Always 5 characters.
pub fn fmt_minutes(minutes: u16) -> String {
    let minutes = minutes % (24 * 60);
    format!("{:02}:{:02}", minutes / 60, minutes % 60)
}

/// `19-25 Oct`, or `28 Sep-4 Oct` across two months: the Calendar's week view names the week by
/// its first and last date (the panel's faces have no dash).
pub fn fmt_week(first: CivilDate, last: CivilDate) -> String {
    if first.month() == last.month() {
        format!(
            "{}-{} {}",
            first.day(),
            last.day(),
            month_name(last.month())
        )
    } else {
        format!(
            "{} {}-{} {}",
            first.day(),
            month_name(first.month()),
            last.day(),
            month_name(last.month())
        )
    }
}

/// `Oct 2026`: the Calendar's month view names the month by its form alone.
pub fn fmt_month_year(date: CivilDate) -> String {
    format!("{} {}", month_name(date.month()), date.year())
}

/// `Thu 14:00`: a weekday and a time of day in minutes (the workbench's event rows).
/// Always 9 characters.
pub fn fmt_weekday_minutes(day: Weekday, minutes: u16) -> String {
    format!("{} {}", weekday_name(day), fmt_minutes(minutes))
}

/// `Thu 22 Oct 14:32`: the list row and calendar form. Always 16 characters.
pub fn fmt_date_time(t: &LocalTime) -> String {
    format!("{} {}", fmt_weekday_day(t), fmt_clock(t))
}

/// `22 Oct 14:32`: the row form without the weekday, for a list page whose rows would not
/// hold it. Always 12 characters.
pub fn fmt_day_time(t: &LocalTime) -> String {
    format!("{} {}", fmt_day(t), fmt_clock(t))
}

/// `MM:SS` below an hour (`02:41`), `H:MM:SS` from an hour on; at most `99:59:59` (8 characters).
pub fn fmt_duration(secs: u64) -> String {
    let secs = secs.min(MAX_LENGTH_SECS);
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

/// What a memo made, as the second delete question names it: `2 tasks, 1 event`, `1 task`;
/// a kind with none is left out.
pub fn fmt_items(tasks: u16, events: u16) -> String {
    let part = |n: u16, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    match (tasks, events) {
        (0, 0) => String::new(),
        (t, 0) => part(t, "task", "tasks"),
        (0, e) => part(e, "event", "events"),
        (t, e) => format!(
            "{}, {}",
            part(t, "task", "tasks"),
            part(e, "event", "events")
        ),
    }
}

/// The second delete question: `Also delete 2 tasks, 1 event?` for the prefix `Also delete`.
pub fn fmt_items_question(prefix: &str, tasks: u16, events: u16) -> String {
    format!("{prefix} {}?", fmt_items(tasks, events))
}

/// A memo number, `047`: at least three digits, zero-padded, never capped (`1027`, up to the
/// seven digits of `RecordingId::MAX`).
pub fn fmt_number(n: u32) -> String {
    format!("{n:03}")
}

/// The number on a list row: [`fmt_number`] up to three digits, from 1 000 on `..`
/// and the last two digits (`..27` for 1027, `..99` for 9999999), at most [`SHORT_NUMBER_CHARS`]
/// characters; the row's title names the whole number.
pub fn fmt_number_short(n: u32) -> String {
    if n < 1000 {
        fmt_number(n)
    } else {
        format!("..{:02}", n % 100)
    }
}

/// The widest [`fmt_number_short`].
pub const SHORT_NUMBER_CHARS: usize = 4;

/// The number of a Menu entry, `01`: two digits, zero-padded.
pub fn fmt_entry_number(n: u32) -> String {
    format!("{n:02}")
}

/// A count, `0` … `999`, and `999+` above [`COUNT_MAX`] (at most 4 characters).
pub fn fmt_count(n: u32) -> String {
    if n > COUNT_MAX {
        COUNT_OVER.to_string()
    } else {
        n.to_string()
    }
}

/// `2/5`: a part of a total, each as a count.
pub fn fmt_ratio(part: u32, total: u32) -> String {
    format!("{}/{}", fmt_count(part), fmt_count(total))
}

/// `3 TASKS`: a count and the caller's word (the word comes from the string table, uppercase on
/// the device; it is not inflected, `1 EVENTS`).
pub fn fmt_counted(n: u32, word: &str) -> String {
    format!("{} {word}", fmt_count(n))
}

/// The title a memo has until a feature gives it one: `Memo 048`.
pub fn fmt_memo_title(id: RecordingId) -> String {
    format!("Memo {}", fmt_number(id.number()))
}

/// The two date lines of Home and Standby: `22 Oct` over `Thu`, or `Clock` over `not set` when
/// the clock is not set.
pub fn date_lines(t: Option<&LocalTime>) -> (String, String) {
    match t {
        Some(t) => (fmt_day(t), fmt_weekday(t).to_string()),
        None => (CLOCK_NOT_SET.0.to_string(), CLOCK_NOT_SET.1.to_string()),
    }
}

/// `Thu 22 Oct 14:32` for a recording with a plausible timestamp, `None` when the clock was
/// not set at the capture (the row then shows the number only).
pub fn fmt_recorded(recorded_at: Option<UnixSecs>, tz: &TzRule) -> Option<String> {
    recorded_local(recorded_at, tz).map(|local| fmt_date_time(&local))
}

/// A count that stops at `max`: `3`, and `99+` for 100 and more with `max` 99 (the transcription
/// glyph's number, `P_TX_COUNT_MAX`).
pub fn fmt_count_capped(n: u32, max: u8) -> String {
    if n > u32::from(max) {
        format!("{max}+")
    } else {
        n.to_string()
    }
}

/// The value of the `API KEY` row and of the page's key state.
pub fn fmt_key_state(state: KeyState) -> &'static str {
    match state {
        KeyState::NotSet => "NOT SET",
        KeyState::Set => "SET",
        KeyState::Rejected => "REJECTED",
        KeyState::NoCredit => "NO CREDIT",
    }
}

/// What the device says about a memo's transcription or organising instead of a transcript.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusWord {
    NotTranscribed,
    WaitingForWifi,
    /// A queued memo whose last try failed for a reason the memo carries:
    /// [`StatusWord::queued`] makes it; the network kinds stay [`StatusWord::WaitingForWifi`].
    WillRetry(Class),
    /// A queued memo that battery saver holds back.
    WaitingForSaver,
    Transcribing,
    Done,
    NoSpeech,
    Failed(Reason),
    /// The memo was set aside after failed sessions: the device says `Set
    /// aside` and the reason in words on two lines.
    SetAside(Reason),
    /// The organising of the memo failed for good (the memo detail says why).
    OrganiseFailed(OrgReason),
    /// The organising of the memo was set aside: [`StatusWord::organise`] makes it.
    OrganiseSetAside(OrgReason),
    /// The transcript cannot be read from the card.
    CardError,
    /// The summary card of a memo with no result.
    NotOrganised,
    WaitingForTranscript,
    Organising,
    /// A result with nothing in its summary, tags or people.
    NoSummary,
}

impl StatusWord {
    /// The word of a memo state on the memo detail: *queued* waits for Wi-Fi, *working* is being
    /// transcribed (the detail does not tell connecting from sending).
    pub fn of(state: MemoState) -> StatusWord {
        match state {
            MemoState::NotQueued => StatusWord::NotTranscribed,
            MemoState::Queued => StatusWord::WaitingForWifi,
            MemoState::Working => StatusWord::Transcribing,
            MemoState::Done => StatusWord::Done,
            MemoState::NoSpeech => StatusWord::NoSpeech,
            MemoState::Failed(reason) => StatusWord::Failed(reason),
            MemoState::SetAside(reason) => StatusWord::SetAside(reason),
        }
    }

    /// The word of a queued memo (either step): `Will retry` and why when its failed try left a
    /// class that is not the network (the memo was reached or answered), else `Waiting for Wi-Fi`,
    /// which is what a memo not tried yet and one the network failed wait for.
    pub fn queued(why: Option<Class>) -> StatusWord {
        StatusWord::retry_reason(why).map_or(StatusWord::WaitingForWifi, StatusWord::WillRetry)
    }

    /// `why` when it is a reason to say (the service was reached or answered), `None` for no class
    /// and for the network kinds that never reached it.
    pub fn retry_reason(why: Option<Class>) -> Option<Class> {
        why.filter(|class| !matches!(class, Class::Net(kind) if kind.reach() == Reach::Unreached))
    }

    /// The word of a memo's organising that ended in `reason`: a transient class is a memo set aside.
    pub fn organise(reason: OrgReason) -> StatusWord {
        match reason {
            OrgReason::Transient(_) => StatusWord::OrganiseSetAside(reason),
            _ => StatusWord::OrganiseFailed(reason),
        }
    }

    /// Whether the word is a memo set aside (the device then offers `RETRY`).
    pub const fn is_set_aside(self) -> bool {
        matches!(
            self,
            StatusWord::SetAside(_) | StatusWord::OrganiseSetAside(_)
        )
    }

    fn plain(self) -> &'static str {
        match self {
            StatusWord::NotTranscribed => "Not transcribed",
            StatusWord::WaitingForWifi => "Waiting for Wi-Fi",
            StatusWord::WillRetry(_) => "Will retry",
            StatusWord::WaitingForSaver => "Waiting: battery saver",
            StatusWord::Transcribing => "Transcribing",
            StatusWord::Done => "Done",
            StatusWord::NoSpeech => "No speech",
            StatusWord::Failed(_) | StatusWord::OrganiseFailed(_) => "Failed",
            StatusWord::SetAside(_) | StatusWord::OrganiseSetAside(_) => "Set aside",
            StatusWord::CardError => "Card error",
            StatusWord::NotOrganised => "Not organised",
            StatusWord::WaitingForTranscript => "Waiting for the transcript",
            StatusWord::Organising => "Organising",
            StatusWord::NoSummary => "No summary",
        }
    }
}

/// The memo detail's words: `Failed: Rejected audio` for a failure.
pub fn fmt_status_word(word: StatusWord) -> String {
    match word {
        StatusWord::Failed(reason) => format!("{}: {reason}", word.plain()),
        StatusWord::OrganiseFailed(reason) | StatusWord::OrganiseSetAside(reason) => {
            format!("{}: {}", word.plain(), reason.as_str())
        }
        StatusWord::SetAside(reason) => format!("{}: {reason}", word.plain()),
        StatusWord::WillRetry(class) => format!("{}: {class}", word.plain()),
        _ => word.plain().to_string(),
    }
}

/// Whether a file-system timestamp can be a real recording time: from the start of the first
/// plausible year (`P_RTC_YEAR`) to the end of the last. Anything else, such as the FAT default of
/// 1980, means the date is unknown.
pub fn is_plausible_time(t: UnixSecs) -> bool {
    let from = unix_from_civil(&civil(P_RTC_YEAR.0, 1, 1));
    let to = unix_from_civil(&civil(P_RTC_YEAR.1, 12, 31));
    t >= from && t.get() < to.get() + 86_400
}

fn civil(year: u16, month: u8, day: u8) -> LocalTime {
    LocalTime::new(year, month, day, 0, 0, 0).unwrap_or_else(|| unreachable!("fixed valid date"))
}

/// The local date and time of a recording, `None` when there is no plausible timestamp (the
/// clock was not set when it was made).
pub fn recorded_local(recorded_at: Option<UnixSecs>, tz: &TzRule) -> Option<LocalTime> {
    recorded_at
        .filter(|&t| is_plausible_time(t))
        .and_then(|t| tz.local_from_utc(t))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tz;
    use proptest::prelude::*;

    #[test]
    fn what_a_memo_made_is_named_with_the_right_plural() {
        assert_eq!(fmt_items(2, 1), "2 tasks, 1 event");
        assert_eq!(fmt_items(1, 3), "1 task, 3 events");
        assert_eq!(fmt_items(1, 0), "1 task");
        assert_eq!(fmt_items(0, 2), "2 events");
        assert_eq!(
            fmt_items_question("Also delete", 2, 1),
            "Also delete 2 tasks, 1 event?"
        );
    }

    /// A failed organising reads like a failed transcription, the reason after a colon.
    #[test]
    fn a_failed_organising_names_its_reason() {
        let failed = StatusWord::OrganiseFailed(OrgReason::TooLong);
        assert_eq!(fmt_status_word(failed), "Failed: Too long");
        let full = StatusWord::OrganiseFailed(OrgReason::AgendaFull);
        assert_eq!(fmt_status_word(full), "Failed: Agenda full");
    }

    fn local(y: u16, mo: u8, d: u8, h: u8, mi: u8, s: u8) -> LocalTime {
        LocalTime::new(y, mo, d, h, mi, s).expect("valid test date")
    }

    fn utc(y: u16, mo: u8, d: u8, h: u8, mi: u8, s: u8) -> UnixSecs {
        unix_from_civil(&local(y, mo, d, h, mi, s))
    }

    fn id(n: u32) -> RecordingId {
        RecordingId::new(n).expect("valid id")
    }

    #[test]
    fn the_glyph_count_stops_at_the_cap() {
        let max = crate::params::P_TX_COUNT_MAX;
        let shown: Vec<String> = [0, 1, 3, 98, 99, 100, 1_000, u32::MAX]
            .into_iter()
            .map(|n| fmt_count_capped(n, max))
            .collect();
        assert_eq!(shown, ["0", "1", "3", "98", "99", "99+", "99+", "99+"]);
        assert_eq!(fmt_count_capped(9, 9), "9");
        assert_eq!(fmt_count_capped(10, 9), "9+");
        assert_eq!(fmt_count_capped(255, 255), "255");
    }

    #[test]
    fn the_key_states_are_the_four_words_of_the_row() {
        let words: Vec<&str> = [
            KeyState::NotSet,
            KeyState::Set,
            KeyState::Rejected,
            KeyState::NoCredit,
        ]
        .into_iter()
        .map(fmt_key_state)
        .collect();
        assert_eq!(words, ["NOT SET", "SET", "REJECTED", "NO CREDIT"]);
    }

    #[test]
    fn a_memo_state_has_its_detail_words() {
        use crate::transcribe::state::MemoState::{
            Done, Failed, NoSpeech, NotQueued, Queued, Working,
        };
        let words: Vec<String> = [
            NotQueued,
            Queued,
            Working,
            Done,
            NoSpeech,
            Failed(Reason::RejectedAudio),
            Failed(Reason::service("Invalid_Value")),
        ]
        .into_iter()
        .map(|state| fmt_status_word(StatusWord::of(state)))
        .collect();
        assert_eq!(
            words,
            [
                "Not transcribed",
                "Waiting for Wi-Fi",
                "Transcribing",
                "Done",
                "No speech",
                "Failed: Rejected audio",
                "Failed: invalid_value",
            ]
        );
    }

    #[test]
    fn a_queued_memo_says_why_it_will_retry_unless_the_network_failed() {
        use crate::transcribe::answer::{Class, NetKind};
        let words = |why| fmt_status_word(StatusWord::queued(why));
        assert_eq!(words(None), "Waiting for Wi-Fi", "not tried yet");
        for kind in [
            NetKind::Dns,
            NetKind::Connect,
            NetKind::Tls,
            NetKind::CertTime,
        ] {
            assert_eq!(
                words(Some(Class::Net(kind))),
                "Waiting for Wi-Fi",
                "{kind:?}"
            );
        }
        assert_eq!(
            words(Some(Class::Incomplete)),
            "Will retry: incomplete",
            "an incomplete answer is retried"
        );
        assert_eq!(words(Some(Class::http(503))), "Will retry: http-503");
        assert_eq!(
            words(Some(Class::Net(NetKind::Timeout))),
            "Will retry: net-timeout"
        );
        assert!(!StatusWord::queued(Some(Class::Incomplete)).is_set_aside());
    }

    #[test]
    fn a_set_aside_memo_says_so_in_both_steps() {
        use crate::organise::answer::OrgReason;
        use crate::transcribe::answer::{Class, NetKind};
        let class = Class::Net(NetKind::Timeout);
        let tx = StatusWord::of(MemoState::SetAside(Reason::Transient(class)));
        assert_eq!(fmt_status_word(tx), "Set aside: net-timeout");
        assert!(tx.is_set_aside());
        let org = StatusWord::organise(OrgReason::Transient(class));
        assert_eq!(fmt_status_word(org), "Set aside: net-timeout");
        assert!(org.is_set_aside());
        let failed = StatusWord::organise(OrgReason::Refused);
        assert_eq!(failed, StatusWord::OrganiseFailed(OrgReason::Refused));
        assert!(!failed.is_set_aside());
        assert!(!StatusWord::of(MemoState::Failed(Reason::BadAnswer)).is_set_aside());
    }

    #[test]
    fn every_status_word_fits_a_detail_line() {
        // The longest the device can show: `Failed: ` and the longest reason (K_TX_REASON_MAX).
        let longest = Reason::service(&"x".repeat(100));
        assert_eq!(longest.as_str().len(), crate::params::K_TX_REASON_MAX);
        assert_eq!(
            fmt_status_word(StatusWord::Failed(longest)).len(),
            "Failed: ".len() + crate::params::K_TX_REASON_MAX
        );
    }

    #[test]
    fn the_row_form_without_the_weekday_is_the_date_time_minus_its_first_word() {
        for (y, mo, d, h, mi) in [
            (2026, 10, 22, 14, 32),
            (2025, 1, 7, 0, 5),
            (2024, 2, 29, 23, 59),
        ] {
            let t = local(y, mo, d, h, mi, 0);
            let short = fmt_day_time(&t);
            assert_eq!(short.len(), 12);
            assert_eq!(fmt_date_time(&t)[4..], short);
        }
        assert_eq!(
            fmt_day_time(&local(2026, 10, 22, 14, 32, 0)),
            "22 Oct 14:32"
        );
    }

    #[test]
    fn minutes_since_midnight_read_as_a_clock_and_wrap_past_a_day() {
        assert_eq!(fmt_minutes(0), "00:00");
        assert_eq!(fmt_minutes(16 * 60 + 30), "16:30");
        assert_eq!(fmt_minutes(23 * 60 + 59), "23:59");
        assert_eq!(fmt_minutes(24 * 60), "00:00");
        assert_eq!(fmt_minutes(25 * 60 + 5), "01:05");
        for m in 0..u16::MAX {
            assert_eq!(fmt_minutes(m).len(), 5);
        }
    }

    #[test]
    fn a_week_and_a_month_are_named_by_their_form_with_a_hyphen() {
        let date = |y, m, d| CivilDate::new(y, m, d).expect("a date");
        assert_eq!(
            fmt_week(date(2026, 10, 19), date(2026, 10, 25)),
            "19-25 Oct"
        );
        assert_eq!(
            fmt_week(date(2026, 9, 28), date(2026, 10, 4)),
            "28 Sep-4 Oct"
        );
        assert_eq!(
            fmt_week(date(2026, 12, 28), date(2027, 1, 3)),
            "28 Dec-3 Jan"
        );
        assert_eq!(fmt_month_year(date(2026, 10, 22)), "Oct 2026");
        assert_eq!(fmt_month_year(date(2028, 2, 29)), "Feb 2028");
    }

    #[test]
    fn a_weekday_and_a_time_of_day_are_nine_characters() {
        assert_eq!(fmt_weekday_minutes(Weekday::Thu, 14 * 60), "Thu 14:00");
        assert_eq!(fmt_weekday_minutes(Weekday::Mon, 9 * 60 + 5), "Mon 09:05");
    }

    #[test]
    fn absurd_durations_stay_within_eight_characters() {
        for secs in [MAX_LENGTH_SECS + 1, 1_000_000, u64::MAX] {
            assert_eq!(fmt_duration(secs), "99:59:59");
        }
    }

    #[test]
    fn the_recorded_line_uses_the_time_zone_rule() {
        let berlin = tz::parse("CET-1CEST,M3.5.0,M10.5.0/3").expect("rule");
        let summer = utc(2025, 7, 1, 22, 30, 0);
        assert_eq!(
            fmt_recorded(Some(summer), &berlin).as_deref(),
            Some("Wed 02 Jul 00:30")
        );
        let winter = utc(2025, 12, 1, 22, 30, 0);
        assert_eq!(
            fmt_recorded(Some(winter), &berlin).as_deref(),
            Some("Mon 01 Dec 23:30")
        );
    }

    #[test]
    fn without_a_plausible_timestamp_there_is_no_recorded_line() {
        let rule = &tz::UTC;
        assert_eq!(fmt_recorded(None, rule), None);
        let fat_default = utc(1980, 1, 1, 0, 0, 0);
        assert_eq!(fmt_recorded(Some(fat_default), rule), None);
        assert_eq!(fmt_recorded(Some(UnixSecs::new(0)), rule), None);
        assert_eq!(fmt_recorded(Some(UnixSecs::new(-5)), rule), None);
    }

    #[test]
    fn the_plausible_window_is_exactly_the_p_rtc_year_range() {
        let first = utc(2024, 1, 1, 0, 0, 0);
        let last = utc(2099, 12, 31, 23, 59, 59);
        assert!(is_plausible_time(first));
        assert!(!is_plausible_time(UnixSecs::new(first.get() - 1)));
        assert!(is_plausible_time(last));
        assert!(!is_plausible_time(UnixSecs::new(last.get() + 1)));
        assert_eq!(
            fmt_recorded(Some(UnixSecs::new(first.get() - 1)), &tz::UTC),
            None
        );
        assert_eq!(
            fmt_recorded(Some(first), &tz::UTC).as_deref(),
            Some("Mon 01 Jan 00:00")
        );
    }

    #[test]
    fn the_local_time_exists_only_for_a_plausible_timestamp() {
        let t = utc(2025, 10, 17, 14, 32, 8);
        assert_eq!(
            recorded_local(Some(t), &tz::UTC),
            Some(local(2025, 10, 17, 14, 32, 8))
        );
        assert_eq!(recorded_local(None, &tz::UTC), None);
        assert_eq!(
            recorded_local(Some(utc(1980, 1, 1, 0, 0, 0)), &tz::UTC),
            None
        );
    }

    // The date forms.

    #[test]
    fn the_date_forms_follow_the_examples() {
        let t = local(2026, 10, 22, 14, 32, 59);
        assert_eq!(fmt_day(&t), "22 Oct");
        assert_eq!(fmt_weekday(&t), "Thu");
        assert_eq!(fmt_weekday_day(&t), "Thu 22 Oct");
        assert_eq!(fmt_clock(&t), "14:32");
        assert_eq!(fmt_date_time(&t), "Thu 22 Oct 14:32");
        assert_eq!(date_lines(Some(&t)), ("22 Oct".into(), "Thu".into()));
        assert_eq!(date_lines(None), ("Clock".into(), "not set".into()));
    }

    #[test]
    fn days_hours_and_minutes_are_zero_padded() {
        let t = local(2025, 1, 7, 9, 5, 0);
        assert_eq!(fmt_day(&t), "07 Jan");
        assert_eq!(fmt_clock(&t), "09:05");
        assert_eq!(fmt_date_time(&t), "Tue 07 Jan 09:05");
        let midnight = local(2025, 12, 31, 0, 0, 0);
        assert_eq!(fmt_date_time(&midnight), "Wed 31 Dec 00:00");
    }

    #[test]
    fn every_weekday_and_month_has_its_three_letters() {
        assert_eq!(
            Weekday::ALL.map(weekday_name),
            ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]
        );
        for (m, name) in MONTHS.iter().enumerate() {
            assert_eq!(month_name(m as u8 + 1), *name);
        }
        assert_eq!(month_name(0), "?");
        assert_eq!(month_name(13), "?");
    }

    #[test]
    fn every_day_of_a_year_reads_back_from_its_line() {
        // A leap year and a common year: the weekday advances by one every day and the day
        // and month names read back to the date they came from.
        for year in [2024u16, 2025] {
            let mut expected = local(year, 1, 1, 12, 0, 0).weekday();
            for month in 1..=12u8 {
                for day in 1..=31u8 {
                    let Some(t) = LocalTime::new(year, month, day, 12, 0, 0) else {
                        continue;
                    };
                    let line = fmt_weekday_day(&t);
                    let parts: Vec<&str> = line.split(' ').collect();
                    assert_eq!(parts.len(), 3, "{line}");
                    assert_eq!(parts[0], weekday_name(expected), "{line}");
                    assert_eq!(parts[1].parse::<u8>().ok(), Some(day), "{line}");
                    assert_eq!(parts[2], MONTHS[usize::from(month - 1)], "{line}");
                    assert_eq!(t.weekday(), expected);
                    expected = expected.next();
                }
            }
        }
    }

    #[test]
    fn durations_switch_to_hours_at_one_hour_and_pad_the_minutes() {
        for (secs, expected) in [
            (0, "00:00"),
            (5, "00:05"),
            (42, "00:42"),
            (161, "02:41"),
            (599, "09:59"),
            (600, "10:00"),
            (3599, "59:59"),
            (3600, "1:00:00"),
            (3723, "1:02:03"),
            (36_000, "10:00:00"),
            (MAX_LENGTH_SECS, "99:59:59"),
            (MAX_LENGTH_SECS + 1, "99:59:59"),
            (u64::MAX, "99:59:59"),
        ] {
            assert_eq!(fmt_duration(secs), expected, "{secs} s");
        }
    }

    #[test]
    fn the_row_number_is_cut_to_its_last_two_digits_from_1000_on() {
        for (n, expected) in [
            (0, "000"),
            (47, "047"),
            (999, "999"),
            (1000, "..00"),
            (1027, "..27"),
            (9999, "..99"),
            (RecordingId::MAX, "..99"),
        ] {
            assert_eq!(fmt_number_short(n), expected, "{n}");
        }
        assert!(fmt_number_short(RecordingId::MAX).len() <= SHORT_NUMBER_CHARS);
    }

    #[test]
    fn counts_are_compact_and_cap_at_999() {
        assert_eq!(fmt_number(47), "047");
        assert_eq!(fmt_number(0), "000");
        assert_eq!(fmt_number(1027), "1027");
        assert_eq!(fmt_number(RecordingId::MAX), "9999999");
        assert_eq!(fmt_entry_number(1), "01");
        assert_eq!(fmt_entry_number(10), "10");
        assert_eq!(fmt_count(0), "0");
        assert_eq!(fmt_count(47), "47");
        assert_eq!(fmt_count(999), "999");
        assert_eq!(fmt_count(1000), "999+");
        assert_eq!(fmt_count(u32::MAX), "999+");
        assert_eq!(fmt_ratio(2, 5), "2/5");
        assert_eq!(fmt_ratio(1000, 1000), "999+/999+");
        assert_eq!(fmt_counted(3, "TASKS"), "3 TASKS");
        assert_eq!(fmt_counted(1, "EVENTS"), "1 EVENTS");
        assert_eq!(fmt_counted(1200, "MEMOS"), "999+ MEMOS");
    }

    #[test]
    fn the_memo_title_fallback_pads_the_number_to_three_digits() {
        assert_eq!(fmt_memo_title(id(48)), "Memo 048");
        assert_eq!(fmt_memo_title(id(1)), "Memo 001");
        assert_eq!(fmt_memo_title(id(1027)), "Memo 1027");
        assert_eq!(fmt_memo_title(id(RecordingId::MAX)), "Memo 9999999");
    }

    #[test]
    fn the_recorded_line_exists_only_for_a_plausible_timestamp() {
        let t = utc(2026, 10, 22, 14, 32, 8);
        assert_eq!(
            fmt_recorded(Some(t), &tz::UTC).as_deref(),
            Some("Thu 22 Oct 14:32")
        );
        let berlin = tz::parse("CET-1CEST,M3.5.0,M10.5.0/3").expect("rule");
        assert_eq!(
            fmt_recorded(Some(utc(2025, 7, 1, 22, 30, 0)), &berlin).as_deref(),
            Some("Wed 02 Jul 00:30")
        );
        assert_eq!(fmt_recorded(None, &tz::UTC), None);
        assert_eq!(fmt_recorded(Some(utc(1980, 1, 1, 0, 0, 0)), &tz::UTC), None);
    }

    proptest! {
        #[test]
        fn date_lines_have_fixed_widths_and_the_real_fields(secs in 0i64..4_102_444_800) {
            let t = tz::UTC.local_from_utc(UnixSecs::new(secs)).expect("in range");
            let line = fmt_date_time(&t);
            prop_assert_eq!(line.len(), 16);
            prop_assert_eq!(&line[..3], weekday_name(t.weekday()));
            prop_assert_eq!(line[4..6].parse::<u8>().ok(), Some(t.day()));
            prop_assert_eq!(&line[7..10], month_name(t.month()));
            prop_assert_eq!(line[11..13].parse::<u8>().ok(), Some(t.hour()));
            prop_assert_eq!(line[14..16].parse::<u8>().ok(), Some(t.minute()));
            prop_assert_eq!(fmt_day(&t).len(), 6);
            prop_assert_eq!(fmt_clock(&t).len(), 5);
            prop_assert_eq!(fmt_weekday_day(&t).len(), 10);
            prop_assert_eq!(line, format!("{} {} {}", fmt_weekday(&t), fmt_day(&t), fmt_clock(&t)));
        }

        #[test]
        fn durations_read_back_to_the_same_seconds(secs in 0u64..=MAX_LENGTH_SECS) {
            let text = fmt_duration(secs);
            prop_assert!(text.len() <= 8);
            let parts: Vec<u64> = text.split(':').map(|p| p.parse().expect("digits")).collect();
            let back = parts.iter().fold(0, |acc, p| acc * 60 + p);
            prop_assert_eq!(back, secs);
            prop_assert_eq!(parts.len(), if secs >= 3600 { 3 } else { 2 });
            prop_assert_eq!(text.rsplit(':').next().map(str::len), Some(2));
            prop_assert_eq!(text.split(':').nth(parts.len() - 2).map(str::len), Some(2));
        }

        #[test]
        fn counts_never_exceed_four_characters(n in any::<u32>(), total in any::<u32>()) {
            prop_assert!(fmt_count(n).len() <= 4);
            prop_assert!(fmt_ratio(n, total).len() <= 9);
            prop_assert_eq!(fmt_count(n) == COUNT_OVER, n > COUNT_MAX);
            if n <= COUNT_MAX {
                prop_assert_eq!(fmt_count(n).parse::<u32>().ok(), Some(n));
            }
        }

        #[test]
        fn memo_numbers_are_never_capped(n in 1u32..=RecordingId::MAX) {
            let text = fmt_number(n);
            prop_assert!(text.len() >= 3 && text.len() <= 7);
            prop_assert_eq!(text.parse::<u32>().ok(), Some(n));
            prop_assert_eq!(fmt_memo_title(id(n)), format!("Memo {text}"));
        }

        #[test]
        fn any_timestamp_gives_a_recorded_line_of_sixteen_characters_or_none(secs in any::<i64>()) {
            let line = fmt_recorded(Some(UnixSecs::new(secs)), &tz::UTC);
            prop_assert_eq!(line.as_ref().map(String::len).unwrap_or(16), 16);
            prop_assert_eq!(line.is_some(), is_plausible_time(UnixSecs::new(secs)));
        }
    }
}
