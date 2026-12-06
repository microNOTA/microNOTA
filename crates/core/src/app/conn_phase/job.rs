// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the page asks of the next session besides a sync: the code of a sign-in **redeemed**, the calendars or lists of the account **listed** for the choose
//! step, and a Google sign-in **revoked** before its row is disconnected, each a row's [`Job`] in the work the session machine is
//! told, and a renewed refresh token stored at the end of the row's turn.
//!
//! * **Redeem.** After the browser's return the sign-in view says *redeeming*; the session redeems the code (the executor adds the
//!   code, its verifier and the client's registration from [`App::conn_signing`], nothing of them is in an order). A granted code
//!   makes the row (and the Tasks row on the same account, when the Connect was for both) with the refresh token in one write;
//!   a refusal or a failure shows in the group. The new row does not sync before a calendar or list is chosen.
//! * **List.** [`App::conn_list_asked`] (the page's choose step for the OAuth kinds) asks for the account's calendars or lists; the
//!   answer is read with [`App::conn_offered`].
//! * **Revoke.** Disconnecting a Google row that owns its sign-in asks the provider to take it back first (the answer does not
//!   hold the disconnect back); every other disconnect is written at once.
//! * **A renewed refresh token** (`Rotated`) is kept and written once, when the row's turn ends or the session does.
//!
//! A job the session could not do (no home network, a stop, a skipped session) is given up: the sign-in shows *no connection*, the
//! disconnect is written without the take-back, the lists are not offered. Nothing here prints a code, a token or a verifier.

use super::{ix, App};
use crate::app::Effect;
use crate::connect::oauth::Signing;
use crate::connect::phase::Job;
use crate::connect::{
    ConnSettings, ConnWork, Epoch, Kind, Outcome, RemoteList, Secret, SignRefusal, SignView, Slot,
};
use crate::settings::{Secret as Wrapped, SettingsChange};
use crate::time::Millis;
use crate::transcribe::session::TriggerKind;
use crate::web::{Ticket, WebReply};

/// A disconnect waiting for the provider's answer to the revoke.
#[derive(Debug, Clone, Copy)]
pub(super) struct Disconnecting {
    ticket: Ticket,
    slot: Slot,
}

/// The calendars or lists the account offered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Offered {
    pub(super) slot: Slot,
    pub(super) lists: Vec<RemoteList>,
}

#[derive(Default)]
pub(super) struct Jobs {
    /// The row whose lists are asked for.
    pub(super) list: Option<Slot>,
    pub(super) offered: Option<Offered>,
    /// The row whose lists could not be had (the session ended without them): the page says so.
    pub(super) failed: Option<Slot>,
    disconnect: Option<Disconnecting>,
    /// A session was asked for the jobs and has not ended.
    triggered: bool,
    /// A renewed refresh token per row, until it is written.
    rotated: [Option<Wrapped<String>>; 2],
}

impl std::fmt::Debug for Jobs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Jobs(list {}, disconnect {}, triggered {})",
            self.list.is_some(),
            self.disconnect.is_some(),
            self.triggered
        )
    }
}

impl App {
    // --- what the machine is told ---------------------------------------------------------------------------------

    /// The jobs of the rows, for `ConnWork`.
    pub(super) fn conn_jobs(&self, work: &mut ConnWork) {
        if let Some(SignView::Redeeming(connect)) = &self.conns.sign.view {
            work.set_job(connect.slot, Job::Redeem);
        }
        if let Some(slot) = self
            .conns
            .jobs
            .list
            .filter(|s| self.connection(*s).is_some())
        {
            work.set_job(slot, Job::List);
        }
        if let Some(pending) = &self.conns.jobs.disconnect {
            work.set_job(pending.slot, Job::Revoke);
        }
    }

