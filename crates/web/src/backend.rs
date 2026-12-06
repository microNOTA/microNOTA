// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The device contract of the page: what the routes ask of the device. The firmware
//! implements it over the `store` thread and the application (`firmware/src/web.rs`);
//! [`crate::fake::FakeBackend`] implements it on the host.
//!
//! No type here can hold a password: [`SettingsView`] has the saved networks' names only, and
//! [`Status`] names the network in use.
//!
//! `WebBackend::memo_states`.
//!
//! `SettingsView` carries the `UiSettings` and the volume, `Status` the last clock sync.
//! `transcript` and `row_marks` and `tx_status`, `process_again`, `transcribe_all`, `retry`,
//! `check_key`, `key_check` have default bodies; no type holds the key. `probe_power_save` is the
//! upload probe's read of the Wi-Fi power-save mode (feature `probe`).
//! The agenda methods (organising, edits, then tasks, calendar, projects and tags, questions) all
//! have defaults, one heading per area, with their types in `backend/<area>.rs`.

use std::fmt;
use std::io;
use std::net::Ipv4Addr;

use nota_core::about::AboutFacts;
use nota_core::agenda::edit::{Edit, TaskForm};
use nota_core::agenda::model::{ChangeId, EventId, ProjectId, QuestionId, TaskId};
use nota_core::auth::{ApiToken, AuthError, Scope};
use nota_core::battery::BatteryReading;
use nota_core::boot::ResetScope;
use nota_core::cardcrypt::{CardAsk, CardRefusal, CardReply};
use nota_core::connect::oauth::Connect;
use nota_core::connect::{Back, First, SetupAsk, SetupView, Slot};
use nota_core::date::CivilDate;
use nota_core::outlet::wire::{EventRecord, MemoRecord, QuestionRecord, TaskRecord};
use nota_core::params::{UpdateChannel, P_NETWORKS_MAX};
use nota_core::recording::{Meta, RecordingId};
use nota_core::settings::sending::{ConnCard, Stops};
use nota_core::settings::{KeyState, SettingsChange, Ssid, UiSettings, ZoneName};
use nota_core::stats::LastTimes;
use nota_core::time::{Millis, UnixSecs};
use nota_core::transcribe::answer::{Class, Problem};
use nota_core::transcribe::queue::PerState;
use nota_core::transcribe::session::{LastFailure, SkipReason};
use nota_core::transcribe::state::MemoState;
use nota_core::tz::{TzRule, UTC};
use nota_core::usage::{Months, Prices};
use nota_core::vocab::{VocabEdit, Vocabulary};
use nota_core::volume::VolumeLevel;
use nota_core::web::{JoinError, WebReply};

use crate::http::ReadAt;

mod api;
mod auth;
mod calendar;
mod card_crypt;
mod conn;
mod crash;
mod drag;
mod edit;
mod export;
mod import;
mod organise;
mod outlet;
mod projects;
mod questions;
mod stats;
mod summary;
mod tasks;
mod update;

pub use api::{ApiEvents, ApiPage, ApiTasks, ApiWrite, TaskState};
pub use auth::{AuthCell, Writes};
pub use calendar::{
    reminder_text, EventDetail, EventFields, IsoWeek, MonthDay, MonthView, WeekView, YearMonth,
    MONTH_TITLES,
};
pub use card_crypt::CardView;
pub use conn::{ConnRow, FirstSync, SignPanel};
pub use crash::CrashLog;
pub use drag::{DragEnd, DueTask, EventDrag};
pub use edit::EditOutcome;
pub use export::{archive_size, ArchiveSize, Export, ExportMemo, ExportSource};
pub use import::{ImportHold, Kept, PreviewError};
pub use nota_core::data::import::Checked;
pub use nota_core::outlet::existing::View as ExistingView;
pub use organise::{
    ChangeLine, ChangeValue, Linked, MemoFilter, MemoOrg, MemoResult, NextReminder, OrgDone,
    OrgFailure, OrgFailureClass, OrgStatus, QuestionLine, RowOrg,
};
pub use outlet::OutletView;
pub use projects::{children_of, tree, ProjectCard, ProjectEdit, Row, TagChip, TagEdit};
pub use questions::{AnswerRecording, Candidate, PendingChange, WaitingQuestion};
pub use stats::{Done, Stat, Statistics, TaskDate};
pub use summary::SettingsSummary;
pub use tasks::{
    Choice, DoneFilter, DueLabel, SeriesInfo, SeriesRule, TaskChoices, TaskDetail, TaskFilter,
    TaskGroup, TaskLine, TaskPage, TaskSource, REMINDERS_MAX,
};
pub use update::{UpdateAnswer, UpdateCannot, UpdateStart, UpdateView};

