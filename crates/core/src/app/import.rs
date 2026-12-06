// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A data file's import in the application: [`App::import_plan`] makes the plan against the agenda in memory,
//! [`App::import_apply`] queues it behind the edits in flight (`app::edit`), and the settings of the
//! file follow the record once the card has it.
//!
//! The record is the plan's one `import` operation, so a power cut leaves the old agenda or the
//! merged one. The plan holds the agenda's journal `seq` it was made at; a job whose agenda has moved
//! on is answered `ChangedSince` and nothing is written ("The list changed. Preview again.").
//! Settings are applied and stored as the Settings screen does (an import never carries a secret).
//!
//! `App::{import_plan, import_apply}` and `Job::Import` in the edit queue: `ChangedSince` for a stale plan,
//! the file's settings applied and stored after `Appended`; `App::zone_applied`. Web event: `WebEvent::Import { ticket, plan: KeptPlan, settings }` (`KeptPlan(Arc<MergePlan>)`,
//! equal by `Arc::ptr_eq`) goes to `App::import_asked` and then `import_apply`; a plan stale when asked is
//! answered `ChangedSince` at once; the preview is not an event but a `Web::app_read` closure over
//! `App::import_plan`.

use std::sync::Arc;

use super::edit::Job;
use super::{App, Effect};
use crate::agenda::edit::Rejected;
use crate::data::import::{plan_merge, Checked, ImportSettings, MergeEnv, MergeError, MergePlan};
use crate::settings::SettingsChange;
use crate::time::{Millis, UnixSecs};
use crate::web::{KeptPlan, Ticket, WebReply};

impl App {
    /// The plan of `file` against the agenda as it is now; `None` while the agenda is not in
    /// memory (ask for it and try again). Changes nothing.
    pub fn import_plan(&self, file: &Checked) -> Option<Result<MergePlan, MergeError>> {
        let agenda = self.agenda()?;
        let entries = &self.agenda_books.entries;
        let on_card = |id| self.list.contains(id) || entries.iter().any(|e| e.id == id);
        let env = MergeEnv {
            device: self.export_device(),
            now: self.tx_clock(self.last_now).utc.unwrap_or(UnixSecs::new(0)),
            seq: self.agenda_seq(),
            on_card: &on_card,
        };
        Some(plan_merge(agenda, file, &env))
    }

    /// Queues the plan: one `import` record, then the file's settings when `settings` is set.
    /// `Err(ChangedSince)` says the agenda has moved since the plan was made. The answer to
    /// `who` follows `Appended` (`Saved`), like every page edit.
    pub fn import_apply(
        &mut self,
        plan: Arc<MergePlan>,
        settings: bool,
        who: Option<Ticket>,
    ) -> Result<(), Rejected> {
        if self.agenda().is_some() && plan.seq() != self.agenda_seq() {
            return Err(Rejected::ChangedSince);
        }
        self.queue_import(Job::Import {
            who,
            plan,
            settings,
        });
        Ok(())
    }

    /// The page's **Import** (`WebEvent::Import`): queued like any page edit; a plan that is stale
    /// when asked is answered at once.
    pub(super) fn import_asked(
        &mut self,
        ticket: Ticket,
        plan: KeptPlan,
        settings: bool,
        fx: &mut Vec<Effect>,
    ) {
        if self.import_apply(plan.0, settings, Some(ticket)).is_err() {
            fx.push(Effect::WebReply(ticket, WebReply::ChangedSince));
        }
    }

    /// Applies and stores the settings of an imported file. The outlet's choices go
    /// onto the form the device holds; the zone follows the rules of a saved zone.
    pub(super) fn import_settings(
        &mut self,
        now: Millis,
        settings: &ImportSettings,
        fx: &mut Vec<Effect>,
    ) {
        let mut changes = settings.changes.clone();
        if let Some(choices) = &settings.outlet {
            changes.push(SettingsChange::Outlet(choices.onto(&self.outlet.form)));
        }
        for change in changes {
            match &change {
                SettingsChange::SetZone(zone) => self.zone_applied(now, *zone, fx),
                other => self.apply_setting(now, other, fx),
            }
            self.pending_settings.push_back((None, change.clone()));
            fx.push(Effect::PersistSettings(change));
        }
    }
}
