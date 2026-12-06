// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! FAT directory-entry timestamps: the raw 16-bit date and time fields that
//! `f_readdir` returns in `FILINFO`.

use nota_core::LocalTime;

/// Local time stored in a FAT directory entry: date bits 15..9 year since 1980, 8..5 month,
/// 4..0 day; time bits 15..11 hour, 10..5 minute, 4..0 seconds / 2. `None` for a zero or invalid
/// field (a file system that never stamped the entry).
pub fn local_time_from_fat(date: u16, time: u16) -> Option<LocalTime> {
    if date == 0 {
        return None;
    }
    LocalTime::new(
        1980 + (date >> 9),
        ((date >> 5) & 0xF) as u8,
        (date & 0x1F) as u8,
        (time >> 11) as u8,
        ((time >> 5) & 0x3F) as u8,
        ((time & 0x1F) * 2) as u8,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(year: u16, month: u16, day: u16) -> u16 {
        ((year - 1980) << 9) | (month << 5) | day
    }

    fn time(hour: u16, minute: u16, second: u16) -> u16 {
        (hour << 11) | (minute << 5) | (second / 2)
    }

    #[test]
    fn decodes_the_fields() {
        assert_eq!(
            local_time_from_fat(date(2026, 10, 18), time(13, 45, 58)),
            LocalTime::new(2026, 10, 18, 13, 45, 58)
        );
    }

    #[test]
    fn seconds_have_two_second_resolution() {
        let t = local_time_from_fat(date(2026, 1, 15), time(12, 0, 59));
        assert_eq!(t.map(|t| t.second()), Some(58));
    }

    #[test]
    fn zero_date_is_unknown() {
        assert_eq!(local_time_from_fat(0, time(12, 0, 0)), None);
    }

    #[test]
    fn invalid_fields_are_rejected() {
        assert_eq!(local_time_from_fat(date(2026, 13, 1), 0), None);
        assert_eq!(local_time_from_fat(date(2026, 0, 1), 0), None);
        assert_eq!(local_time_from_fat(date(2026, 2, 30), 0), None);
        assert_eq!(local_time_from_fat(date(2026, 2, 28), time(24, 0, 0)), None);
        assert_eq!(
            local_time_from_fat(date(2026, 2, 28), time(23, 60, 0)),
            None
        );
        assert_eq!(local_time_from_fat(date(2026, 2, 28), 30), None);
    }

    #[test]
    fn leap_day_and_the_default_stamp_of_a_file_without_a_clock() {
        assert!(local_time_from_fat(date(2028, 2, 29), 0).is_some());
        assert_eq!(local_time_from_fat(date(2027, 2, 29), 0), None);
        assert_eq!(
            local_time_from_fat(date(1980, 1, 1), 0),
            LocalTime::new(1980, 1, 1, 0, 0, 0)
        );
    }
}