/// The device, as the page sees it. Every method may block the worker for at most
/// `K_WEB_REPLY`; the device answers `Failed` (or an error) rather than wait longer.
pub trait WebBackend: Send + Sync {
    /// Recordings newest first from `offset`, at most `count`; the one being captured is not
    /// listed.
    fn list(&self, offset: usize, count: usize) -> Result<ListPage, BackendError>;
    /// A reader for one recording; a later device delete ends it.
    fn open(&self, id: RecordingId) -> Result<RecordingBody, OpenError>;
    /// Through the application.
    fn delete(&self, id: RecordingId) -> WebReply;
    fn status(&self) -> Status;
    /// [`Status::host`] alone: the server asks for it with every request, so a device that has to
    /// look up the rest of the status (the card) answers this one without.
    fn host(&self) -> Option<String> {
        self.status().host
    }
    fn settings(&self) -> SettingsView;
    /// What the settings menu's status lines show, in one call and with no card read. The body asks
    /// the other reads in turn; the firmware answers from one read of the application.
    fn settings_summary(&self) -> SettingsSummary {
        SettingsSummary::read(self)
    }
    /// A validated change, through the application (the device settings too).
    fn change(&self, change: SettingsChange) -> WebReply;
    /// The clock from the browser; refused while the clock is set.
    fn set_clock(&self, utc: UnixSecs) -> WebReply;
    fn join_progress(&self) -> JoinProgress;
    /// The transcription of one memo: its state, and the transcript when there is one. A device
    /// without transcription knows every memo as *not queued*.
    fn transcript(&self, id: RecordingId) -> Result<MemoTx, OpenError> {
        self.open(id).map(|_| MemoTx::not_queued())
    }
    /// The transcription state of each memo, one per id and in its order (the API's list needs
    /// the state and not the preview of the marks).
    fn memo_states(&self, ids: &[RecordingId]) -> Vec<MemoState> {
        self.row_marks(ids).into_iter().map(|m| m.state).collect()
    }
    /// The marks of one page of the list, one per id and in its order: the
    /// state and, for a done memo, the first `K_TX_PREVIEW_BYTES` of the transcript.
    fn row_marks(&self, ids: &[RecordingId]) -> Vec<RowMark> {
        ids.iter().map(|_| RowMark::not_queued()).collect()
    }
    /// The transcription settings and the queue, for the settings group, the list's offer and
    /// the status. A device without transcription is off, without a key.
    fn tx_status(&self) -> TxStatus {
        TxStatus::off()
    }
    /// The memo detail's **process again**: the first step the memo has no result
    /// for (the transcription, else the organising) goes back in its queue. `Saved` = queued,
    /// `AlreadyGone`, or `Failed` for a memo with both steps done (or while the step cannot run).
    fn process_again(&self, _id: RecordingId) -> WebReply {
        WebReply::Failed
    }
    /// **Transcribe all not yet transcribed** for the `count` the confirmation named: another
    /// number now queues nothing and answers `Failed` (each send costs money).
    fn transcribe_all(&self, _count: u32) -> WebReply {
        WebReply::Failed
    }
    /// **Retry** of a pending service problem.
    fn retry(&self) -> WebReply {
        WebReply::Failed
    }
    /// Starts **check key**: `Saved` = started, `Failed` = it cannot run now (no key,
    /// or no home network to reach the service over).
    fn check_key(&self) -> WebReply {
        WebReply::Failed
    }
    /// Where the check stands; the page polls it (the `/setup/join` pattern).
    fn key_check(&self) -> KeyCheck {
        KeyCheck::Idle
    }
    /// The page's **reset** after both questions: `Saved` = the request is made
    /// and the device restarts after the answer has left.
    fn reset(&self, _scope: ResetScope) -> WebReply {
        WebReply::Failed
    }

    // --- The agenda. Every method has a default: a device without the
    // agenda knows no result, no tag and no change. A task adds its methods under its own
    // heading, with its types in `backend/<area>.rs`. ---

    // --- organising and the memos ---