    /// The row signed in with OAuth and no calendar or list is chosen yet (no sync meanwhile). The state says so, so a restart
    /// does not forget it.
    pub(super) fn conn_choosing(&self, slot: Slot) -> bool {
        let oauth = self.connection(slot).is_some_and(|s| s.kind.is_oauth());
        let nothing = |state: &crate::connect::ConnState| match slot {
            Slot::Cal => state.cal.is_none(),
            Slot::Task => state.lists.is_empty(),
        };
        oauth && self.conn_state(slot).is_some_and(nothing)
    }

    /// A job waits and no session has been asked for it.
    fn conn_job_waits(&self) -> bool {
        let work = {
            let mut work = ConnWork::default();
            self.conn_jobs(&mut work);
            work
        };
        !self.conns.jobs.triggered && work.starts()
    }

    /// Runs at the end of every event, from the web settle: a job that waits starts a `WebMode` session when nothing runs.
    /// `Some(true)` the session was asked for, `Some(false)` it was refused (the jobs are given up), `None` nothing to do.
    pub(super) fn conn_job_settle(&mut self, now: Millis, home: bool, fx: &mut Vec<Effect>) {
        if !self.conn_job_waits() {
            return;
        }
        if !home {
            // not on the home network: web mode ending gives the jobs up (`conn_jobs_ended`)
            return;
        }
        if self.org_blocked() || self.tx.is_running() {
            return;
        }
        self.conns.jobs.triggered = true;
        self.tx_trigger_with(now, TriggerKind::WebMode, |_| {}, fx);
        if self.tx.last_skip().is_some() {
            self.conns.jobs.triggered = false;
            self.conn_jobs_given_up(fx);
        }
    }

    /// The session ended (or could not start): what it did not do is given up, a renewed refresh token is written.
    pub(in crate::app) fn conn_jobs_ended(&mut self, fx: &mut Vec<Effect>) {
        self.conns.jobs.triggered = false;
        for slot in Slot::ALL {
            self.conn_rotated_store(slot, fx);
        }
        self.conn_jobs_given_up(fx);
    }

    fn conn_jobs_given_up(&mut self, fx: &mut Vec<Effect>) {
        if let Some(pending) = self.conns.jobs.disconnect.take() {
            self.conn_disconnect_write(pending.ticket, pending.slot, fx);
        }
        if let Some(slot) = self.conns.jobs.list.take() {
            self.conns.jobs.failed = Some(slot);
        }
        if matches!(self.conns.sign.view, Some(SignView::Redeeming(_))) {
            self.conns.sign.redeem = None;
            self.conn_sign_failed(SignRefusal::of_error("no_connection"));
        }
    }

    // --- the sign-in ----------------------------------------------------------------------------------------------

    /// The accepted code with the client's registration, for the `tx` thread's redeem; once. `google_secret` is Google's client
    /// secret as the executor read it from the settings (only the flag is the App's).
    pub fn conn_signing(&mut self, google_secret: Option<Secret>) -> Option<Signing> {
        let redeem = self.conns.sign.redeem.take()?;
        let ids = &self.conns.sign.ids;
        let client_id = ids.get(redeem.connect.kind).unwrap_or_default().to_owned();
        let tenant = ids.tenant().to_owned();
        let redirect = self.conn_redirect();
        let secret = google_secret.filter(|_| redeem.connect.kind == Kind::Google);
        Some(Signing::new(redeem, &client_id, &tenant, &redirect, secret))
    }

    /// The registration of a connected row, for a refresh (the executor adds the secret): the client id, the tenant of the row's
    /// settings and the redirect the sign-in used.
    pub fn conn_registration(&self, kind: Kind) -> (String, String, String) {
        let ids = &self.conns.sign.ids;
        (
            ids.get(kind).unwrap_or_default().to_owned(),
            ids.tenant().to_owned(),
            self.conn_redirect(),
        )
    }

