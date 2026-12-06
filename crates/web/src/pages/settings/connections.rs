// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Connections section: the calendar and task
//! connections first (`pages/conn.rs`), then the outlet's group.

use super::Refused;
use crate::backend::{ConnRow, OutletView, SettingsView, SignPanel};
use crate::html::Html;
use crate::pages::conn::{self, Where};
use crate::pages::outlet;

pub(super) fn section(
    main: &mut Html,
    conns: &[ConnRow; 2],
    sign: &SignPanel,
    out: &OutletView,
    view: &SettingsView,
    refused: Option<Refused<'_>>,
) {
    let refusal = match refused {
        Some(Refused::Outlet(refusal)) => Some(refusal),
        _ => None,
    };
    let home = view.joined.is_some();
    let n8n_pull = out.settings.form.on && out.settings.form.pull;
    conn::group(main, conns, sign, Where { home, n8n_pull });
    outlet::group(main, out, &view.tz(), home, refusal);
}
