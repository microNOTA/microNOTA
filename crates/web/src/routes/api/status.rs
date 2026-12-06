// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `GET /api/v1/status`: the battery, the card, the
//! transcription, the outlet and the four last times, as numbers and fixed words. No name of a
//! network, no address of the outlet, no key or token is in it.
//!
//! Built from `Status`, `TxStatus` and `OutletView`.

use nota_core::outlet::wire::json::{json, to_vec, Value};

use nota_core::outlet::state::{Line, Note};
use nota_core::outlet::wire::text::utc;
use nota_core::params::K_OUT_FORMAT;
use nota_core::settings::KeyState;
use nota_core::time::UnixSecs;
use nota_core::transcribe::answer::Problem;

use crate::backend::{OutletView, Status, TxStatus};

fn instant(at: Option<UnixSecs>) -> Value {
    at.map_or(Value::Null, |at| Value::String(utc(at)))
}

const fn key_word(key: KeyState) -> &'static str {
    match key {
        KeyState::NotSet => "not_set",
        KeyState::Set => "set",
        KeyState::Rejected => "rejected",
        KeyState::NoCredit => "no_credit",
    }
}

const fn problem_word(problem: Problem) -> &'static str {
    match problem {
        Problem::KeyRejected => "key_rejected",
        Problem::NoCredit => "no_credit",
    }
}

fn battery(status: &Status) -> Value {
    match (status.battery.percent(), status.battery.millivolts()) {
        (Some(percent), Some(millivolts)) => json!({"percent": percent, "millivolts": millivolts}),
        _ => Value::Null,
    }
}

fn storage(status: &Status) -> Value {
    status.card.map_or(
        Value::Null,
        |card| json!({"free": card.free, "total": card.total, "memos": status.recordings}),
    )
}

fn transcription(tx: &TxStatus) -> Value {
    json!({
        "on": tx.on,
        "key": key_word(tx.key),
        "problem": tx.problem.map(problem_word),
        "waiting": tx.counts.pending(),
        "failed": tx.counts.failed,
        "not_queued": tx.not_queued,
        "last_done": instant(tx.last_done),
    })
}

fn outlet(view: &OutletView) -> Value {
    let state = match view.status.line {
        Line::Off => "off",
        Line::Idle => "idle",
        Line::Waiting(_) => "waiting",
    };
    let (mut last, mut problem, mut gap) = (Value::Null, Value::Null, Value::Null);
    match view.status.note {
        Note::None => {}
        Note::Last { at, class } => last = json!({"at": utc(at), "result": class.name()}),
        Note::Problem(p) => problem = json!(p.name()),
        Note::Gap(dropped) => gap = json!({"dropped": dropped}),
    }
    json!({
        "on": view.settings.form.on,
        "state": state,
        "waiting": view.waiting,
        "last": last,
        "problem": problem,
        "gap": gap,
    })
}

/// The status as the API shows it.
pub(super) fn body(status: &Status, tx: &TxStatus, view: &OutletView) -> Vec<u8> {
    let last = status.last;
    let answer = json!({
        "format": K_OUT_FORMAT,
        "firmware": status.firmware,
        "time": instant(status.clock),
        "battery": battery(status),
        "storage": storage(status),
        "questions": status.questions,
        "transcription": transcription(tx),
        "outlet": outlet(view),
        "sync": {
            "clock": instant(last.clock),
            "transcription": instant(last.tx),
            "delivery": instant(last.delivery),
            "pull": instant(last.pull),
        },
    });
    // A `Value` of plain numbers, strings and nulls always serialises.
    to_vec(&answer).unwrap_or_default()
}