    /// The refresh token redeemed: the rows are made, in one write.
    pub(super) fn conn_signed(
        &mut self,
        now: Millis,
        connect: crate::connect::oauth::Connect,
        refresh: Wrapped<String>,
        label: Option<String>,
        fx: &mut Vec<Effect>,
    ) {
        let drawn = self.conns.sign.epoch.take();
        let epoch = drawn.unwrap_or_else(|| Epoch::drawn(now.get()));
        let label = label.unwrap_or_else(|| connect.kind.word().to_owned());
        let tenant = if connect.kind == Kind::Microsoft {
            self.conns.sign.ids.tenant().to_owned()
        } else {
            String::new()
        };
        let mut settings = ConnSettings::new(connect.kind, epoch);
        settings.label.clone_from(&label);
        settings.tenant.clone_from(&tenant);
        let tasks = connect.both.then(|| {
            let mut task = ConnSettings::new(connect.kind, other_epoch(epoch));
            task.label = label;
            task.tenant = tenant;
            task.same_account = true;
            Box::new(task)
        });
        // the Calendar row owns the secret when one sign-in serves both rows
        let (slot, settings) = match &tasks {
            Some(_) => (Slot::Cal, settings),
            None => (connect.slot, settings),
        };
        if settings.validate().is_err() {
            return self.conn_sign_failed(SignRefusal::of_error("not_saved"));
        }
        let change = SettingsChange::ConnectOAuth {
            slot,
            settings: Box::new(settings),
            refresh,
            tasks,
        };
        self.pending_settings.push_back((None, change.clone()));
        fx.push(Effect::PersistSettings(change));
    }

    /// The write of a sign-in's settings (a new connection, or a renewed refresh token) answered; `true` when the change was one
    /// of these.
    pub(in crate::app) fn conn_sign_written(
        &mut self,
        now: Millis,
        change: &SettingsChange,
        written: bool,
        fx: &mut Vec<Effect>,
    ) -> bool {
        match change {
            SettingsChange::ConnSecret { .. } => true,
            SettingsChange::ConnectOAuth {
                slot,
                settings,
                tasks,
                ..
            } => {
                if !written {
                    self.conn_sign_failed(SignRefusal::of_error("not_saved"));
                    return true;
                }
                self.set_connection(now, *slot, Some((**settings).clone()), fx);
                if let Some(task) = tasks {
                    self.set_connection(now, Slot::Task, Some((**task).clone()), fx);
                }
                self.conn_sign_done();
                true
            }
            _ => false,
        }
    }

    /// The redeem's turn ended with a failure that is not the provider's answer (no connection, a certificate, the clock).
    pub(super) fn conn_redeem_failed(&mut self, outcome: Option<Outcome>) {
        let word = match outcome {
            Some(Outcome::Problem(problem)) => problem.name(),
            _ => "no_connection",
        };
        self.conns.sign.redeem = None;
        self.conn_sign_failed(SignRefusal::of_error(word));
    }

    /// The row's turn is the redeem of the sign-in under way.
    pub(super) fn conn_redeeming(&self, slot: Slot) -> bool {
        matches!(&self.conns.sign.view, Some(SignView::Redeeming(c)) if c.slot == slot)
    }

    // --- the lists ------------------------------------------------------------------------------------------------

    /// The page's choose step asks for the account's calendars or lists (an OAuth row on the home network). `Saved` means the
    /// session was asked for; the answer is [`App::conn_offered`].
    pub(in crate::app) fn conn_list_asked(
        &mut self,
        ticket: Ticket,
        slot: Slot,
        fx: &mut Vec<Effect>,
    ) {
        let reply = if self.conn_list_begin(slot) {
            WebReply::Saved
        } else {
            WebReply::Failed
        };
        fx.push(Effect::WebReply(ticket, reply));
    }

    /// The row's lists are asked for, when it is an OAuth row, nothing else of the group is under way and no ask is.
    pub(super) fn conn_list_begin(&mut self, slot: Slot) -> bool {
        let ok = self
            .connection(slot)
            .is_some_and(|s| s.kind.is_oauth() && s.kind.offered())
            && !self.conn_page_busy()
            && self.conns.jobs.list.is_none();
        if ok {
            self.conns.jobs.offered = None;
            self.conns.jobs.failed = None;
            self.conns.jobs.list = Some(slot);
        }
        ok
    }