    /// The list narrowed by a tag and a project; with an empty filter it is
    /// [`WebBackend::list`]. Recordings that are the answer to a question are not memos and are
    /// not listed, filter or not; a device without the agenda matches no tag.
    fn list_filtered(
        &self,
        filter: &MemoFilter,
        offset: usize,
        count: usize,
    ) -> Result<ListPage, BackendError> {
        if filter.is_empty() {
            return self.list(offset, count);
        }
        self.list(0, 0).map(|_| ListPage {
            total: 0,
            offset,
            rows: Vec::new(),
        })
    }
    /// The generated title and the organise state of one page of the list, one per id and in its
    /// order.
    fn row_orgs(&self, ids: &[RecordingId]) -> Vec<RowOrg> {
        ids.iter().map(|_| RowOrg::not_organised()).collect()
    }
    /// The organising of one memo and its result when it has one. A recording that
    /// is the answer to a question is not a memo: `NotFound`, like one that is gone.
    fn memo_result(&self, id: RecordingId) -> Result<MemoOrg, OpenError> {
        self.open(id).map(|_| MemoOrg::not_organised())
    }
    /// `ORGANISE`, the counts and the last organising for the settings, the list's offer and the
    /// status.
    fn org_status(&self) -> OrgStatus {
        OrgStatus::off()
    }
    /// **Organise all not yet organised** for the `count` the confirmation named: another number
    /// now queues nothing and answers `Failed` (each request can cost money).
    fn organise_all(&self, _count: u32) -> WebReply {
        WebReply::Failed
    }
    /// The items the undo of the re-read the first zone save made would put back; 0 when there is
    /// none to undo or the agenda is not in memory yet.
    fn zone_moved(&self) -> u32 {
        0
    }
    /// **Undo** of that re-read; `AlreadyGone` = nothing is left to put back.
    fn zone_undo(&self) -> WebReply {
        WebReply::Failed
    }
    /// **Undo** of an applied change. `ChangedSince` = the item was edited after the
    /// change and `anyway` was not set; a second undo answers `Saved`; `AlreadyGone` = the change
    /// or its item is gone.
    fn undo(&self, _change: ChangeId, _anyway: bool) -> WebReply {
        WebReply::Failed
    }

    // --- the edits every agenda form ends in ---

    /// An edit of a task, an event, a project or a tag.
    fn edit(&self, _edit: Edit) -> EditOutcome {
        EditOutcome::Failed
    }

    // --- tasks ---

    /// One page of the list in the order of the device's groups, `count` rows from `offset`. A
    /// device without the agenda lists nothing.
    fn tasks(&self, _filter: &TaskFilter, offset: usize, _count: usize) -> TaskPage {
        TaskPage::empty(offset)
    }
    /// One task with the stamp its form carries back; `None` = not there.
    fn task(&self, _id: TaskId) -> Option<TaskDetail> {
        None
    }
    /// The projects and tags the task form offers.
    fn task_choices(&self) -> TaskChoices {
        TaskChoices::default()
    }
    /// A new series made from the form's fields (the first instance is its due date) and a rule
    /// with its end. The page checked the caps; the application checks them again.
    /// It is one `series.set` record of the application (`Edit::NewSeries`).
    fn new_series(&self, form: TaskForm, series: SeriesRule) -> EditOutcome {
        self.edit(Edit::NewSeries { form, series })
    }
    /// The form's fields and the rule with its end applied to every instance of the series of
    /// task `id` that is not done; done instances stay. `seen` is the stamp of task `id`.
    /// One `series.set` record (`Edit::ChangeSeries`).
    fn change_series(
        &self,
        id: TaskId,
        seen: UnixSecs,
        form: TaskForm,
        series: SeriesRule,
    ) -> EditOutcome {
        self.edit(Edit::ChangeSeries {
            id,
            seen,
            form,
            series,
        })
    }

    // --- the calendar and events ---

    /// One calendar week with its events, and the undated events apart.
    /// A device without the agenda knows no event.
    fn week(&self, _week: IsoWeek) -> Result<WeekView, BackendError> {
        Ok(WeekView::empty())
    }
    /// One calendar month with the events of its dates, and the undated events apart. A device
    /// without the agenda knows no event.
    fn month(&self, month: YearMonth) -> Result<MonthView, BackendError> {
        Ok(MonthView::empty(month))
    }
    /// The events on the days `from..=to` with the values of their forms, in the order they begin
    /// (for the week's or month's `.ics`). A device without the agenda knows none.
    fn calendar_events(
        &self,
        _from: CivilDate,
        _to: CivilDate,
    ) -> Result<Vec<EventDetail>, BackendError> {
        Ok(Vec::new())
    }
    /// One event with the values of its form; `None` = it is not there (any more).
    fn event(&self, _id: EventId) -> Result<Option<EventDetail>, BackendError> {
        Ok(None)
    }

    // --- projects and tags ---

    /// Every project with its counts: `Inbox` first, then in the page's order, archived ones
    /// included. A device without the agenda has none.
    fn projects(&self) -> Vec<ProjectCard> {
        Vec::new()
    }
    /// One project; `None` = not there.
    fn project(&self, _id: ProjectId) -> Option<ProjectCard> {
        None
    }
    /// A project is created, renamed, archived, merged or deleted. The
    /// application keeps the rules of the journal: `Inbox` stays (not renamed, archived, merged
    /// away or deleted), a name matching another project is refused, a merge needs two projects
    /// that exist. A refusal that is not a stale stamp or a missing item is a bare `Failed`.
    fn edit_project(&self, _edit: ProjectEdit) -> EditOutcome {
        EditOutcome::Failed
    }
    /// Every tag with its counts, by name.
    fn tags(&self) -> Vec<TagChip> {
        Vec::new()
    }
    /// The tag a name matches by `normalise::key`; `None` = not there.
    fn tag(&self, _name: &str) -> Option<TagChip> {
        None
    }
    /// A tag is renamed, merged into another or deleted.
    fn edit_tag(&self, _edit: TagEdit) -> EditOutcome {
        EditOutcome::Failed
    }

