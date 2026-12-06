// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! PCF85063 time registers: decoding, plausibility and encoding.
//!
//! The platform adapter reads or writes the seven registers `Seconds` (0x04) to `Years` (0x0A) and
//! hands the bytes here; no bus code is involved. The chip runs in 24-hour mode and holds UTC.

use crate::params::P_RTC_YEAR;
use crate::ports::RtcReading;
use crate::time::{days_in_month, UnixSecs};
use crate::tz::{civil_from_unix, days_from_civil, unix_from_civil, weekday_of_days};

/// Address of the first time register (`Seconds`).
pub const TIME_REG: u8 = 0x04;
/// `Seconds`, `Minutes`, `Hours`, `Days`, `Weekdays`, `Months`, `Years`.
pub const TIME_LEN: usize = 7;

/// How far apart two reads of the chip may be and still count as agreeing.
pub const AGREE_SECS: i64 = 2;

const OS_FLAG: u8 = 0x80;
const CHIP_YEAR_BASE: u16 = 2000;

/// One BCD byte (`mask` drops the bits the chip does not use); `None` for a digit above 9.
const fn bcd(byte: u8, mask: u8) -> Option<u8> {
    let b = byte & mask;
    let (tens, ones) = (b >> 4, b & 0x0F);
    if tens > 9 || ones > 9 {
        None
    } else {
        Some(tens * 10 + ones)
    }
}

const fn to_bcd(value: u8) -> u8 {
    (value / 10) << 4 | (value % 10)
}

/// Judges the register block as the chip reports it.
///
/// `Stopped` if the oscillator-stopped flag is set (nothing else is looked at then); `Implausible`
/// for invalid BCD, a date that does not exist, or a year outside `P_RTC_YEAR` (which is also
/// what a chip wrapped from 2099 to 2000 looks like). The weekday register is not used.
pub fn decode(regs: &[u8; TIME_LEN]) -> RtcReading {
    if regs[0] & OS_FLAG != 0 {
        return RtcReading::Stopped;
    }
    match decode_fields(regs) {
        Some(t) => RtcReading::Valid(t),
        None => RtcReading::Implausible,
    }
}

fn decode_fields(regs: &[u8; TIME_LEN]) -> Option<UnixSecs> {
    let second = bcd(regs[0], 0x7F)?;
    let minute = bcd(regs[1], 0x7F)?;
    let hour = bcd(regs[2], 0x3F)?;
    let day = bcd(regs[3], 0x3F)?;
    let month = bcd(regs[5], 0x1F)?;
    let year = CHIP_YEAR_BASE + u16::from(bcd(regs[6], 0xFF)?);
    if year < P_RTC_YEAR.0 || year > P_RTC_YEAR.1 {
        return None;
    }
    let last_day = days_in_month(year, month)?;
    if day < 1 || day > last_day || hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let t = crate::time::LocalTime::new(year, month, day, hour, minute, second)?;
    Some(unix_from_civil(&t))
}

/// The register block that sets the chip to `t`: oscillator flag clear, 24-hour values, correct
/// weekday. `None` if `t` is outside `P_RTC_YEAR`, because such a time would read back as
/// implausible.
pub fn encode(t: UnixSecs) -> Option<[u8; TIME_LEN]> {
    let c = civil_from_unix(t)?;
    if c.year() < P_RTC_YEAR.0 || c.year() > P_RTC_YEAR.1 {
        return None;
    }
    let days = days_from_civil(i64::from(c.year()), c.month(), c.day());
    Some([
        to_bcd(c.second()),
        to_bcd(c.minute()),
        to_bcd(c.hour()),
        to_bcd(c.day()),
        weekday_of_days(days),
        to_bcd(c.month()),
        to_bcd((c.year() - CHIP_YEAR_BASE) as u8),
    ])
}

/// Address of the first alarm register (`Second_alarm`); `Minute_alarm`, `Hour_alarm`,
/// `Day_alarm` and `Weekday_alarm` follow it.
pub const ALARM_REG: u8 = 0x0B;
/// `Second_alarm` to `Weekday_alarm`.
pub const ALARM_LEN: usize = 5;
/// Bit 7 of each alarm register (AEN_x): set = that field is not compared.
const ALARM_FIELD_OFF: u8 = 0x80;
/// The five alarm registers with every field off: the alarm can never match.
pub const ALARM_OFF: [u8; ALARM_LEN] = [ALARM_FIELD_OFF; ALARM_LEN];