    /// The calendars or lists the account offered to the last ask of the row; none while the session has not answered.
    pub fn conn_offered(&self, slot: Slot) -> Option<&[RemoteList]> {
        self.conns
            .jobs
            .offered
            .as_ref()
            .filter(|offered| offered.slot == slot)
            .map(|offered| offered.lists.as_slice())
    }

    /// The row's lists are being asked for.
    pub fn conn_listing(&self, slot: Slot) -> bool {
        self.conns.jobs.list == Some(slot)
    }

    pub(super) fn conn_offer_made(&mut self, slot: Slot, lists: Vec<RemoteList>) {
        self.conns.jobs.list = None;
        self.conns.jobs.offered = Some(Offered { slot, lists });
    }

    // --- the disconnect -------------------------------------------------------------------------------------------

    /// Whether disconnecting the row asks the provider to take its sign-in back: Google only, and only for the row that owns the
    /// sign-in with no other row on it.
    fn conn_revokes(&self, slot: Slot) -> bool {
        let Some(settings) = self.connection(slot) else {
            return false;
        };
        let shared_by_other = slot == Slot::Cal
            && self
                .connection(Slot::Task)
                .is_some_and(|task| task.same_account);
        settings.kind == Kind::Google && !settings.same_account && !shared_by_other
    }

    /// The page's **Disconnect**: written at once, or after the provider took the sign-in back.
    pub(super) fn conn_disconnect_asked(
        &mut self,
        ticket: Ticket,
        slot: Slot,
        fx: &mut Vec<Effect>,
    ) {
        if self.conn_revokes(slot) && self.conns.jobs.disconnect.is_none() {
            self.conns.jobs.disconnect = Some(Disconnecting { ticket, slot });
        } else {
            self.conn_disconnect_write(ticket, slot, fx);
        }
    }

    pub(super) fn conn_disconnect_write(
        &mut self,
        ticket: Ticket,
        slot: Slot,
        fx: &mut Vec<Effect>,
    ) {
        let change = SettingsChange::Connection {
            slot,
            settings: None,
        };
        self.pending_settings
            .push_back((Some(ticket), change.clone()));
        fx.push(Effect::PersistSettings(change));
        self.conns.jobs.rotated[ix(slot)] = None;
    }

    /// The take-back was tried: the disconnect is written.
    pub(super) fn conn_revoked(&mut self, slot: Slot, fx: &mut Vec<Effect>) {
        if let Some(pending) = self
            .conns
            .jobs
            .disconnect
            .take()
            .filter(|pending| pending.slot == slot)
        {
            self.conn_disconnect_write(pending.ticket, slot, fx);
        }
    }

    /// A disconnect that waits for the revoke makes the group busy (no other change meanwhile).
    pub(super) fn conn_disconnecting(&self) -> bool {
        self.conns.jobs.disconnect.is_some()
    }

    // --- a renewed refresh token ----------------------------------------------------------------------------------

    pub(in crate::app) fn conn_rotated_kept(&mut self, slot: Slot, refresh: Wrapped<String>) {
        self.conns.jobs.rotated[ix(slot)] = Some(refresh);
    }

    /// Writes the renewed refresh token of the row, once (an equal value is not written by the settings either).
    pub(super) fn conn_rotated_store(&mut self, slot: Slot, fx: &mut Vec<Effect>) {
        let Some(secret) = self.conns.jobs.rotated[ix(slot)].take() else {
            return;
        };
        if self.connection(slot).is_none() {
            return;
        }
        let change = SettingsChange::ConnSecret { slot, secret };
        self.pending_settings.push_back((None, change.clone()));
        fx.push(Effect::PersistSettings(change));
    }
}

/// The epoch of the Tasks row of a sign-in for both rows: another number than the Calendar row's, never zero.
fn other_epoch(epoch: Epoch) -> Epoch {
    Epoch::new(epoch.get() ^ 0x5a5a_5a5a).unwrap_or(epoch)
}
