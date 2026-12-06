// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `STATS.JSN`'s optional `last` object: the status view's last transcription and the last failure
//! of each step, kept across deep sleep.
//!
//! [`LastStatus`] is what the application keeps in RAM (a time and two failures, all `Copy`);
//! [`LastRecord`] is its text: `{"txok":<s>,"txfail":{"at":<s>,"c":"transient|memo|service","r":"<reason>"},
//! "orgfail":{…}}`, every key optional, `r` only for a memo's reason (its words), a transient
//! failure's class (`incomplete`, `http-503`) and a service problem (`key`,
//! `credit`). A failure that does not read back (an unknown class or reason) is
//! none, never an error: the file's other contents stay. "Last organised" is not here: the agenda
//! holds it.

use serde::{Deserialize, Serialize};

use crate::organise::answer::{OrgFailure, OrgFailureClass, OrgReason};
use crate::time::UnixSecs;
use crate::transcribe::answer::{Class, Problem};
use crate::transcribe::session::{FailureClass, LastFailure};
use crate::transcribe::state::Reason;

/// What the status view keeps of the steps' outcomes: `None` is *never* or *none*.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LastStatus {
    /// When a transcript was last stored.
    pub tx_done: Option<UnixSecs>,
    pub tx_failure: Option<LastFailure>,
    pub org_failure: Option<OrgFailure>,
}

impl LastStatus {
    pub fn is_empty(&self) -> bool {
        *self == LastStatus::default()
    }

    /// `self` where it says something, else `older`: what a file's `last` and a session's RAM
    /// make together.
    pub fn over(self, older: LastStatus) -> LastStatus {
        LastStatus {
            tx_done: self.tx_done.or(older.tx_done),
            tx_failure: self.tx_failure.or(older.tx_failure),
            org_failure: self.org_failure.or(older.org_failure),
        }
    }
}

/// `{"at":<s>,"c":"<class>","r":"<reason>"}`; `at` is missing when the clock was never set.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FailRecord {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    at: Option<i64>,
    c: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    r: Option<String>,
}

const TRANSIENT: &str = "transient";
const MEMO: &str = "memo";
const SERVICE: &str = "service";
const KEY: &str = "key";
const CREDIT: &str = "credit";

const fn problem_word(problem: Problem) -> &'static str {
    match problem {
        Problem::KeyRejected => KEY,
        Problem::NoCredit => CREDIT,
    }
}

fn problem_of(word: &str) -> Option<Problem> {
    match word {
        KEY => Some(Problem::KeyRejected),
        CREDIT => Some(Problem::NoCredit),
        _ => None,
    }
}

impl FailRecord {
    fn new(at: Option<UnixSecs>, c: &str, r: Option<String>) -> FailRecord {
        FailRecord {
            at: at.map(UnixSecs::get),
            c: c.to_string(),
            r,
        }
    }

    fn at(&self) -> Option<UnixSecs> {
        self.at.map(UnixSecs::new)
    }

    fn of_tx(failure: &LastFailure) -> FailRecord {
        match failure.class {
            FailureClass::Transient => FailRecord::new(failure.at, TRANSIENT, None),
            FailureClass::Retry(class) => {
                FailRecord::new(failure.at, TRANSIENT, Some(class.to_string()))
            }
            FailureClass::Memo(reason) => {
                FailRecord::new(failure.at, MEMO, Some(reason.as_str().into_owned()))
            }
            FailureClass::Service(problem) => {
                FailRecord::new(failure.at, SERVICE, Some(problem_word(problem).to_string()))
            }
        }
    }

    fn to_tx(&self) -> Option<LastFailure> {
        let class = match (self.c.as_str(), self.r.as_deref()) {
            (TRANSIENT, reason) => reason
                .and_then(Class::parse)
                .map_or(FailureClass::Transient, FailureClass::Retry),
            (MEMO, Some(reason)) => FailureClass::Memo(Reason::parse_aside(reason)?),
            (SERVICE, Some(word)) => FailureClass::Service(problem_of(word)?),
            _ => return None,
        };
        Some(LastFailure {
            class,
            at: self.at(),
        })
    }

    fn of_org(failure: &OrgFailure) -> FailRecord {
        match failure.class {
            OrgFailureClass::Transient => FailRecord::new(failure.at, TRANSIENT, None),
            OrgFailureClass::Retry(class) => {
                FailRecord::new(failure.at, TRANSIENT, Some(class.to_string()))
            }
            OrgFailureClass::Memo(reason) => {
                FailRecord::new(failure.at, MEMO, Some(reason.as_str().into_owned()))
            }
            OrgFailureClass::Service(problem) => {
                FailRecord::new(failure.at, SERVICE, Some(problem_word(problem).to_string()))
            }
        }
    }

    fn to_org(&self) -> Option<OrgFailure> {
        let class = match (self.c.as_str(), self.r.as_deref()) {
            (TRANSIENT, reason) => reason
                .and_then(Class::parse)
                .map_or(OrgFailureClass::Transient, OrgFailureClass::Retry),
            (MEMO, Some(reason)) => OrgFailureClass::Memo(OrgReason::parse_aside(reason)?),
            (SERVICE, Some(word)) => OrgFailureClass::Service(problem_of(word)?),
            _ => return None,
        };
        Some(OrgFailure {
            class,
            at: self.at(),
        })
    }
}

/// The `last` object of `STATS.JSN`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LastRecord {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    txok: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    txfail: Option<FailRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    orgfail: Option<FailRecord>,
}

impl LastRecord {
    pub fn status(&self) -> LastStatus {
        LastStatus {
            tx_done: self.txok.map(UnixSecs::new),
            tx_failure: self.txfail.as_ref().and_then(FailRecord::to_tx),
            org_failure: self.orgfail.as_ref().and_then(FailRecord::to_org),
        }
    }

    /// `status` over what this record says (a part `status` lacks is kept).
    pub fn merged(&self, status: &LastStatus) -> LastRecord {
        LastRecord {
            txok: status.tx_done.map(UnixSecs::get).or(self.txok),
            txfail: status
                .tx_failure
                .as_ref()
                .map(FailRecord::of_tx)
                .or_else(|| self.txfail.clone()),
            orgfail: status
                .org_failure
                .as_ref()
                .map(FailRecord::of_org)
                .or_else(|| self.orgfail.clone()),
        }
    }
}
