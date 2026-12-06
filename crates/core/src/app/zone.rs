// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The first zone saved re-reads what is still ahead: the
//! hook of a written `SetZone`, the offer of the undo and its storage (`zre`). The record itself is
//! planned by `agenda::edit::zone` and sent by the edit queue (`app/edit.rs`).
//!
//! The zone is a state of the `App`: `saved_zone: Option<ZoneName>`, set by `set_zone_name` at boot
//! and by a written `SetZone`; `zone_name` stays the text dates are meant in ("UTC" without one).

use super::{App, Effect};
use crate::agenda::edit::reread_count;
use crate::settings::{SettingsChange, ZoneName};
use crate::time::ClockState;

impl App {
    /// A zone was written. The first one (none was saved) queues the re-read; a different one later
    /// ends the offer of the undo.
    pub(super) fn zone_saved(
        &mut self,
        before: Option<ZoneName>,
        zone: ZoneName,
        fx: &mut Vec<Effect>,
    ) {
        match before {
            None if self.clock == ClockState::Set => self.queue_zone_reread(zone),
            Some(old) if old != zone && self.zone_reread.is_some() => self.zone_persist(None, fx),
            _ => {}
        }
    }

    /// The id of the re-read the page may undo is kept and stored (`zre`; `None` removes it).
    pub(super) fn zone_persist(&mut self, id: Option<u32>, fx: &mut Vec<Effect>) {
        self.zone_reread = id;
        let change = SettingsChange::ZoneReread(id);
        self.pending_settings.push_back((None, change.clone()));
        fx.push(Effect::PersistSettings(change));
    }

    /// How many items the page's undo would put back: 0 when there is no re-read to undo, or the
    /// agenda is not in memory yet (the page asks again).
    pub fn zone_moved(&self) -> u32 {
        let (Some(zone), Some(id), Some(agenda)) =
            (self.saved_zone, self.zone_reread, self.agenda())
        else {
            return 0;
        };
        u32::try_from(reread_count(agenda, zone.as_str(), id)).unwrap_or(u32::MAX)
    }
}