    // --- questions ---

    /// The waiting questions, oldest first; at most `P_QST_MAX`, so one page.
    fn questions(&self) -> Vec<WaitingQuestion> {
        Vec::new()
    }
    /// One waiting question; `None` = answered, dropped or never there.
    fn question(&self, _id: QuestionId) -> Option<WaitingQuestion> {
        None
    }
    /// **Drop**: the pending change is discarded and the answer recording deleted.
    /// `AlreadyGone` = no such question; `Failed` = the device could not take it.
    fn drop_question(&self, _id: QuestionId) -> WebReply {
        WebReply::Failed
    }
    /// **Yes** on a question with exactly one candidate: `Failed` where it is not
    /// offered or the device could not take it.
    fn yes_question(&self, _id: QuestionId) -> WebReply {
        WebReply::Failed
    }
    /// **Pick** `n` (1 or 2) of the small hours' two days: `Failed` for a
    /// question that is not the days' or an `n` that is neither.
    fn pick_question(&self, _id: QuestionId, _n: u8) -> WebReply {
        WebReply::Failed
    }

    // --- the page password and the API tokens. Their data
    // is an [`AuthCell`] filled when web mode starts; a method writes through the settings and
    // changes the cell only when the write answered `Saved`. A device without the cell has no
    // password and no token, and refuses changes. None of these may log or return a hash. ---

    /// Whether a page password is set.
    fn password_set(&self) -> bool {
        false
    }
    /// The stored `setup.done`: the first setup was done. The page writes
    /// it with `change(SettingsChange::SetupDone)` and this answers `true` once that was `Saved`.
    fn setup_done(&self) -> bool {
        false
    }
    /// Whether `password` is the page password; `false` when none is set. Slow on purpose
    /// (PBKDF2): the gate counts the failures and calls it outside any lock.
    fn check_password(&self, _password: &str) -> bool {
        false
    }
    /// Sets or changes the password (the `P_AUTH_MIN` rule, a fresh salt, one write). The caller
    /// has asked for the current password first when one is set.
    fn set_password(&self, _password: &str) -> Result<(), AuthError> {
        Err(AuthError::Failed)
    }
    /// Removes the password **and every API token**, one write. The page names the
    /// count first (`api_tokens().len()`).
    fn remove_password(&self) -> Result<(), AuthError> {
        Err(AuthError::Failed)
    }
    /// The tokens by name with their made and last-used stamps (`ApiToken::made`, `used`; 0 =
    /// unknown or never); no hash and no text.
    fn api_tokens(&self) -> Vec<ApiToken> {
        Vec::new()
    }
    /// Makes a token named `name` (only while a password is set, at most `P_API_TOKENS`, a free
    /// name) and returns its text, which exists nowhere else.
    fn add_token(&self, _name: &str) -> Result<String, AuthError> {
        Err(AuthError::Failed)
    }
    /// Revokes the token named `name`; the next request with it is refused.
    fn revoke_token(&self, _name: &str) -> Result<(), AuthError> {
        Err(AuthError::Failed)
    }
    /// Whether `text` is a valid token; a match notes the use in RAM only (written once at web
    /// mode's end). No lockout here: the gate counts the failures.
    fn check_token(&self, _text: &str) -> bool {
        false
    }
    /// [`WebBackend::check_token`] that also says what the token may do.
    fn token_scope(&self, text: &str) -> Option<Scope> {
        self.check_token(text).then_some(Scope::Read)
    }
    /// [`WebBackend::add_token`] for a token with `scope` (a backend with no scopes makes a read token).
    fn add_token_scoped(&self, name: &str, _scope: Scope) -> Result<String, AuthError> {
        self.add_token(name)
    }
    /// The stored password could not be read when web mode started (a storage error or a damaged
    /// key): the gate keeps the page closed rather than open it to everyone.
    fn password_unreadable(&self) -> bool {
        false
    }
    /// A login: opens a session at `now` (monotonic, milliseconds since the gate started) and
    /// returns its cookie value (128 random bits as 32 lowercase hex digits); `None` where the
    /// device keeps no sessions.
    fn open_session(&self, _now: Millis) -> Option<String> {
        None
    }
    /// Whether `cookie` is an open login session.
    fn session_open(&self, _cookie: &str) -> bool {
        false
    }
    /// Ends the session of `cookie` (a logout). A password change or removal ends all of them.
    fn close_session(&self, _cookie: &str) {}

    // --- the outlet. The settings are saved with
    // `change(SettingsChange::Outlet / SetOutletToken / RemoveOutletToken)`. ---

