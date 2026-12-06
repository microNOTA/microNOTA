// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What each provider kind makes of a device value on its way out and back: the
//! priority tables the providers' decoders share, and `priority`, the fold the keep rule compares a read against.

use crate::connect::Kind;

/// CalDAV's `PRIORITY` for a device priority 0 to 5 (`None`: the property is left out).
pub const fn caldav_priority_to(device: u8) -> Option<u8> {
    match device {
        5 => Some(1),
        4 => Some(2),
        3 => Some(3),
        2 => Some(5),
        1 => Some(9),
        _ => None,
    }
}

/// The device priority of a `PRIORITY` value read back: 1 and 2 are *do now* (a device 4 comes back as 5, which is why
/// the keep rule exists), 3 and 4 are 3, 5 is 2, 6 to 9 are 1, none or 0 is 0.
pub const fn caldav_priority_from(wire: Option<u8>) -> u8 {
    match wire {
        Some(1 | 2) => 5,
        Some(3 | 4) => 3,
        Some(5) => 2,
        Some(6..=9) => 1,
        _ => 0,
    }
}

/// Microsoft To Do's `importance`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Importance {
    Low,
    Normal,
    High,
}

/// The importance of a device priority: 1 is low, 3 to 5 high, 0 and 2 normal.
pub const fn importance_to(device: u8) -> Importance {
    match device {
        1 => Importance::Low,
        3..=5 => Importance::High,
        _ => Importance::Normal,
    }
}

/// The device priority of an importance read back: low 1, normal 0, high 5.
pub const fn importance_from(importance: Importance) -> u8 {
    match importance {
        Importance::Low => 1,
        Importance::Normal => 0,
        Importance::High => 5,
    }
}

/// What a read of `kind` gives back for the device priority `device` (`RemoteFields::priority` on the device's scale);
/// `None` where the other side holds no priority at all (Google Tasks): a read says nothing then.
pub fn priority(kind: Kind, device: u8) -> Option<u8> {
    match kind {
        Kind::CalDav => Some(caldav_priority_from(caldav_priority_to(device))),
        Kind::Microsoft => Some(importance_from(importance_to(device))),
        Kind::Google => None,
    }
}

/// Whether the other side holds the device's tags (`CATEGORIES`, `categories`).
pub const fn holds_tags(kind: Kind) -> bool {
    !matches!(kind, Kind::Google)
}

/// How many of an item's reminders the other side holds: all (`VALARM`), the first (To Do, Outlook, Google Calendar), none
/// (Google Tasks). `event` tells an event from a task.
pub const fn reminders_held(kind: Kind, event: bool, have: usize) -> usize {
    match kind {
        Kind::CalDav => have,
        Kind::Microsoft => {
            if have > 1 {
                1
            } else {
                have
            }
        }
        Kind::Google => {
            if event && have > 1 {
                1
            } else if event {
                have
            } else {
                0
            }
        }
    }
}