/// The fields the chip's alarm compares: second, minute, hour and day of
/// the month in UTC. The weekday is never compared and the chip has no month or year in its alarm,
/// so a match is the first moment the clock reads these fields again: for an instant less than
/// `K_ALARM_REACH` ahead that is the instant itself, further ahead the match may come a month
/// earlier (an early wake the device re-arms).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UtcFields {
    day: u8,
    hour: u8,
    minute: u8,
    second: u8,
}

impl UtcFields {
    /// The fields of `t`; `None` outside `P_RTC_YEAR`, where the chip's clock never reads.
    pub fn from_instant(t: UnixSecs) -> Option<UtcFields> {
        let c = civil_from_unix(t)?;
        if c.year() < P_RTC_YEAR.0 || c.year() > P_RTC_YEAR.1 {
            return None;
        }
        Some(UtcFields {
            day: c.day(),
            hour: c.hour(),
            minute: c.minute(),
            second: c.second(),
        })
    }

    pub const fn day(self) -> u8 {
        self.day
    }

    pub const fn hour(self) -> u8 {
        self.hour
    }

    pub const fn minute(self) -> u8 {
        self.minute
    }

    pub const fn second(self) -> u8 {
        self.second
    }

    /// `Second_alarm` to `Weekday_alarm` (`0x0B..=0x0F`): BCD values with the four fields on and
    /// the weekday off.
    pub const fn registers(self) -> [u8; ALARM_LEN] {
        [
            to_bcd(self.second),
            to_bcd(self.minute),
            to_bcd(self.hour),
            to_bcd(self.day),
            ALARM_FIELD_OFF,
        ]
    }
}