    /// The Outlet group's settings and status. A device without the outlet is off.
    fn outlet(&self) -> OutletView {
        OutletView::off()
    }
    /// **Clear**: the outbox is emptied by the `store`; `Saved` = the order is given.
    /// The problem, the last results and the counters stay.
    fn outlet_clear(&self) -> WebReply {
        WebReply::Failed
    }
    /// The two connections as the card and the Connections group show them: the provider, the
    /// status and the last read. A device without connectors (the fake's default) shows two rows
    /// that are not connected.
    fn connections(&self) -> [ConnCard; 2] {
        ConnCard::NONE
    }

    /// The page's **Sync now**: a web-mode session reads every ready connection. `Failed` where the device cannot (the fake's
    /// default; the hotspot, no home network, no ready connection).
    fn conn_sync_now(&self) -> WebReply {
        WebReply::Failed
    }

    /// The rows of the Connections group: [`WebBackend::connections`] with the account, the
    /// reminders switch and the first-sync question. A device that keeps no more shows the card's
    /// words only.
    fn conn_rows(&self) -> [ConnRow; 2] {
        self.connections().map(ConnRow::of_card)
    }

    /// The switch *Remind me of these on the device* of a row: `Saved` when it is stored; `Failed`
    /// for a row that is not connected, while a connector session runs or when the settings refused
    /// it.
    fn conn_remind(&self, _slot: Slot, _on: bool) -> WebReply {
        WebReply::Failed
    }

    /// The answer of a row's first-sync question: `Saved` when it is on the card; `Failed` once the
    /// first read has ended, for a row that is not connected and while a session runs.
    fn conn_first(&self, _slot: Slot, _first: First) -> WebReply {
        WebReply::Failed
    }

    /// **Disconnect**: `Saved` when the secrets are gone from the settings (the links of the connection are
    /// dropped by the device after it); `Failed` for a row that is not connected and while a
    /// connector session runs.
    fn conn_disconnect(&self, _slot: Slot) -> WebReply {
        WebReply::Failed
    }

    /// The CalDAV set-up under way, for the page to poll: none when there is none.
    fn conn_setup(&self) -> Option<SetupView> {
        None
    }

    /// A step of the CalDAV set-up of a row (`SetupAsk`): `Saved` when the look is under way or the choice is stored; `Failed`
    /// where the device cannot now (no home network, a session or another look runs, a row already connected).
    fn conn_setup_ask(&self, _slot: Slot, _ask: SetupAsk) -> WebReply {
        WebReply::Failed
    }

    /// The client ids and the sign-in under way: a device without connectors has none.
    fn sign_panel(&self) -> SignPanel {
        SignPanel::default()
    }

    /// **Connect** of a Google or Microsoft row: the provider's sign-in address to send the browser
    /// to, or `None` where the device cannot now (no client id, a row connected, a session runs, no
    /// address the forwarding page may use). `host` is the request's `Host` header, `own` the
    /// device's own address.
    fn conn_connect(&self, _connect: Connect, _host: Option<&str>, _own: &str) -> Option<String> {
        None
    }

    /// The browser came back with `state` and a code or an error: `Saved` when the state was the
    /// one made, unused and young enough; `Failed` otherwise.
    fn conn_finish(&self, _state: &str, _back: Back) -> WebReply {
        WebReply::Failed
    }

    /// **Send test**: `Saved` = the test is under way (read `outlet().test`),
    /// `Failed` = it could not be asked (not on the home network, no URL or token, one running).
    fn outlet_test(&self) -> WebReply {
        WebReply::Failed
    }

    // --- the prices. They are saved with
    // `change(SettingsChange::Prices(..))`; the reference prices are what a device that never
    // saved any runs with. ---

    /// The prices the costs are computed with.
    fn prices(&self) -> Prices {
        Prices::REFERENCE
    }

    // --- the vocabulary list. ---

    /// The user's list as the application runs with it.
    fn vocabulary(&self) -> Vocabulary {
        Vocabulary::new()
    }
    /// An add or a remove, applied by the application to its newest list: `Saved`; `Invalid(
    /// Invalid::Vocab(..))` names a refused word, `AlreadyGone` a remove of a word that is gone,
    /// `Failed` a write that failed.
    fn vocab_edit(&self, _edit: VocabEdit) -> WebReply {
        WebReply::Failed
    }

    // --- the device API's reads of the agenda. `None` = the agenda is not in memory
    // or the application did not answer within
    // `K_WEB_REPLY`: the API says 503, never an empty list that looks true. They change nothing. ---

