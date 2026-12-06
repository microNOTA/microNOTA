// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `GET /api/v1/usage`: the statistics as JSON: per local month and in total, the usage counts (the
//! service's reported ones and the device's estimated ones apart), the money in millionths of a US
//! dollar worked out from the prices in force (which are in the answer), the memos made, the
//! seconds recorded and the tasks made and done. Numbers and fixed words only; no title, name or
//! key is in it.
//!
//! `GET /api/v1/usage` goes over `backend::Statistics`.

use nota_core::outlet::wire::json::{json, to_value, to_vec, Value};
use nota_core::params::K_OUT_FORMAT;

use super::{Failure, Read};
use crate::backend::{Stat, Statistics, WebBackend};
use crate::http::Body;

/// The answer, or why there is none (503: the usage, the agenda or the list did not answer).
pub(super) fn read(backend: &dyn WebBackend) -> Read {
    let stats = Statistics::read(backend).ok_or(Failure::Unavailable)?;
    to_vec(&body(&stats))
        .map(Body::Bytes)
        .map_err(|_| Failure::ReadFailed)
}

fn body(stats: &Statistics) -> Value {
    let months: Vec<Value> = stats
        .months
        .iter()
        .map(|(month, stat)| {
            let mut row = row(stat, stats);
            row["month"] = Value::String(month.to_string());
            row
        })
        .collect();
    json!({
        "format": K_OUT_FORMAT,
        "currency": "USD",
        "unit": "micro",
        "estimate": true,
        "prices": {
            "transcription_per_minute": stats.prices.tx.get(),
            "input_per_million_tokens": stats.prices.input.get(),
            "output_per_million_tokens": stats.prices.output.get(),
        },
        "months": months,
        "earlier": row(&stats.earlier, stats),
        "undated": row(&stats.undated, stats),
        "total": row(&stats.total, stats),
    })
}

fn row(stat: &Stat, stats: &Statistics) -> Value {
    let cost = stat.cost(&stats.prices);
    json!({
        "usage": to_value(stat.usage).unwrap_or(Value::Null),
        "cost": {
            "transcription": cost.tx_micro,
            "organising": cost.org_micro,
            "total": cost.tx_micro.saturating_add(cost.org_micro),
            "estimated": cost.estimated(),
        },
        "memos": stat.memos,
        "recorded_s": stat.recorded_s,
        "tasks_created": stat.created,
        "tasks_done": stat.done,
    })
}
