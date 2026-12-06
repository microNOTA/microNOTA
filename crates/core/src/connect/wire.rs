// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the `tx` thread measured of one connector request, and the log line made of it: [`Wire`] is the report (`ConnReply::Wire`), its `Display` the only line a request is logged by
//! (`Conn s=1 k=caldav op=read st=207 n=12 b=48211 t=1.9s cls=ok`). Every field is a number or an enumerated word, so no
//! address, header, title, code, state or token can be put into one (the rule of the outlet's `LogLine`); the field log
//! adds the same numbers up per turn (`fieldlog/v5.rs`, `k=conn`).

use std::fmt;

use super::conv::Class;
use super::{Kind, Slot};
use crate::time::Millis;

/// What a request was for, in the log's words. The page's sign-in flows add theirs with their tasks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WireOp {
    /// A fresh access token (`op=refresh`).
    Refresh,
    /// One push: its creates, updates and deletes (`op=push`, `n` the changes sent).
    Push,
    /// One batch of a read (`op=read`, `n` the items it yielded).
    Read,
    /// A sign-in's code redeemed at the token endpoint (`op=redeem`).
    Redeem,
    /// The sign-in taken back at the provider (`op=revoke`).
    Revoke,
}

impl WireOp {
    pub const ALL: [WireOp; 5] = [
        WireOp::Refresh,
        WireOp::Push,
        WireOp::Read,
        WireOp::Redeem,
        WireOp::Revoke,
    ];

    pub const fn word(self) -> &'static str {
        match self {
            WireOp::Refresh => "refresh",
            WireOp::Push => "push",
            WireOp::Read => "read",
            WireOp::Redeem => "redeem",
            WireOp::Revoke => "revoke",
        }
    }
}

/// One request (or the requests of one reply) as the thread measured it: the numbers the log line and the field log hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Wire {
    pub slot: Slot,
    pub kind: Kind,
    pub op: WireOp,
    /// The last HTTP status; none when no answer came.
    pub status: Option<u16>,
    /// Items read or changes sent.
    pub items: u32,
    /// Bytes on the wire, both ways.
    pub bytes: u64,
    /// From the first byte sent to the last received.
    pub took: Millis,
    pub class: Class,
    /// The internal heap one new TLS client took up to its first request (the cost of a client), where this request opened one.
    pub heap: Option<u32>,
}

impl fmt::Display for Wire {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let tenths = self.took.get() / 100;
        write!(
            f,
            "Conn s={} k={} op={} st={} n={} b={} t={}.{}s cls={}",
            self.slot.number(),
            self.kind.word(),
            self.op.word(),
            self.status.unwrap_or(0),
            self.items,
            self.bytes,
            tenths / 10,
            tenths % 10,
            self.class.word()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connect::{Problem, Reason};

    fn wire(op: WireOp, class: Class) -> Wire {
        Wire {
            slot: Slot::Cal,
            kind: Kind::CalDav,
            op,
            status: Some(207),
            items: 12,
            bytes: 48_211,
            took: Millis::new(1_940),
            class,
            heap: Some(41_000),
        }
    }

    #[test]
    fn the_plans_lines() {
        assert_eq!(
            wire(WireOp::Read, Class::Ok).to_string(),
            "Conn s=1 k=caldav op=read st=207 n=12 b=48211 t=1.9s cls=ok"
        );
        let refresh = Wire {
            slot: Slot::Task,
            kind: Kind::Google,
            status: None,
            items: 0,
            bytes: 0,
            took: Millis::new(0),
            ..wire(WireOp::Refresh, Class::Problem(Problem::Revoked))
        };
        assert_eq!(
            refresh.to_string(),
            "Conn s=2 k=google op=refresh st=0 n=0 b=0 t=0.0s cls=revoked"
        );
    }

    /// Whatever the combination, a line is the fixed words and numbers, nothing else.
    #[test]
    fn every_line_is_enumerated_words_and_numbers() {
        let classes = [
            Class::Ok,
            Class::TRY_AGAIN,
            Class::ItemRefused(Reason::TooLong),
        ]
        .into_iter()
        .chain(Problem::ALL.map(Class::Problem));
        for class in classes {
            for (op, kind, slot) in WireOp::ALL
                .into_iter()
                .flat_map(|o| Kind::ALL.map(|k| (o, k)))
                .flat_map(|(o, k)| [Slot::Cal, Slot::Task].map(|s| (o, k, s)))
            {
                let line = Wire {
                    slot,
                    kind,
                    ..wire(op, class)
                }
                .to_string();
                let fields: Vec<&str> = line.split(' ').collect();
                assert_eq!(fields.len(), 9, "{line}");
                assert_eq!(fields[0], "Conn");
                let keys = ["s", "k", "op", "st", "n", "b", "t", "cls"];
                for (field, key) in fields[1..].iter().zip(keys) {
                    let (name, value) = field.split_once('=').expect("key=value");
                    assert_eq!(name, key, "{line}");
                    let number = value.trim_end_matches('s');
                    let allowed = if key == "k" || key == "op" || key == "cls" {
                        value.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
                    } else {
                        number.bytes().all(|b| b.is_ascii_digit() || b == b'.')
                    };
                    assert!(allowed, "{line}");
                }
                assert!(line.is_ascii() && line.len() <= 80, "{line}");
            }
        }
    }

    #[test]
    fn the_heap_is_for_the_field_log_not_the_line() {
        assert!(!wire(WireOp::Read, Class::Ok).to_string().contains("41000"));
    }
}