    /// One page of the tasks the query names.
    /// One task or event command of the device API (`create`, `change`, `done`, `reopen`, `delete`):
    /// checked and planned as the pull's commands are, applied as a page edit, answered with the item.
    fn api_write_item(&self, _command: nota_core::outlet::wire::Command) -> ApiWrite {
        ApiWrite::Unavailable
    }
    fn api_tasks(&self, _query: &ApiTasks) -> Option<ApiPage<TaskRecord>> {
        None
    }
    /// One page of the events on the days the query names.
    fn api_events(&self, _query: &ApiEvents) -> Option<ApiPage<EventRecord>> {
        None
    }
    /// The waiting questions, oldest first.
    fn api_questions(&self) -> Option<Vec<QuestionRecord>> {
        None
    }
    /// Every project with its counts (as [`WebBackend::projects`]).
    fn api_projects(&self) -> Option<Vec<ProjectCard>> {
        None
    }
    /// Every tag with its counts (as [`WebBackend::tags`]).
    fn api_tags(&self) -> Option<Vec<TagChip>> {
        None
    }

    // --- the data file. `None` = the agenda is
    // not in memory, the card is not there or the device did not answer in time: a 503. ---

    /// The data file, ready to be written piece by piece; a device that can export has
    /// `Export::open(self)` here (it needs a clone of the device's shared state).
    fn export(&self) -> Option<Export> {
        None
    }
    /// The file up to its first memo, made in one read of the agenda (`data::export::front`).
    fn export_front(&self) -> Option<Vec<u8>> {
        None
    }
    /// The records of these memos (their recording and the state of their transcript are given),
    /// one for each and in their order, with the result of those that are organised.
    fn export_records(&self, _memos: &[(Meta, MemoState)]) -> Option<Vec<MemoRecord>> {
        None
    }
    /// The usage months of `STATS.JSN`, read by the `store` and not by the UI thread (the data
    /// file's and the statistics').
    fn export_usage(&self) -> Option<Months> {
        None
    }

    // --- the statistics. `None` = a 503. ---

    /// When each task was made and done (the counts of the statistics come from what is on the
    /// device); read in one pass over the agenda.
    fn stats_tasks(&self) -> Option<Vec<TaskDate>> {
        None
    }

    // --- the crash records. ---

    /// The bytes of the NVS key `crash.rec` (`nota_core::crash::Records::encode`), `None` when the key is
    /// absent. The page decodes them; a blob that does not read back is shown as no records.
    fn crash_blob(&self) -> Option<Vec<u8>> {
        None
    }
    /// An open device that holds a valid core dump (a locked one has no partition for it). Only whether: the
    /// page never reads the dump.
    fn core_dump_kept(&self) -> bool {
        false
    }

    // --- the signing keys. ---

    /// What `ABOUT ›` shows: the chip's lock state, A's and B's versions and the trusted keys with their digests; `None` while the
    /// application has none. The owner's key is added and removed with `change(SettingsChange::{SetOwnerKey, RemoveOwnerKey})`, which
    /// the application refuses (`Failed`) on a chip with secure boot on.
    fn about(&self) -> Option<AboutFacts> {
        None
    }

    // --- the Update section. ---

    /// What the Update section shows; `None` for a device that takes no updates (the section says so).
    fn update_view(&self) -> Option<UpdateView> {
        None
    }
    /// **Check now**: `Saved` = the look is under way (the device joins the home network for it alone and
    /// turns the radio off after it; the result is in the next view), `Failed` = it cannot run now.
    fn update_check_now(&self) -> WebReply {
        WebReply::Failed
    }
    /// The channel: `Saved` = stored, effective at the next look.
    fn update_set_channel(&self, _channel: UpdateChannel) -> WebReply {
        WebReply::Failed
    }
    /// The owner picked this to install: the device fetches a release's manifest (a refusal appears only now, the list does
    /// not fetch ten manifests), runs `Manifest::fit` and `start::can_start`, and answers whether the update could start.
    /// Nothing starts and nothing changes.
    fn update_pick(&self, _start: &UpdateStart) -> UpdateAnswer {
        Err(UpdateCannot::Unavailable)
    }
    /// The owner confirmed (a downgrade's confirmation is the page's, before this): the conditions again, then the update
    /// starts (`install`); `Ok` = it started, the reasons say why not and nothing changed.
    fn update_start(&self, _start: &UpdateStart) -> UpdateAnswer {
        Err(UpdateCannot::Unavailable)
    }

    // --- the Card section. ---

    /// What the Card section shows; `None` for a device that has no card encryption (the section says so).
    fn card_view(&self) -> Option<CardView> {
        None
    }
    /// The owner's step of the switch (the page asked its own confirmation first). `Begin(Encrypted)` is answered with the recovery
    /// code, which the page shows once and never keeps; `Confirm` carries what the owner typed back.
    fn card_ask(&self, _ask: CardAsk) -> CardReply {
        CardReply::Refused(CardRefusal::Failed)
    }

    // --- Send existing data. ---