/// Combines two reads taken at least 2 ms apart (back-to-back reads misbehave on this bus).
///
/// The time is accepted (the later read) only if both are `Valid` and within [`AGREE_SECS`] of each
/// other. Two `Stopped` reads are `Stopped`; any other combination is `Implausible`.
pub fn confirm(first: RtcReading, second: RtcReading) -> RtcReading {
    match (first, second) {
        (RtcReading::Valid(a), RtcReading::Valid(b)) if (b.get() - a.get()).abs() <= AGREE_SECS => {
            RtcReading::Valid(b)
        }
        (RtcReading::Stopped, RtcReading::Stopped) => RtcReading::Stopped,
        _ => RtcReading::Implausible,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::params::K_ALARM_REACH;
    use proptest::prelude::*;

    const T_2024_START: i64 = 1_704_067_200;
    const T_LEAP_DAY: i64 = 1_709_210_096;
    const T_2099_END: i64 = 4_102_444_799;
    const T_SAMPLE: i64 = 1_760_711_528;

    fn valid(secs: i64) -> RtcReading {
        RtcReading::Valid(UnixSecs::new(secs))
    }

    #[test]
    fn decodes_known_blocks() {
        assert_eq!(
            decode(&[0x08, 0x32, 0x14, 0x17, 0x05, 0x10, 0x25]),
            valid(T_SAMPLE)
        );
        assert_eq!(
            decode(&[0x56, 0x34, 0x12, 0x29, 0x04, 0x02, 0x24]),
            valid(T_LEAP_DAY)
        );
    }

    #[test]
    fn year_window_edges() {
        assert_eq!(
            decode(&[0x00, 0x00, 0x00, 0x01, 0x01, 0x01, 0x24]),
            valid(T_2024_START)
        );
        assert_eq!(
            decode(&[0x59, 0x59, 0x23, 0x31, 0x04, 0x12, 0x99]),
            valid(T_2099_END)
        );
        assert_eq!(
            decode(&[0x59, 0x59, 0x23, 0x31, 0x00, 0x12, 0x23]),
            RtcReading::Implausible
        );
    }

    #[test]
    fn a_chip_wrapped_past_2099_is_implausible() {
        assert_eq!(
            decode(&[0x00, 0x00, 0x00, 0x01, 0x06, 0x01, 0x00]),
            RtcReading::Implausible
        );
    }

    #[test]
    fn oscillator_stopped_wins_over_everything() {
        let reset = [0x80, 0x00, 0x00, 0x01, 0x06, 0x01, 0x00];
        assert_eq!(decode(&reset), RtcReading::Stopped);
        assert_eq!(
            decode(&[0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]),
            RtcReading::Stopped
        );
        assert_eq!(
            decode(&[0x88, 0x32, 0x14, 0x17, 0x05, 0x10, 0x25]),
            RtcReading::Stopped
        );
    }

    #[test]
    fn every_rejected_case_is_implausible() {
        let good = [0x08u8, 0x32, 0x14, 0x17, 0x05, 0x10, 0x25];
        let cases: [(usize, u8, &str); 18] = [
            (0, 0x0A, "seconds low digit A"),
            (0, 0x1F, "seconds low digit F"),
            (0, 0x60, "seconds 60"),
            (1, 0x6A, "minutes digit"),
            (1, 0x60, "minutes 60"),
            (2, 0x24, "hours 24"),
            (2, 0x1A, "hours digit"),
            (2, 0x3F, "hours 3F"),
            (3, 0x00, "day 0"),
            (3, 0x32, "day 32"),
            (3, 0x3A, "day digit"),
            (5, 0x00, "month 0"),
            (5, 0x13, "month 13"),
            (5, 0x1A, "month digit"),
            (6, 0xA5, "year tens digit"),
            (6, 0x2A, "year ones digit"),
            (6, 0x23, "year 2023"),
            (6, 0x00, "year 2000"),
        ];
        for (index, byte, what) in cases {
            let mut regs = good;
            regs[index] = byte;
            assert_eq!(decode(&regs), RtcReading::Implausible, "{what}");
        }
    }

    #[test]
    fn dates_that_do_not_exist_are_implausible() {
        for (day, month, year) in [
            (0x29, 0x02, 0x25),
            (0x30, 0x02, 0x24),
            (0x31, 0x04, 0x25),
            (0x31, 0x06, 0x25),
            (0x31, 0x09, 0x25),
            (0x31, 0x11, 0x25),
            (0x29, 0x02, 0x99),
        ] {
            assert_eq!(
                decode(&[0, 0, 0, day, 0, month, year]),
                RtcReading::Implausible,
                "{day:02x}.{month:02x}.20{year:02x}"
            );
        }
        assert_eq!(
            decode(&[0, 0, 0, 0x29, 0, 0x02, 0x28]),
            valid(1_835_395_200)
        );
    }

    #[test]
    fn unused_bits_and_the_weekday_are_ignored() {
        let plain = decode(&[0x08, 0x32, 0x14, 0x17, 0x05, 0x10, 0x25]);
        assert_eq!(
            decode(&[
                0x08,
                0x80 | 0x32,
                0x40 | 0x14,
                0xC0 | 0x17,
                0x00,
                0xE0 | 0x10,
                0x25
            ]),
            plain
        );
        assert_eq!(decode(&[0x08, 0x32, 0x14, 0x17, 0xFF, 0x10, 0x25]), plain);
    }

    #[test]
    fn encodes_known_times_with_weekday() {
        assert_eq!(
            encode(UnixSecs::new(T_SAMPLE)),
            Some([0x08, 0x32, 0x14, 0x17, 0x05, 0x10, 0x25])
        );
        assert_eq!(
            encode(UnixSecs::new(T_LEAP_DAY)),
            Some([0x56, 0x34, 0x12, 0x29, 0x04, 0x02, 0x24])
        );
        assert_eq!(
            encode(UnixSecs::new(T_2024_START)),
            Some([0x00, 0x00, 0x00, 0x01, 0x01, 0x01, 0x24])
        );
        assert_eq!(
            encode(UnixSecs::new(T_2099_END)),
            Some([0x59, 0x59, 0x23, 0x31, 0x04, 0x12, 0x99])
        );
    }

    #[test]
    fn encode_refuses_times_the_chip_would_read_back_as_implausible() {
        assert_eq!(encode(UnixSecs::new(T_2024_START - 1)), None);
        assert_eq!(encode(UnixSecs::new(T_2099_END + 1)), None);
        assert_eq!(encode(UnixSecs::new(0)), None);
        assert_eq!(encode(UnixSecs::new(-5)), None);
        assert_eq!(encode(UnixSecs::new(i64::MAX)), None);
    }

    #[test]
    fn encoded_blocks_never_set_the_stopped_flag() {
        for t in [T_2024_START, T_LEAP_DAY, T_SAMPLE, T_2099_END] {
            let regs = encode(UnixSecs::new(t)).expect("in range");
            assert_eq!(regs[0] & OS_FLAG, 0);
        }
    }

    #[test]
    fn two_reads_must_both_be_valid_and_agree() {
        let a = valid(T_SAMPLE);
        assert_eq!(confirm(a, valid(T_SAMPLE)), a);
        assert_eq!(confirm(a, valid(T_SAMPLE + 2)), valid(T_SAMPLE + 2));
        assert_eq!(confirm(valid(T_SAMPLE + 2), a), a);
        assert_eq!(confirm(a, valid(T_SAMPLE + 3)), RtcReading::Implausible);
        assert_eq!(confirm(valid(T_SAMPLE + 3), a), RtcReading::Implausible);
        assert_eq!(confirm(a, RtcReading::Implausible), RtcReading::Implausible);
        assert_eq!(confirm(RtcReading::Implausible, a), RtcReading::Implausible);
        assert_eq!(confirm(a, RtcReading::Stopped), RtcReading::Implausible);
        assert_eq!(confirm(RtcReading::Stopped, a), RtcReading::Implausible);
        assert_eq!(
            confirm(RtcReading::Stopped, RtcReading::Stopped),
            RtcReading::Stopped
        );
    }

    fn at(year: i64, month: u8, day: u8, hour: i64, minute: i64, second: i64) -> i64 {
        days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second
    }

    fn fields(t: i64) -> UtcFields {
        UtcFields::from_instant(UnixSecs::new(t)).expect("in range")
    }

    fn reach_secs() -> i64 {
        (K_ALARM_REACH.get() / 1000) as i64
    }

    /// The first moment after `now` at which the chip's alarm (day, hour, minute, second) matches.
    fn next_match(now: i64, f: UtcFields) -> i64 {
        let time_of_day =
            i64::from(f.hour()) * 3600 + i64::from(f.minute()) * 60 + i64::from(f.second());
        (0..=62)
            .map(|k| (now.div_euclid(86_400) + k) * 86_400 + time_of_day)
            .find(|&t| {
                t > now && civil_from_unix(UnixSecs::new(t)).is_some_and(|c| c.day() == f.day())
            })
            .expect("a day of the month recurs within two months")
    }

    #[test]
    fn the_alarm_registers_of_a_known_instant() {
        assert_eq!(fields(T_SAMPLE).registers(), [0x08, 0x32, 0x14, 0x17, 0x80]);
        let f = fields(T_SAMPLE);
        assert_eq!((f.day(), f.hour(), f.minute(), f.second()), (17, 14, 32, 8));
    }

    #[test]
    fn alarm_fields_at_the_ends_of_months_and_years() {
        let cases = [
            (at(2026, 12, 31, 23, 59, 59), [0x59, 0x59, 0x23, 0x31, 0x80]),
            (at(2027, 1, 1, 0, 0, 0), [0x00, 0x00, 0x00, 0x01, 0x80]),
            (at(2024, 2, 29, 12, 0, 0), [0x00, 0x00, 0x12, 0x29, 0x80]),
            (at(2026, 2, 28, 23, 59, 59), [0x59, 0x59, 0x23, 0x28, 0x80]),
            (at(2026, 4, 30, 0, 0, 1), [0x01, 0x00, 0x00, 0x30, 0x80]),
        ];
        for (t, registers) in cases {
            assert_eq!(fields(t).registers(), registers, "{t}");
        }
    }

    #[test]
    fn no_alarm_fields_outside_the_year_window() {
        let none = |t: i64| UtcFields::from_instant(UnixSecs::new(t));
        assert!(none(T_2024_START).is_some());
        assert!(none(T_2024_START - 1).is_none());
        assert!(none(T_2099_END).is_some());
        assert!(none(T_2099_END + 1).is_none());
        assert!(none(-1).is_none());
    }

    #[test]
    fn the_disabled_alarm_compares_no_field() {
        assert!(ALARM_OFF.iter().all(|&byte| byte & ALARM_FIELD_OFF != 0));
        assert_eq!(ALARM_OFF.len(), ALARM_LEN);
    }

    #[test]
    fn a_day_match_cannot_alias_inside_the_reach() {
        // The closest two matches of a day-of-month are 28 days apart (1 March after 1 February).
        let target = at(2026, 3, 1, 8, 0, 0);
        let f = fields(target);
        assert_eq!(next_match(target - reach_secs(), f), target);
        assert_eq!(next_match(target - reach_secs() + 1, f), target);
        assert_eq!(next_match(at(2026, 2, 1, 8, 0, 0), f), target);
        assert_eq!(
            next_match(at(2026, 2, 1, 7, 59, 59), f),
            at(2026, 2, 1, 8, 0, 0)
        );
    }

    #[test]
    fn a_reminder_beyond_the_reach_gets_the_early_match_first() {
        let target = at(2026, 12, 15, 8, 0, 0);
        let f = fields(target);
        let now = at(2026, 10, 26, 12, 0, 0);
        assert!(target - now > reach_secs());
        let early = next_match(now, f);
        assert_eq!(early, at(2026, 11, 15, 8, 0, 0));
        assert_eq!(next_match(early, f), target);
    }

    #[test]
    fn the_31st_waits_for_a_month_that_has_one() {
        let f = fields(at(2026, 12, 31, 8, 0, 0));
        assert_eq!(
            next_match(at(2026, 10, 31, 8, 0, 1), f),
            at(2026, 12, 31, 8, 0, 0)
        );
        assert_eq!(
            next_match(at(2026, 12, 5, 0, 0, 0), f),
            at(2026, 12, 31, 8, 0, 0)
        );
    }

    proptest! {
        #[test]
        fn an_instant_inside_the_reach_is_the_first_match(
            now in T_2024_START..=(T_2099_END - 86_400 * 30),
            ahead in 1..reach_secs(),
        ) {
            let target = now + ahead;
            prop_assert_eq!(next_match(now, fields(target)), target);
        }

        #[test]
        fn re_arming_at_the_early_matches_reaches_an_instant_beyond_the_reach(
            now in T_2024_START..=(T_2099_END - 86_400 * 400),
            ahead in reach_secs()..86_400 * 397,
        ) {
            let target = now + ahead;
            let f = fields(target);
            let (mut t, mut hops) = (now, 0);
            while t != target {
                let next = next_match(t, f);
                prop_assert!(next > t && next <= target);
                t = next;
                hops += 1;
                prop_assert!(hops <= 16, "{hops} wakes");
            }
        }

        #[test]
        fn alarm_registers_hold_the_fields_in_bcd_and_leave_the_weekday_off(
            t in T_2024_START..=T_2099_END,
        ) {
            let f = fields(t);
            let r = f.registers();
            prop_assert_eq!(bcd(r[0], 0x7F), Some(f.second()));
            prop_assert_eq!(bcd(r[1], 0x7F), Some(f.minute()));
            prop_assert_eq!(bcd(r[2], 0x3F), Some(f.hour()));
            prop_assert_eq!(bcd(r[3], 0x3F), Some(f.day()));
            prop_assert!(r[..4].iter().all(|&byte| byte & ALARM_FIELD_OFF == 0));
            prop_assert_eq!(r[4], ALARM_FIELD_OFF);
        }

        #[test]
        fn encode_then_decode_returns_the_time(t in T_2024_START..=T_2099_END) {
            let regs = encode(UnixSecs::new(t)).expect("in range");
            prop_assert_eq!(decode(&regs), valid(t));
        }

        #[test]
        fn weekday_register_matches_the_calendar(t in T_2024_START..=T_2099_END) {
            let regs = encode(UnixSecs::new(t)).expect("in range");
            prop_assert_eq!(i64::from(regs[4]), ((t.div_euclid(86_400)) + 4).rem_euclid(7));
        }

        #[test]
        fn decode_never_panics_and_valid_blocks_encode_back(regs in proptest::array::uniform7(any::<u8>())) {
            if let RtcReading::Valid(t) = decode(&regs) {
                let back = encode(t).expect("valid implies in range");
                prop_assert_eq!(decode(&back), RtcReading::Valid(t));
                prop_assert_eq!(back[0], regs[0] & 0x7F);
            }
        }
    }
}