    /// What **Send existing data** would put into the outbox now, by kind, and whether a run can
    /// start (the confirmation names these counts). A device without the outlet is off.
    fn outlet_existing(&self) -> ExistingView {
        ExistingView::OFF
    }
    /// **Send existing data**: `lines` is the count the confirmation named, `audio` the box for the
    /// recordings' audio. `Saved` = the run is under way, `ChangedSince` = the count is no longer
    /// the one named (ask again), `Failed` = it cannot start.
    fn outlet_send_existing(&self, _lines: u32, _audio: bool) -> WebReply {
        WebReply::Failed
    }

    // --- the undo of command changes. ---

    /// **Undo** of change `n` of `outlet().changes`: a page edit from the line's before-row.
    /// `Saved` = the card has the record, `ChangedSince` = the item was edited since (ask again with
    /// `anyway`), `AlreadyGone` = not listed, undone already or the item is gone, `Invalid` = the
    /// old values no longer fit, `Failed` = it could not be done.
    fn outlet_undo(&self, _n: u32, _anyway: bool) -> WebReply {
        WebReply::Failed
    }

    // --- Import data's preview and apply. The
    // device holds one plan at a time for `K_IMP_HOLD`. ---

    /// Plans the checked file against the agenda as it is now and keeps the plan. `Busy` = the
    /// agenda is not in memory (it is being loaded) or the device did not answer in time.
    fn import_preview(&self, _file: Checked) -> Result<Kept, PreviewError> {
        Err(PreviewError::Busy)
    }
    /// Sets the station's Wi-Fi power-save mode (`none`, `min`, `max`; anything else only reads it)
    /// and returns the mode it had; `None` where the device has no such thing (the upload probe).
    #[cfg(any(test, feature = "probe"))]
    fn probe_power_save(&self, _mode: &str) -> Option<String> {
        None
    }
    /// The plan held, while it is younger than `K_IMP_HOLD`.
    fn import_kept(&self) -> Option<Kept> {
        None
    }
    /// Applies the kept plan `number` as one `import` record; `settings` is the box of the file's
    /// settings. `Saved` = the card has it, `ChangedSince` = the plan is stale, expired or not the
    /// one held ("The list changed. Preview again."), `Failed` = the card refused it.
    fn import_apply(&self, _number: u32, _settings: bool) -> WebReply {
        WebReply::ChangedSince
    }
}

/// The transcription as the page shows it. It holds states and counts, never the key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TxStatus {
    /// `TRANSCRIBE`.
    pub on: bool,
    pub key: KeyState,
    /// The pending service problem.
    pub problem: Option<Problem>,
    /// Memos that were never queued.
    pub not_queued: u32,
    /// The other states.
    pub counts: PerState,
    /// The last successful transcription; `None` when there is none, or the clock was not set.
    pub last_done: Option<UnixSecs>,
    pub last_failure: Option<LastFailure>,
    /// Why the last trigger did nothing, while that is the latest word.
    pub skipped: Option<SkipReason>,
    /// What stops recordings from being sent now: the list of the device's `SENDING ›` card.
    pub sending: Stops,
}

impl TxStatus {
    pub fn off() -> TxStatus {
        TxStatus {
            on: false,
            key: KeyState::NotSet,
            problem: None,
            not_queued: 0,
            counts: PerState::default(),
            last_done: None,
            last_failure: None,
            skipped: None,
            sending: Stops::none(),
        }
    }

    /// Whether a memo can be queued now: `TRANSCRIBE` is on and a key is saved.
    pub fn can_queue(&self) -> bool {
        self.on && self.key != KeyState::NotSet
    }
}

/// The key check's progress.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyCheck {
    Idle,
    Checking,
    Done(KeyCheckResult),
}

/// What the service said to the key check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyCheckResult {
    Accepted,
    Rejected,
    /// The service could not be asked, or answered with something that says nothing of the key.
    Unreachable,
}

/// The transcription of one memo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoTx {
    pub state: MemoState,
    /// Present exactly when the state is *done* and the file could be read.
    pub transcript: Option<Transcript>,
    /// Why a *queued* memo will be tried again: the class of its last failed try, none for a memo
    /// not tried yet or one the network failed.
    pub retry: Option<Class>,
}

impl MemoTx {
    pub fn not_queued() -> MemoTx {
        MemoTx {
            state: MemoState::NotQueued,
            transcript: None,
            retry: None,
        }
    }
}

/// A finished transcript with the time and the model of its `.TXS` line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transcript {
    /// UTF-8, LF line ends, paragraphs apart by one blank line.
    pub text: String,
    /// `None` when the clock was not set (or there is no state line).
    pub at: Option<UnixSecs>,
    /// Empty when there is no state line.
    pub model: String,
}

/// What one list row shows next to the date.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowMark {
    pub state: MemoState,
    /// The beginning of a done memo's transcript, at most `K_TX_PREVIEW_BYTES` cut at a character.
    pub first_words: Option<String>,
}

impl RowMark {
    pub fn not_queued() -> RowMark {
        RowMark {
            state: MemoState::NotQueued,
            first_words: None,
        }
    }
}

/// One page of the recordings list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListPage {
    /// Recordings in all (the one being captured not counted).
    pub total: usize,
    pub offset: usize,
    /// Newest first.
    pub rows: Vec<Meta>,
}

/// Why the list is not available.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendError {
    NoCard,
    /// The device did not answer in time.
    Unavailable,
}

impl fmt::Display for BackendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            BackendError::NoCard => "no card",
            BackendError::Unavailable => "the device did not answer",
        })
    }
}

impl std::error::Error for BackendError {}

/// Why a recording cannot be sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenError {
    /// Not on the card, or being captured.
    NotFound,
    /// No reader is free, or the device did not answer in time.
    Busy,
    Io,
}

impl fmt::Display for OpenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            OpenError::NotFound => "no such recording",
            OpenError::Busy => "the device is busy",
            OpenError::Io => "the card could not be read",
        })
    }
}

impl std::error::Error for OpenError {}

/// An open recording: its size and date when opened, and the reader.
pub struct RecordingBody {
    size: u64,
    recorded_at: Option<UnixSecs>,
    reader: Box<dyn ReadAt>,
}

impl RecordingBody {
    pub fn new(size: u64, recorded_at: Option<UnixSecs>, reader: Box<dyn ReadAt>) -> RecordingBody {
        RecordingBody {
            size,
            recorded_at,
            reader,
        }
    }

    pub fn size(&self) -> u64 {
        self.size
    }

    /// `None` when the clock was not set at the capture (the file name uses the number).
    pub fn recorded_at(&self) -> Option<UnixSecs> {
        self.recorded_at
    }
}

impl ReadAt for RecordingBody {
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        self.reader.read_at(offset, buf)
    }
}

impl fmt::Debug for RecordingBody {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RecordingBody")
            .field("size", &self.size)
            .field("recorded_at", &self.recorded_at)
            .finish_non_exhaustive()
    }
}

/// Free and total card space in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CardSpace {
    pub free: u64,
    pub total: u64,
}

/// The network web mode runs on now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetworkMode {
    Home {
        ssid: Ssid,
    },
    /// The device's own hotspot, by its name (the password is on the device screen only).
    Hotspot {
        ssid: String,
    },
}

/// The status view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub battery: BatteryReading,
    /// `None` without a card.
    pub card: Option<CardSpace>,
    pub recordings: usize,
    /// Questions waiting for an answer: the rail's `07 clarify` counts them.
    pub questions: u32,
    /// The time now, `None` while the clock is not set.
    pub clock: Option<UnixSecs>,
    pub network: NetworkMode,
    pub addr: Ipv4Addr,
    /// The name on the home network (`nota` or the fallback), without `.local`.
    pub host: Option<String>,
    pub firmware: String,
    /// The device lock as the page shows it: `Some(true)` on, `Some(false)` off, `None` while the
    /// device does not tell (no row). Only on or off: the page cannot set, show or clear a pattern
    /// or a PIN.
    pub lock: Option<bool>,
    /// The last clock sync (the device block's; kept on the card,
    /// so it survives a reboot), the last transcription session that reached the service, the last
    /// delivery to the outlet and the last pull; `None` is *never*.
    pub last: LastTimes,
}

/// The settings page's view: names only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsView {
    /// The saved home networks' names, in the order they were added (at most `P_NETWORKS_MAX`).
    pub networks: Vec<Ssid>,
    /// The saved zone; UTC applies without one.
    pub zone: Option<ZoneName>,
    /// The home network web mode runs on now (a saved change applies at the next join).
    pub joined: Option<Ssid>,
    /// The page is served by setup mode's hotspot: a saved network is joined at once.
    pub setup: bool,
    /// The device settings, as the device runs with them.
    pub ui: UiSettings,
    /// The playback volume.
    pub volume: VolumeLevel,
    /// The items the zone undo would put back; 0 offers none. Not part of
    /// [`WebBackend::settings`]: the settings page asks [`WebBackend::zone_moved`].
    pub zone_moved: u32,
}

impl SettingsView {
    /// Whether `ssid` is saved (a save of it updates the entry).
    pub fn has_network(&self, ssid: &Ssid) -> bool {
        self.networks.contains(ssid)
    }

    /// No new name can be saved.
    pub fn is_full(&self) -> bool {
        self.networks.len() >= P_NETWORKS_MAX
    }

    /// The rule every local time on the page is shown in.
    pub fn tz(&self) -> TzRule {
        self.zone.map_or(UTC, ZoneName::rule)
    }
}

/// The setup join, for `/setup/join`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JoinProgress {
    Idle,
    Joining { ssid: Ssid },
    Joined { addr: Ipv4Addr, host: String },
    Failed { ssid: Ssid, error: JoinError },
}

#[cfg(test)]
mod tests;
