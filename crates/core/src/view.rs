// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What each screen shows, as plain data: the input of `nota_ui::view`.
//!
//! The application builds a [`ViewModel`] from its state; nothing here reads a clock or does I/O,
//! and nothing is formatted yet except through the pure functions of `format`. It lives in
//! `nota-core` because the `App` produces it and core may not depend on `nota-ui`.
//!
//! `Preview::OrganiseFailed(reason)` says why an organising failed in the memo detail. Every header
//! view carries `glyph`, set in one place (`App::view()` → `ViewModel::set_glyph`); the memo list
//! has `Mark`, the detail `Preview`; `App::tx_status()` is the page's data.

use std::net::Ipv4Addr;

mod agenda;
mod card;
mod device;
mod drive;
mod lock;
pub use agenda::*;
pub use card::{CardBody, CardKind, MemoCardView, MemoView, SummaryBlock};
pub use device::{
    AboutView, CardBusyView, CardDialogView, CardNotReadableView, InstallDialogView, UpdateRunView,
    UpdateView,
};
pub use drive::DriveView;
pub use lock::{LockCard, LockMark, LockView, PatternName, PinName};

use crate::battery::BatteryReading;
use crate::cardcrypt::{CardFailure, CardFormat};
use crate::connect::Kinds;
use crate::date::Clock;
use crate::format::{fmt_day, fmt_memo_title, fmt_recorded, recorded_local};
use crate::list::ListModel;
use crate::nav::{DialogKind, Label, Rail, RailMode, Screen, SettingsRow, Shortcut};
use crate::organise::answer::OrgReason;
use crate::organise::queue::OrgState;
use crate::params::K_BAND_BARS;
use crate::recording::{Meta, RecordingId};
use crate::settings::sending::{ConnCard, OutletCard, Stops};
use crate::settings::tree::Present;
use crate::settings::{DrawMode, KeyState, Networks, Ssid, UiSettings, ZoneName};
use crate::time::{LocalTime, Millis, UnixSecs};
use crate::transcribe::answer::Class;
use crate::transcribe::preview::Excerpt;
use crate::transcribe::queue::PerState;
use crate::transcribe::session::{Glyph, LastFailure, SkipReason};
use crate::transcribe::state::MemoState;
use crate::tz::TzRule;
use crate::update::check::Refusal;
use crate::update::flow::install::{Failure, Stop as DownloadStop};
use crate::update::flow::start::Missing;
use crate::update::flow::trial::Notice;
use crate::update::shown::UpdateShown;
use crate::update::version::Version;
use crate::usage::Cost;
use crate::volume::VolumeLevel;
use crate::web::{ApInfo, HotspotReason, WebIcon};

/// The recording a screen is about: its number, its own timestamp and the zone to show it in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Subject {
    pub id: RecordingId,
    /// `None` when the clock was not set; an implausible value counts as unknown too.
    pub recorded_at: Option<UnixSecs>,
    pub tz: TzRule,
}

impl Subject {
    /// The local date and time, `None` when it is unknown (the number identifies the recording).
    pub fn local_time(&self) -> Option<LocalTime> {
        recorded_local(self.recorded_at, &self.tz)
    }

    /// The title until a feature gives memos titles: `Memo 048`.
    pub fn title(&self) -> String {
        fmt_memo_title(self.id)
    }

    /// `Thu 22 Oct 14:32`, or `None` when the date is unknown (the row shows the number only).
    pub fn date_time(&self) -> Option<String> {
        fmt_recorded(self.recorded_at, &self.tz)
    }

    /// `22 Oct`, or `None` when the date is unknown.
    pub fn day(&self) -> Option<String> {
        recorded_local(self.recorded_at, &self.tz).map(|local| fmt_day(&local))
    }
}

/// What the memo list shows besides the rows (`Normal`, `Empty` or `NoCard`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemosKind {
    /// Rows around the cursor.
    Normal,
    /// The card has no memos (`No memos yet`).
    Empty,
    /// There is no usable card (`No memory card`).
    NoCard,
}

/// The state shown in the header of the memo list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ListHeader {
    /// Hidden when there is no reading.
    pub battery: BatteryReading,
    /// The web icon while web mode runs.
    pub web: Option<WebIcon>,
    /// The transcription glyph of the header.
    pub glyph: Glyph,
}

/// One visible row of the memo list; `meta` is `None` while its metadata is not loaded yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoRow {
    pub id: RecordingId,
    /// `Memo 048` until a feature gives memos titles.
    pub title: String,
    pub meta: Option<Meta>,
    /// Still being processed: the hatched square before the length. A placeholder state, never
    /// set on a real memo.
    pub processing: bool,
    /// The real transcription state of the memo; `Mark::None` until
    /// [`MemosView::marked`] fills it.
    pub mark: Mark,
}

/// What the mark before a memo's length says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mark {
    /// *Done* and *not queued*.
    #[default]
    None,
    /// *Queued* or *working*: the hatched square.
    Pending,
    Failed,
    NoSpeech,
    /// *Set aside*: stopped, waiting for a hand (`RETRY`).
    SetAside,
}

impl Mark {
    pub const fn of(state: MemoState) -> Mark {
        match state {
            MemoState::NotQueued | MemoState::Done => Mark::None,
            MemoState::Queued | MemoState::Working => Mark::Pending,
            MemoState::Failed(_) => Mark::Failed,
            MemoState::SetAside(_) => Mark::SetAside,
            MemoState::NoSpeech => Mark::NoSpeech,
        }
    }

    /// The mark from both states of a memo: hatched while it is *queued* or
    /// *working* for transcription **or** organising, the failure mark for either failure, and
    ///  the set-aside mark for a memo set aside in either step; the steps are
    /// exclusive, so the ranking only settles a memo that somehow shows both (a failure first).
    pub fn of_both(tx: MemoState, org: OrgState) -> Mark {
        let org = match org {
            OrgState::Queued | OrgState::Working => Mark::Pending,
            OrgState::Failed(_) => Mark::Failed,
            OrgState::SetAside(_) => Mark::SetAside,
            OrgState::NotOrganised | OrgState::Organised => Mark::None,
        };
        match (Mark::of(tx), org) {
            (Mark::Failed, _) | (_, Mark::Failed) => Mark::Failed,
            (Mark::SetAside, _) | (_, Mark::SetAside) => Mark::SetAside,
            (Mark::Pending, _) | (_, Mark::Pending) => Mark::Pending,
            (mark, _) => mark,
        }
    }
}

/// The memo list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemosView {
    pub kind: MemosKind,
    /// Newest first, at most `K_WINDOW` rows; empty unless `kind` is `Normal`.
    pub rows: Vec<MemoRow>,
    /// Index into `rows` of the cursor row.
    pub cursor: Option<usize>,
    /// 1-based position of the cursor and the number of memos (`3/12` in the header).
    pub position: Option<(usize, usize)>,
    /// Whether more memos follow the last row (the list shows the hint of the next row).
    pub more_below: bool,
    pub header: ListHeader,
    pub rail: Rail,
    pub tz: TzRule,
}

impl MemosView {
    /// The visible rows of `model` with whatever metadata it has cached. For `Empty` and `NoCard`
    /// the list has no rows, whatever the model holds.
    pub fn from_model(
        kind: MemosKind,
        model: &ListModel,
        header: ListHeader,
        rail: Rail,
        tz: TzRule,
    ) -> Self {
        let shows_rows = kind == MemosKind::Normal;
        let window = model.window();
        let rows = if shows_rows {
            window
                .rows
                .iter()
                .map(|&id| MemoRow {
                    id,
                    title: fmt_memo_title(id),
                    meta: model.meta(id).copied(),
                    processing: false,
                    mark: Mark::None,
                })
                .collect()
        } else {
            Vec::new()
        };
        MemosView {
            kind,
            rows,
            cursor: window.selected_row.filter(|_| shows_rows),
            position: model.position().filter(|_| shows_rows),
            more_below: window.more_below && shows_rows,
            header,
            rail,
            tz,
        }
    }

    /// The rows with the marks of the memos' transcription and organising states.
    #[must_use]
    pub fn marked(mut self, mark_of: impl Fn(RecordingId) -> Mark) -> MemosView {
        for row in &mut self.rows {
            row.mark = mark_of(row.id);
        }
        self
    }

    /// The rows with the memos' generated titles; a memo without one keeps `Memo 048`.
    #[must_use]
    pub fn titled(mut self, title_of: impl Fn(RecordingId) -> Option<String>) -> MemosView {
        for row in &mut self.rows {
            if let Some(title) = title_of(row.id) {
                row.title = title;
            }
        }
        self
    }
}

/// The memo count of Home: the real number, or `NO CARD`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoCount {
    Count(u32),
    NoCard,
    /// The list has not been read yet (the time sync runs before it); the count is left out.
    Loading,
}

/// The numbers of Home's stat strip: the open tasks due today or overdue and
/// today's events not yet ended. `None` in the view while neither the index nor the agenda is at
/// hand or the clock is not set. Waiting questions are the Menu's alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HomeStats {
    pub tasks: u32,
    pub events: u32,
}

/// The Home screen: the date big, the clock small, the memo count, the
/// timeline band and the stat strip. `now` is the local time of the draw; `None` when the clock is not set (the
/// date lines then say `Clock` / `not set` and the clock is absent). The battery percent of the
/// strip's `BAT` value comes from `battery`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HomeView {
    pub now: Option<LocalTime>,
    pub memos: MemoCount,
    pub stats: Option<HomeStats>,
    pub battery: BatteryReading,
    /// The web icon while web mode runs.
    pub web: Option<WebIcon>,
    pub rail: Rail,
    /// The Home shortcuts of A and B as they act in this build (their words are the A and B
    /// short labels).
    pub shortcuts: [crate::nav::Shortcut; 2],
    /// The transcription glyph of the header.
    pub glyph: Glyph,
    /// Today's timed events for the idle band, ordered by start; empty
    /// without a clock, without an index or agenda, and on a day without a timed event.
    pub timeline: Vec<Span>,
    /// The clock is set and no zone is saved: the mark that says so.
    pub zone_missing: bool,
    /// Encryption is on and the card in use is plain, by the owner's choice of `PLAIN`: the inverted
    /// `PLAIN CARD` mark where `NO ZONE` stands; it comes first when both hold.
    pub plain_card: bool,
    /// Battery saver holds: the strip's caption reads `SAVER` for `BAT`.
    pub saver: bool,
    /// A release is on offer: the update mark in the header's right group.
    pub update: bool,
}

/// The line of Standby that names what comes next: the next reminder, else the next event today or tomorrow, else
/// nothing (`StandbyView::next_event` is `None`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NextEvent {
    /// The next reminder, whatever its distance: `days_ahead` local days from today and the minute
    /// of the day it goes off.
    Reminder {
        days_ahead: u32,
        minute: u16,
        title: String,
    },
    /// The first event that has not ended, today (`days_ahead` 0) or tomorrow; `minute` is `None`
    /// for an all-day event.
    Event {
        days_ahead: u32,
        minute: Option<u16>,
        title: String,
    },
}

impl NextEvent {
    /// The same line without its title (the lock screen hides it).
    pub fn untitled(self) -> NextEvent {
        match self {
            NextEvent::Reminder {
                days_ahead, minute, ..
            } => NextEvent::Reminder {
                days_ahead,
                minute,
                title: String::new(),
            },
            NextEvent::Event {
                days_ahead, minute, ..
            } => NextEvent::Event {
                days_ahead,
                minute,
                title: String::new(),
            },
        }
    }
}

/// The Standby screen, the last frame before deep sleep: static, no
/// chrome, inverted. `now` as on Home; `battery_pct` is absent without a reading; `next_event`
/// is absent while the agenda is unknown or holds nothing to name; `to_transcribe` is the queue
/// count (0 with `TRANSCRIBE` off) that the next-event line shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StandbyView {
    pub battery_pct: Option<u8>,
    pub now: Option<LocalTime>,
    pub next_event: Option<NextEvent>,
    pub to_transcribe: u32,
    /// Today's timed events for the dotted band, as on Home.
    pub timeline: Vec<Span>,
    /// Battery saver holds: `SAVER` stands before the percent.
    pub saver: bool,
}

/// The level band of a recording: one bar per `P_LEVEL_WINDOW`,
/// filling from the left; once `K_BAND_BARS` bars are shown the oldest leaves at the left and the
/// newest stands at the right.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Band {
    bars: [u8; K_BAND_BARS],
    len: usize,
}

impl Band {
    /// No bar yet: the band of a recording that just started.
    pub const EMPTY: Band = Band {
        bars: [0; K_BAND_BARS],
        len: 0,
    };

    /// Adds the bar of the window that just ended, `height` pixels tall; scrolls once the band
    /// is full.
    pub fn push(&mut self, height: u8) {
        if self.len == K_BAND_BARS {
            self.bars.copy_within(1.., 0);
            self.len -= 1;
        }
        self.bars[self.len] = height;
        self.len += 1;
    }

    /// The bars shown, oldest first.
    pub fn bars(&self) -> &[u8] {
        &self.bars[..self.len]
    }
}

/// The tallest bar of the level band in pixels.
pub const BAR_MAX: u8 = 56;

/// The height of the bar for a window whose loudest sample had this absolute value: 9 px per doubling of the peak (6 dB) from 1 024 up, so the board's quiet room
/// (peaks of 450 to 1 000) is a 1 px hair, a whisper (1 000 to 3 000) 9 to 18 px, speech (4 000
/// to 15 000) 27 to 36 px and a clipped peak the full 56. Tuned on the board:
/// the first table, which began at 64, drew the room 10 to 15 px high; the second (7 px steps, 40
/// px band) left whisper and speech 14 px apart and speech almost full.
pub const fn bar_height(peak: u16) -> u8 {
    let bits = (u16::BITS - peak.leading_zeros()) as u8;
    match bits {
        0..=10 => 1,
        11..=15 => 9 * (bits - 10),
        _ => BAR_MAX,
    }
}

/// The recording screen, also shown while the capture starts: the new memo's
/// number in the header, the elapsed time and the level band.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecordingView {
    pub id: RecordingId,
    /// Whole seconds recorded; the screen shows them rounded down to a multiple of `P_REC_TICK`.
    pub elapsed_secs: u64,
    pub band: Band,
    /// The transcription glyph of the header.
    pub glyph: Glyph,
}

/// The playback state of the memo detail: a field of the view, not a screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayState {
    Playing,
    Paused,
    /// Nothing plays: the detail was just opened or the playback ended.
    Stopped,
}

/// Segments of the player's bar.
pub const PLAY_SEGMENTS: u8 = 10;

/// The segments the playback has passed: `elapsed ÷ length` of the bar, rounded down, so a
/// segment is played once its share is over. The bar is drawn from this, and the tick renders only
/// when it changes.
pub fn play_segments(elapsed_secs: u64, length_secs: u64) -> u8 {
    let done = elapsed_secs.min(length_secs) * u64::from(PLAY_SEGMENTS);
    done.checked_div(length_secs).unwrap_or(0) as u8
}

/// What the memo detail shows under its title: the start of the transcript,
/// or the memo's state in words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Preview {
    /// The first `K_TX_PREVIEW_BYTES` of the transcript, whole characters. The lines are wrapped
    /// by the screen with its own font (`transcribe::preview::preview`): core cannot
    /// measure text.
    Text(Excerpt),
    /// No transcript to show: *not queued*, *queued*, *working*, *no speech*, *failed*.
    State(MemoState),
    /// A queued memo whose last try failed for a reason that is not the network: `Will retry` and
    /// why.
    WillRetry(Class),
    /// A queued memo that battery saver holds back: `Waiting: battery saver`.
    BatterySaver,
    /// The organising of the memo failed for good: the reason in words, in place of the
    /// transcript (the page has the
    /// organise block).
    OrganiseFailed(OrgReason),
}

impl Preview {
    /// The memo is set aside: two state lines and a `RETRY` row on its detail.
    pub const fn is_set_aside(&self) -> bool {
        matches!(
            self,
            Preview::State(MemoState::SetAside(_))
                | Preview::OrganiseFailed(OrgReason::Transient(_))
        )
    }
}

impl Default for Preview {
    fn default() -> Preview {
        Preview::State(MemoState::NotQueued)
    }
}

/// The memo detail: the memo, its playback strip, the transcript's start and
/// the `DELETE` row. `length_secs` is the memo's length and the playback's total. `cursor` is the
/// item the cursor is on: 0 the playback strip, last the `DELETE` row, a set-aside
/// memo's `RETRY` between them (`nav::DetailItem::of`). The summary block is gone: the summary
/// view is its place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoDetailView {
    pub subject: Subject,
    /// `Memo 048` until a feature gives memos titles.
    pub title: String,
    pub length_secs: u64,
    pub play: PlayState,
    pub elapsed_secs: u64,
    pub cursor: usize,
    /// The transcript's start or the state in words.
    pub preview: Preview,
    pub battery: BatteryReading,
    /// The web icon while web mode runs.
    pub web: Option<WebIcon>,
    pub rail: Rail,
    /// The transcription glyph of the header.
    pub glyph: Glyph,
    /// The short chord's word, the view it leads to.
    pub chord: Option<Label>,
}

impl MemoDetailView {
    /// The `RETRY` row is on: the memo is set aside.
    pub const fn retry(&self) -> bool {
        self.preview.is_set_aside()
    }
}

/// A dialog over the screen it was opened from: the question
/// is about the memo `subject`; `under` gives the rail, the battery and the web icon the dialog
/// keeps, and is where the dialog returns to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DialogView {
    pub kind: DialogKind,
    pub subject: Subject,
    pub length_secs: u64,
    /// The title of the item the dialog is about: the changed item of `UndoAnyway`; `None` for the dialogs that are about the memo.
    pub item: Option<String>,
    pub under: Box<ViewModel>,
}

/// The reset dialogs: about the device, not a memo.
/// `scope` says which question is up: `Reset the device?`, `Reset device and card?` or `Remove the page password?`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResetDialogView {
    pub scope: crate::boot::ResetScope,
    /// Card encryption is on: the line under the question says what happens to the card.
    pub encrypted: bool,
    pub under: Box<ViewModel>,
}

/// What a toast says: every message but
/// `Unsupported`, which stays a full screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToastKind {
    /// Stays until the time sync ends: the one toast without a countdown.
    SettingClock,
    /// The card is full: `kept` says whether the recording that was running was saved.
    CardFull {
        kept: bool,
    },
    /// The recording reached `P_MAX_REC` and was kept.
    RecordingLimit,
    NoCard,
    SaveFailed,
    /// The recording was shorter than the minimum and was discarded.
    TooShort,
    CannotPlay,
    /// The device sleeps after it.
    BatteryLow,
    DeleteFailed,
    /// Web mode cannot start: the battery is below `P_WEB_BAT_MIN`.
    WebBatteryTooLow,
    /// Web mode ended because the battery fell below `P_WEB_BAT_MIN`.
    WebClosedBatteryLow,
    /// Joining the network saved in setup failed, on the setup screen.
    SetupJoinFailed(Ssid),
    /// An action on sample data.
    NotYet,
    /// The service refused the API key; the queue waits for a new key or a retry.
    TxKeyRejected,
    /// The service says the account has no credit.
    TxNoCredit,
    /// The `API KEY` row only shows the state; the key is set on the page.
    SetOnThePage,
    /// The user's own actions on the agenda, and only those: a task marked
    /// done, reopened, a change undone, a question dropped.
    Done,
    Reopened,
    Undone,
    Dropped,
    /// `RETRY` put a set-aside memo back in the queue: `MEMO` over `Queued`.
    Queued,
    /// A memo's result was refused because the agenda is full: shown
    /// once per sync session, not a user's own action.
    AgendaFull,
    /// The commands of a pull changed `n` items: shown only with the screen on,
    /// `3 changes from n8n` over `UNDO ON THE PAGE`.
    Pulled(u32),
    /// A session's reads changed `n` items on the device: shown only with the screen on,
    /// the provider or two over `3 changes` over `UNDO ON THE PAGE`.
    Synced(u32, Kinds),
    /// `USB FLASH` was asked while a recording or a playback runs: the
    /// restart would cut a memo, so the row does nothing.
    UsbFlashBusy,
    /// The recording gesture on the drive screen: `Eject first`.
    EjectFirst,
    /// The card was repaired when the drive ended: `Card repaired` over Home.
    CardRepaired,
    /// The marker `n` was set: the `MARK` row of the `fieldlog` build.
    #[cfg(feature = "fieldlog")]
    Mark(u8),
    /// `START` found a condition missing: `CAN'T UPDATE` over the plain words.
    UpdateMissing(Missing),
    /// A download stopped with its part kept: `DOWNLOAD PAUSED`.
    UpdatePaused(DownloadStop),
    /// The image failed its check, A runs on: `UPDATE STOPPED` over the refusal and `<running> STAYS`.
    UpdateRefused {
        why: Refusal,
        stays: Version,
    },
    /// The update did not go on, A runs on: `UPDATE STOPPED` over the failure and `<running> STAYS`.
    UpdateFailed {
        why: Failure,
        stays: Version,
    },
    /// The card was formatted and is ready: `Encrypted card ready` over `STARTS EMPTY`, or `Card
    /// ready` over `NOT ENCRYPTED`.
    CardReady(CardFormat),
    /// A card another device encrypted was opened with its recovery code: `Encrypted card opened` over `FILES KEPT`.
    CardAdopted,
    /// The format ended without a usable card (agent's wording): `Card not formatted` over `TRY AGAIN`, or the card's own
    /// case (went away, too small, too big).
    CardFailed(CardFailure),
    /// Shown once after the restart: `Updated to Y`, or `Update to X failed` / `Back on Y`.
    UpdateNotice(Notice),
}

impl ToastKind {
    /// Whether the toast dismisses itself after `P_TOAST` (and shows the countdown).
    pub fn timed(&self) -> bool {
        *self != ToastKind::SettingClock
    }
}

/// A toast over the current screen: `countdown` is the number of the five
/// segments still filled (`None` for a toast without a timeout).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToastView {
    pub kind: ToastKind,
    pub countdown: Option<u8>,
}

impl ToastView {
    /// The segments of a countdown that has not started (`nota_ui::components` draws five).
    pub const FULL: u8 = 5;

    /// The toast as it is drawn when it appears: a timed one with a full countdown, `SettingClock`
    /// without one. The application redraws it with one segment fewer every fifth of `P_TOAST`.
    pub fn new(kind: ToastKind) -> ToastView {
        let countdown = kind.timed().then_some(ToastView::FULL);
        ToastView { kind, countdown }
    }
}

/// The three views of the setup and hotspot screens, cycled by an B short press.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SetupPage {
    /// The join code for the hotspot.
    Join,
    /// The page code for the page's address.
    Page,
    /// Hotspot name, password and address as text.
    Text,
}

impl SetupPage {
    pub const ALL: [SetupPage; 3] = [SetupPage::Join, SetupPage::Page, SetupPage::Text];

    /// The view an B short press leads on to; after the text view the join code again.
    pub const fn next(self) -> SetupPage {
        match self {
            SetupPage::Join => SetupPage::Page,
            SetupPage::Page => SetupPage::Text,
            SetupPage::Text => SetupPage::Join,
        }
    }

    /// The view B long leads back to; before the join code the text view.
    pub const fn prev(self) -> SetupPage {
        match self {
            SetupPage::Join => SetupPage::Text,
            SetupPage::Page => SetupPage::Join,
            SetupPage::Text => SetupPage::Page,
        }
    }

    /// 1-based position, shown as "1/3".
    pub const fn number(self) -> usize {
        match self {
            SetupPage::Join => 1,
            SetupPage::Page => 2,
            SetupPage::Text => 3,
        }
    }
}

/// The setup screen ([`HotspotReason::Setup`]) or the hotspot screen
/// ([`HotspotReason::Fallback`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetupView {
    pub kind: HotspotReason,
    pub page: SetupPage,
    /// The password is a `Secret`, so `Debug` of the view never shows it.
    pub ap: ApInfo,
    /// The first setup is still to be done: the page screen says so.
    pub first_run: bool,
    pub battery: BatteryReading,
    pub rail: Rail,
    /// The transcription glyph of the header.
    pub glyph: Glyph,
}

/// The web ready screen: the page by name, by number and as the
/// page code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebReadyView {
    /// The name announced on the home network, without `.local` (`P_HOSTNAME` or the fallback
    /// name).
    pub name: String,
    pub addr: Ipv4Addr,
    /// The first setup is still to be done: the caption says so.
    pub first_run: bool,
    pub battery: BatteryReading,
    pub rail: Rail,
    /// The transcription glyph of the header.
    pub glyph: Glyph,
}

/// "Connecting to <ssid>" while the home network is joined.
/// With several saved networks the choice is made by the scan, so no name is known yet (`None`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JoiningView {
    pub ssid: Option<Ssid>,
    pub battery: BatteryReading,
    pub rail: Rail,
    /// The transcription glyph of the header.
    pub glyph: Glyph,
}

/// The firmware's version as the Settings footer shows it (`FW 0.1.0`): the
/// workspace's crates share one version, a test keeps it equal to the `firmware` package's.
pub const FIRMWARE_VERSION: &str = env!("CARGO_PKG_VERSION");

/// An entry of the Menu: the sections but Home, then Settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuEntry {
    Memos,
    Tasks,
    Calendar,
    Projects,
    /// The waiting questions.
    Questions,
    Settings,
}

impl MenuEntry {
    /// The screen the entry opens.
    pub const fn screen(self) -> Screen {
        match self {
            MenuEntry::Memos => Screen::Memos,
            MenuEntry::Tasks => Screen::Tasks,
            MenuEntry::Calendar => Screen::Calendar,
            MenuEntry::Projects => Screen::Projects,
            MenuEntry::Questions => Screen::Questions,
            MenuEntry::Settings => Screen::SETTINGS,
        }
    }
}

/// The count right of a Menu entry: the memo count, or the real count of an agenda row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuCount {
    Memos(MemoCount),
    /// The real count of an agenda row, plain like the memo count.
    Real(u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MenuRow {
    pub entry: MenuEntry,
    /// `None` for Settings and for the agenda rows whose count is `MenuView::counts`.
    pub count: Option<MenuCount>,
}

/// The real counts of the Menu's agenda rows: open tasks, today's events,
/// projects that are not archived and waiting questions. `None` in the view while neither the
/// index nor the agenda is at hand or the clock is not set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MenuCounts {
    pub tasks: u32,
    pub events: u32,
    pub projects: u32,
    pub questions: u32,
}

impl MenuCounts {
    /// The count of an agenda row; `None` for Memos and Settings.
    pub fn of(&self, entry: MenuEntry) -> Option<u32> {
        match entry {
            MenuEntry::Tasks => Some(self.tasks),
            MenuEntry::Calendar => Some(self.events),
            MenuEntry::Projects => Some(self.projects),
            MenuEntry::Questions => Some(self.questions),
            MenuEntry::Memos | MenuEntry::Settings => None,
        }
    }
}

/// The Menu: numbered rows, the cursor on one of them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuView {
    pub rows: Vec<MenuRow>,
    /// The real counts of the agenda rows, `05 Clarify` included, drawn plain; a row has no count while they are `None`.
    pub counts: Option<MenuCounts>,
    /// Index into `rows`.
    pub cursor: usize,
    pub battery: BatteryReading,
    pub rail: Rail,
    /// The transcription glyph of the header.
    pub glyph: Glyph,
}

impl MenuView {
    /// The rows in the Menu's order: Memos with the real count, Tasks,
    /// Calendar, Projects, Questions, Settings; the agenda rows take their counts from `counts`.
    pub fn new(memos: MemoCount, cursor: usize, battery: BatteryReading, rail: Rail) -> MenuView {
        let rows = vec![
            MenuRow {
                entry: MenuEntry::Memos,
                count: Some(MenuCount::Memos(memos)),
            },
            MenuRow {
                entry: MenuEntry::Tasks,
                count: None,
            },
            MenuRow {
                entry: MenuEntry::Calendar,
                count: None,
            },
            MenuRow {
                entry: MenuEntry::Projects,
                count: None,
            },
            MenuRow {
                entry: MenuEntry::Questions,
                count: None,
            },
            MenuRow {
                entry: MenuEntry::Settings,
                count: None,
            },
        ];
        MenuView {
            cursor: cursor.min(rows.len() - 1),
            rows,
            counts: None,
            battery,
            rail,
            glyph: Default::default(),
        }
    }

    /// What is drawn right of `row`: the real count of an agenda row when `counts` has it, else
    /// the row's own (the memo count, none).
    pub fn count_of(&self, row: &MenuRow) -> Option<MenuCount> {
        match self.counts.and_then(|counts| counts.of(row.entry)) {
            Some(n) => Some(MenuCount::Real(n)),
            None => row.count,
        }
    }
}

pub use crate::settings::tree::{SettingKey, SettingsLevel};

/// What the `WIFI` row says: a network's name at most, never a password.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WifiState {
    /// Web mode is on and the home network is joined.
    Joined(Ssid),
    /// Web mode is on and the scan or the join is under way.
    Joining,
    /// Web mode runs the device's own hotspot.
    Hotspot,
    /// Web mode is off: the row is hatched and shows how many networks are saved (`NOT SET UP`
    /// for none).
    Off { saved: usize },
}

impl WifiState {
    /// Web mode is off with `networks` saved: only their number reaches the view.
    pub fn off(networks: &Networks) -> WifiState {
        WifiState::Off {
            saved: networks.len(),
        }
    }
}

/// What the `WEB UI` row says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WebUi {
    Off,
    /// Web mode runs, the page has no address yet.
    Starting,
    /// `ON` and the page's address.
    On(Ipv4Addr),
}

/// The value side of a Settings row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingValue {
    Wifi(WifiState),
    /// The saved zone, `None` while no zone is saved (the `ZONE` row).
    Zone(Option<ZoneName>),
    Web(WebUi),
    /// A stepper with a cell per level, filled up to the level.
    Volume(VolumeLevel),
    /// `500 MS`.
    Millis(Millis),
    /// `20 S`.
    Seconds(Millis),
    Toggle(bool),
    /// `30 MIN`, `1 H`, `2 H` (the `EVENT LENGTH` row).
    EventLen(Millis),
    /// `07:00` (the `MORNING` row).
    Morning(Clock),
    /// A plain number (`REFRESH`: `80`).
    Count(u8),
    /// `NORMAL` / `FAST` / `SUPER FAST` (the `DRAW MODE` row).
    Draw(DrawMode),
    /// `AUTO` / `SLIM` (the `RAIL` row).
    RailMode(RailMode),
    /// A Home shortcut's word (`OFF` for none).
    Shortcut(Shortcut),
    /// `SEEN`, or a hatched `NEW` (the `TUTORIAL` row).
    Tutorial {
        seen: bool,
    },
    /// `NOT SET`, `SET`, `REJECTED`, `NO CREDIT` (the `API KEY` row).
    Key(KeyState),
    /// No value: a row that does something (the rows of `RESET ›`).
    Action,
    /// A sub-menu row: the sign that B long opens a level.
    Menu,
    /// `UPDATE ›`: the running version, or the offered one on an ink
    /// chip, then the sub-menu sign.
    Update {
        running: Version,
        offered: Option<Version>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingRow {
    pub key: SettingKey,
    pub value: SettingValue,
}

/// What the Settings rows show, gathered once per view: a row's value is the same at every
/// level (a moved row keeps its value).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingState {
    pub wifi: WifiState,
    /// The saved zone, `None` while none is saved.
    pub zone: Option<ZoneName>,
    pub web: WebUi,
    pub volume: VolumeLevel,
    pub ui: UiSettings,
    /// `TRANSCRIBE`.
    pub transcribe: bool,
    /// The `API KEY` row's state.
    pub key: KeyState,
    /// `ORGANISE`.
    pub organise: bool,
    /// The update's state; `None` leaves `UPDATE ›` out (no row before it works).
    pub update: Option<UpdateShown>,
    /// `ABOUT ›` is in the tree: the executor gave its facts.
    pub about: bool,
    /// `LOCK` is in the tree: the executor gave the lock's state; `Some(true)` while a lock is on.
    pub lock: Option<bool>,
    /// The chip was read and is not open: `RESET ›` has no `USB FLASH`.
    pub chip_closed: bool,
    /// A developer build: `ADVANCED ›` has the `USB DRIVE` row.
    pub drive_row: bool,
}

impl SettingState {
    /// `wifi` and `web` with every other value at its default: no zone, the default volume and
    /// device settings, `TRANSCRIBE` off without a key, `ORGANISE` on.
    pub fn new(wifi: WifiState, web: WebUi) -> SettingState {
        SettingState {
            wifi,
            zone: None,
            web,
            volume: VolumeLevel::DEFAULT,
            ui: UiSettings::DEFAULT,
            transcribe: false,
            key: KeyState::NotSet,
            organise: true,
            update: None,
            about: false,
            lock: None,
            chip_closed: false,
            drive_row: false,
        }
    }

    /// The rows that are in the tree (`settings::tree::Present`).
    pub fn present(&self) -> Present {
        Present {
            update: self.update.is_some(),
            about: self.about,
            lock: self.lock.is_some(),
            chip_closed: self.chip_closed,
            drive_row: self.drive_row,
        }
    }

    /// The value side of `key`.
    pub fn value(&self, key: SettingKey) -> SettingValue {
        let ui = &self.ui;
        match key {
            SettingKey::Wifi => SettingValue::Wifi(self.wifi.clone()),
            SettingKey::Zone => SettingValue::Zone(self.zone),
            SettingKey::WebUi => SettingValue::Web(self.web),
            SettingKey::Volume => SettingValue::Volume(self.volume),
            SettingKey::Sleep => SettingValue::Seconds(ui.sleep),
            SettingKey::Invert => SettingValue::Toggle(ui.invert),
            SettingKey::Hold => SettingValue::Millis(ui.hold),
            SettingKey::Refresh => SettingValue::Count(ui.refresh),
            SettingKey::Rail => SettingValue::RailMode(ui.rail),
            SettingKey::ShortcutA => SettingValue::Shortcut(ui.shortcuts[0]),
            SettingKey::ShortcutB => SettingValue::Shortcut(ui.shortcuts[1]),
            SettingKey::Tutorial => SettingValue::Tutorial {
                seen: ui.tutorial_seen,
            },
            SettingKey::Transcribe => SettingValue::Toggle(self.transcribe),
            SettingKey::ApiKey => SettingValue::Key(self.key),
            SettingKey::Organise => SettingValue::Toggle(self.organise),
            SettingKey::Reminders => SettingValue::Toggle(!ui.reminders.is_off()),
            SettingKey::BatterySaver => SettingValue::Toggle(ui.battery_saver),
            SettingKey::Advanced => SettingValue::Toggle(ui.advanced),
            SettingKey::DrawMode => SettingValue::Draw(ui.draw),
            SettingKey::EventLen => SettingValue::EventLen(ui.event_len),
            SettingKey::Morning => SettingValue::Morning(ui.morning),
            SettingKey::Lock => SettingValue::Toggle(self.lock.unwrap_or(false)),
            SettingKey::Menu(_) | SettingKey::Sending | SettingKey::Costs | SettingKey::About => {
                SettingValue::Menu
            }
            SettingKey::Update => {
                self.update
                    .as_ref()
                    .map_or(SettingValue::Menu, |update| SettingValue::Update {
                        running: update.running.clone(),
                        offered: update.offered().cloned(),
                    })
            }
            SettingKey::ResetSettings
            | SettingKey::ResetAll
            | SettingKey::ResetPassword
            | SettingKey::UsbFlash
            | SettingKey::UsbDrive => SettingValue::Action,
            #[cfg(feature = "fieldlog")]
            SettingKey::Mark => SettingValue::Action,
        }
    }

    /// The rows of `level` with their values ([`crate::settings::tree::rows`]).
    pub fn rows(&self, level: SettingsLevel) -> Vec<SettingRow> {
        crate::settings::tree::rows(level, &self.ui, self.present())
            .iter()
            .map(|&key| SettingRow {
                key,
                value: self.value(key),
            })
            .collect()
    }
}

/// The Settings screen: one row per setting, the cursor on one of them, the
/// firmware version in the footer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsView {
    /// The level on show; the header names it.
    pub level: SettingsLevel,
    pub rows: Vec<SettingRow>,
    /// Index into `rows`.
    pub cursor: usize,
    /// [`FIRMWARE_VERSION`] on the device.
    pub fw: &'static str,
    pub battery: BatteryReading,
    pub rail: Rail,
    /// The transcription glyph of the header.
    pub glyph: Glyph,
}

impl SettingsView {
    /// The row under the cursor only shows state (`WIFI`): B long is unlabelled.
    pub fn read_only_row(&self) -> bool {
        self.rows
            .get(self.cursor)
            .is_some_and(|row| matches!(row.key, SettingKey::Wifi | SettingKey::Zone))
    }

    /// What B long does on the row under the cursor, for its label.
    pub fn settings_row(&self) -> SettingsRow {
        self.rows
            .get(self.cursor)
            .map_or(SettingsRow::Normal, |row| row.key.row_kind())
    }
}

/// The tutorial: one of `P_TUTORIAL_CARDS` cards in the
/// dialog's look over the dimmed content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TutorialView {
    /// The card on show, from 0.
    pub card: usize,
    pub cards: usize,
    pub battery: BatteryReading,
    pub rail: Rail,
    /// The transcription glyph of the header.
    pub glyph: Glyph,
}

/// The `SENDING ›` card: when recordings go online and what stops it now; the
/// same [`Stops`] feed the page's settings section ([`TxStatusView::sending`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SendingView {
    pub stops: Stops,
    /// The outlet's state and last delivery, the card's second page.
    pub outlet: OutletCard,
    /// The Calendar and the Tasks connection, the card's third page.
    pub conns: [ConnCard; 2],
    /// The page on show: 0 the transcription's, 1 the outlet's, 2 the connections'.
    pub page: usize,
    pub battery: BatteryReading,
    pub rail: Rail,
    /// The transcription glyph of the header.
    pub glyph: Glyph,
}

/// The `COSTS ›` card: two blocks, the
/// local month now and everything counted. The amounts are [`Cost`]s: the card shows each part's
/// cents, the sum of the two and, for a block that holds estimates, the `~`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CostsView {
    pub month: Cost,
    pub total: Cost,
    pub battery: BatteryReading,
    pub rail: Rail,
    /// The transcription glyph of the header.
    pub glyph: Glyph,
}

impl CostsView {
    /// Whether `~ SOME USE ESTIMATED` is drawn: a block holds an estimate (the total holds the
    /// month, so the month alone cannot be the only one).
    pub const fn any_estimated(&self) -> bool {
        self.month.estimated() || self.total.estimated()
    }
}

/// One screen's worth of state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ViewModel {
    Home(HomeView),
    Standby(StandbyView),
    Menu(MenuView),
    Settings(SettingsView),
    Tutorial(TutorialView),
    /// The big card of `SENDING ›`.
    Sending(SendingView),
    /// The card of `COSTS ›`.
    Costs(CostsView),
    /// The `UPDATE` card.
    Update(UpdateView),
    /// The card of `ABOUT ›`.
    About(AboutView),
    /// The `LOCK` row's options card, pattern card and combination lock.
    Lock(LockView),
    /// The card on the computer: the USB drive's screen.
    Drive(DriveView),
    /// The update running: the list of steps.
    UpdateRun(UpdateRunView),
    /// The question before an install.
    InstallDialog(InstallDialogView),
    /// The card being formatted, no label works.
    CardBusy(CardBusyView),
    /// "Card not readable".
    CardNotReadable(CardNotReadableView),
    /// `Erase and encrypt it?` / `Erase and format it?`.
    CardDialog(CardDialogView),
    Memos(MemosView),
    Recording(RecordingView),
    MemoDetail(MemoDetailView),
    /// The memo detail of a memo with a result: pills and one panel.
    Workbench(WorkbenchView),
    /// The memo screen's transcript and summary in the big card.
    MemoCard(MemoCardView),
    /// The Calendar's day view.
    CalendarDay(CalendarView),
    /// The Calendar's week and month views.
    CalendarWeek(WeekView),
    CalendarMonth(MonthView),
    /// The Calendar's list of undated events.
    Undated(UndatedView),
    /// The event detail.
    Event(EventView),
    /// Tasks and a project's tasks from the agenda.
    TaskList(TasksView),
    /// Projects from the agenda.
    ProjectList(ProjectsView),
    /// The Questions list, a question and the Reminder.
    QuestionList(QuestionsView),
    Question(QuestionView),
    Reminder(ReminderView),
    Dialog(DialogView),
    /// A screen with a toast over it (an overlay, not a screen).
    Toast {
        under: Box<ViewModel>,
        toast: ToastView,
    },
    /// The screen below with the title of its cursor row scrolled `offset` pixels to the left
    /// : only while a scroll has moved; at rest the view is bare.
    Scrolled {
        under: Box<ViewModel>,
        offset: i32,
    },
    /// The board lacks the flash or PSRAM this firmware needs: a full screen.
    Unsupported,
    /// The hello screen of a new owner: no chrome, nothing to carry.
    Hello,
    /// YES on the `USB FLASH` question: a full screen, no chrome, drawn once
    /// before the board restarts into the ROM's loader, where the panel stays as it is.
    UsbFlash,
    /// One of the two reset questions.
    ResetDialog(ResetDialogView),
    Setup(SetupView),
    Ready(WebReadyView),
    Joining(JoiningView),
}

impl ViewModel {
    /// The glyph of the header this view carries; `None` for a screen
    /// without a header. A dialog and a toast give the one of the screen below.
    pub fn glyph(&self) -> Option<Glyph> {
        match self {
            ViewModel::Home(v) => Some(v.glyph),
            ViewModel::Menu(v) => Some(v.glyph),
            ViewModel::Settings(v) => Some(v.glyph),
            ViewModel::Tutorial(v) => Some(v.glyph),
            ViewModel::Sending(v) => Some(v.glyph),
            ViewModel::Costs(v) => Some(v.glyph),
            ViewModel::Update(v) => Some(v.glyph),
            ViewModel::About(v) => Some(v.glyph),
            ViewModel::Lock(v) => Some(v.glyph),
            ViewModel::UpdateRun(v) => Some(v.glyph),
            ViewModel::CardBusy(v) => Some(v.glyph),
            ViewModel::CardNotReadable(v) => Some(v.glyph),
            ViewModel::Drive(v) => Some(v.glyph),
            ViewModel::Memos(v) => Some(v.header.glyph),
            ViewModel::Recording(v) => Some(v.glyph),
            ViewModel::MemoDetail(v) => Some(v.glyph),
            ViewModel::Workbench(v) => Some(v.chrome.glyph),
            ViewModel::MemoCard(v) => Some(v.chrome.glyph),
            ViewModel::CalendarDay(v) => Some(v.chrome.glyph),
            ViewModel::CalendarWeek(v) => Some(v.chrome.glyph),
            ViewModel::CalendarMonth(v) => Some(v.chrome.glyph),
            ViewModel::Undated(v) => Some(v.chrome.glyph),
            ViewModel::Event(v) => Some(v.chrome.glyph),
            ViewModel::TaskList(v) => Some(v.chrome.glyph),
            ViewModel::ProjectList(v) => Some(v.chrome.glyph),
            ViewModel::QuestionList(v) => Some(v.chrome.glyph),
            ViewModel::Question(v) => Some(v.chrome.glyph),
            ViewModel::Reminder(v) => Some(v.chrome.glyph),
            ViewModel::Setup(v) => Some(v.glyph),
            ViewModel::Ready(v) => Some(v.glyph),
            ViewModel::Joining(v) => Some(v.glyph),
            ViewModel::Dialog(v) => v.under.glyph(),
            ViewModel::ResetDialog(v) => v.under.glyph(),
            ViewModel::InstallDialog(v) => v.under.glyph(),
            ViewModel::CardDialog(v) => v.under.glyph(),
            ViewModel::Toast { under, .. } | ViewModel::Scrolled { under, .. } => under.glyph(),
            ViewModel::Standby(_)
            | ViewModel::Unsupported
            | ViewModel::Hello
            | ViewModel::UsbFlash => None,
        }
    }

    /// Sets the glyph of every header the view holds (the dialog's screen below, a toast's).
    pub fn set_glyph(&mut self, glyph: Glyph) {
        match self {
            ViewModel::Home(v) => v.glyph = glyph,
            ViewModel::Menu(v) => v.glyph = glyph,
            ViewModel::Settings(v) => v.glyph = glyph,
            ViewModel::Tutorial(v) => v.glyph = glyph,
            ViewModel::Sending(v) => v.glyph = glyph,
            ViewModel::Costs(v) => v.glyph = glyph,
            ViewModel::Update(v) => v.glyph = glyph,
            ViewModel::About(v) => v.glyph = glyph,
            ViewModel::Lock(v) => v.glyph = glyph,
            ViewModel::UpdateRun(v) => v.glyph = glyph,
            ViewModel::CardBusy(v) => v.glyph = glyph,
            ViewModel::CardNotReadable(v) => v.glyph = glyph,
            ViewModel::Drive(v) => v.glyph = glyph,
            ViewModel::Memos(v) => v.header.glyph = glyph,
            ViewModel::Recording(v) => v.glyph = glyph,
            ViewModel::MemoDetail(v) => v.glyph = glyph,
            ViewModel::Workbench(v) => v.chrome.glyph = glyph,
            ViewModel::MemoCard(v) => v.chrome.glyph = glyph,
            ViewModel::CalendarDay(v) => v.chrome.glyph = glyph,
            ViewModel::CalendarWeek(v) => v.chrome.glyph = glyph,
            ViewModel::CalendarMonth(v) => v.chrome.glyph = glyph,
            ViewModel::Undated(v) => v.chrome.glyph = glyph,
            ViewModel::Event(v) => v.chrome.glyph = glyph,
            ViewModel::TaskList(v) => v.chrome.glyph = glyph,
            ViewModel::ProjectList(v) => v.chrome.glyph = glyph,
            ViewModel::QuestionList(v) => v.chrome.glyph = glyph,
            ViewModel::Question(v) => v.chrome.glyph = glyph,
            ViewModel::Reminder(v) => v.chrome.glyph = glyph,
            ViewModel::Setup(v) => v.glyph = glyph,
            ViewModel::Ready(v) => v.glyph = glyph,
            ViewModel::Joining(v) => v.glyph = glyph,
            ViewModel::Dialog(v) => v.under.set_glyph(glyph),
            ViewModel::ResetDialog(v) => v.under.set_glyph(glyph),
            ViewModel::InstallDialog(v) => v.under.set_glyph(glyph),
            ViewModel::CardDialog(v) => v.under.set_glyph(glyph),
            ViewModel::Toast { under, .. } | ViewModel::Scrolled { under, .. } => {
                under.set_glyph(glyph);
            }
            ViewModel::Standby(_)
            | ViewModel::Unsupported
            | ViewModel::Hello
            | ViewModel::UsbFlash => {}
        }
    }
}

/// What the status page shows of transcription, as the application knows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TxStatusView {
    pub transcribe: bool,
    pub key: KeyState,
    pub counts: PerState,
    /// When the newest transcript of this boot was stored.
    pub last_done: Option<UnixSecs>,
    pub last_failure: Option<LastFailure>,
    /// Why the last trigger did nothing, if it did.
    pub last_skip: Option<SkipReason>,
    /// What stops sending now, as the `SENDING ›` card lists it: the page's
    /// settings section shows the same.
    pub sending: Stops,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connect::Kind;
    use crate::list::Select;
    use crate::params::{P_EVT_LEN, P_MORNING};
    use crate::time::UnixSecs;
    use crate::tz::UTC;

    #[test]
    fn the_player_has_ten_segments_and_a_segment_is_played_once_its_share_is_over() {
        // 56 s of 185 s is three, 55 s two; never past the end, no length no bar
        assert_eq!(play_segments(0, 185), 0);
        assert_eq!(play_segments(55, 185), 2);
        assert_eq!(play_segments(56, 185), 3);
        assert_eq!(play_segments(111, 185), 6);
        assert_eq!(play_segments(185, 185), 10);
        assert_eq!(play_segments(400, 185), 10);
        assert_eq!(play_segments(5, 0), 0);
        // a 30 s memo: a new segment every 3 s, ten in all
        let steps = (0..=30).filter(|&s| s > 0 && play_segments(s, 30) != play_segments(s - 1, 30));
        assert_eq!(steps.count(), 10);
    }

    fn id(n: u32) -> RecordingId {
        RecordingId::new(n).expect("valid id")
    }

    fn header() -> ListHeader {
        ListHeader {
            battery: BatteryReading::none(),
            web: None,
            glyph: Default::default(),
        }
    }

    fn model(count: u32, select: Select) -> ListModel {
        let mut model = ListModel::new();
        model.load((1..=count).map(id), select);
        model
    }

    #[test]
    fn a_subject_names_itself_by_date_or_number() {
        let at = LocalTime::new(2025, 10, 16, 18, 20, 0).expect("valid");
        let known = Subject {
            id: id(42),
            recorded_at: Some(crate::tz::unix_from_civil(&at)),
            tz: UTC,
        };
        assert_eq!(known.local_time(), Some(at));
        assert_eq!(known.title(), "Memo 042");
        assert_eq!(known.date_time().as_deref(), Some("Thu 16 Oct 18:20"));
        let unknown = Subject {
            recorded_at: None,
            ..known
        };
        assert_eq!(unknown.local_time(), None);
        assert_eq!(unknown.title(), "Memo 042");
        assert_eq!(unknown.date_time(), None);
    }

    #[test]
    fn the_rows_are_the_window_of_the_model_newest_first() {
        let model = model(12, Select::Id(id(7)));
        let view = MemosView::from_model(MemosKind::Normal, &model, header(), Rail::Expanded, UTC);
        let numbers: Vec<_> = view.rows.iter().map(|r| r.id.number()).collect();
        assert_eq!(numbers, [9, 8, 7, 6, 5, 4]);
        assert_eq!(view.cursor, Some(2));
        assert_eq!(view.position, Some((6, 12)));
        assert!(view.more_below, "the memos 3 to 1 follow");
        assert_eq!(view.rows[0].title, "Memo 009");
        assert!(
            view.rows.iter().all(|r| !r.processing),
            "never on a real memo"
        );
    }

    #[test]
    fn cached_metadata_is_attached_to_its_row() {
        let mut model = model(3, Select::First);
        let meta = Meta::new(id(2), 44 + 32_000 * 5, Some(UnixSecs::new(1_760_000_000)));
        model.insert_meta(meta.expect("meta"));
        let view = MemosView::from_model(MemosKind::Normal, &model, header(), Rail::Expanded, UTC);
        let metas: Vec<_> = view.rows.iter().map(|r| r.meta.is_some()).collect();
        assert_eq!(metas, [false, true, false]);
    }

    #[test]
    fn the_band_fills_from_the_left_then_scrolls() {
        let mut band = Band::EMPTY;
        assert!(band.bars().is_empty());
        for height in 1..=3 {
            band.push(height);
        }
        assert_eq!(band.bars(), [1, 2, 3]);
        for height in 4..=K_BAND_BARS as u8 {
            band.push(height);
        }
        assert_eq!(band.bars().len(), K_BAND_BARS);
        assert_eq!(band.bars()[K_BAND_BARS - 1], K_BAND_BARS as u8);
        band.push(99);
        let expected: Vec<u8> = (2..=K_BAND_BARS as u8).chain([99]).collect();
        assert_eq!(
            band.bars(),
            expected,
            "the oldest left, the newest at the right"
        );
        for _ in 0..K_BAND_BARS {
            band.push(5);
        }
        assert_eq!(band.bars(), [5; K_BAND_BARS]);
    }

    #[test]
    fn the_bar_height_grows_by_a_step_per_6_db_and_stays_inside_the_band() {
        assert_eq!(bar_height(0), 1);
        assert_eq!(
            bar_height(1_023),
            1,
            "a quiet room (peaks of 450 to 1 000 on the board)"
        );
        assert_eq!(bar_height(1_024), 9, "a whisper");
        assert_eq!(bar_height(2_047), 9);
        assert_eq!(bar_height(2_048), 18);
        assert_eq!(bar_height(6_000), 27, "speech");
        assert_eq!(bar_height(12_000), 36);
        assert_eq!(bar_height(i16::MAX as u16), 45);
        assert_eq!(bar_height(32_768), BAR_MAX, "a clipped peak");
        assert_eq!(bar_height(u16::MAX), BAR_MAX);
        let mut last = 0;
        for peak in (0..=u16::MAX).step_by(7) {
            let height = bar_height(peak);
            assert!((1..=BAR_MAX).contains(&height), "{peak}");
            assert!(height >= last, "never falls as the peak rises: {peak}");
            last = height;
        }
        for bits in 10..14u32 {
            let low = bar_height(1 << bits);
            let high = bar_height(1 << (bits + 1));
            assert_eq!(high - low, 9, "one step per doubling at {bits} bits");
        }
    }

    #[test]
    fn a_toast_is_drawn_with_a_full_countdown_unless_it_waits_for_the_sync() {
        let timed = ToastView::new(ToastKind::NotYet);
        assert_eq!(timed.countdown, Some(ToastView::FULL));
        assert_eq!(ToastView::new(ToastKind::SettingClock).countdown, None);
        assert!(!ToastKind::SettingClock.timed());
        for kind in [
            ToastKind::CardFull { kept: true },
            ToastKind::RecordingLimit,
            ToastKind::NoCard,
            ToastKind::SaveFailed,
            ToastKind::TooShort,
            ToastKind::CannotPlay,
            ToastKind::BatteryLow,
            ToastKind::DeleteFailed,
            ToastKind::WebBatteryTooLow,
            ToastKind::WebClosedBatteryLow,
            ToastKind::NotYet,
            ToastKind::TxKeyRejected,
            ToastKind::TxNoCredit,
            ToastKind::AgendaFull,
            ToastKind::Pulled(3),
            ToastKind::Synced(3, Kinds::one(Kind::Google)),
            ToastKind::UsbFlashBusy,
            ToastKind::EjectFirst,
            ToastKind::CardRepaired,
        ] {
            assert!(kind.timed(), "{kind:?}");
        }
    }

    #[test]
    fn the_setup_views_cycle_join_page_text() {
        let order: Vec<_> = SetupPage::ALL.iter().map(|p| p.next()).collect();
        assert_eq!(order, [SetupPage::Page, SetupPage::Text, SetupPage::Join]);
        let numbers: Vec<_> = SetupPage::ALL.iter().map(|p| p.number()).collect();
        assert_eq!(numbers, [1, 2, 3]);
    }

    #[test]
    fn the_setup_view_never_prints_the_password() {
        let view = SetupView {
            kind: HotspotReason::Setup,
            page: SetupPage::Text,
            ap: ApInfo {
                ssid: "NOTA-3F2A".to_string(),
                pass: crate::settings::Secret::new("k7mq2xpa9d".to_string()),
                addr: Ipv4Addr::new(192, 168, 4, 1),
            },
            first_run: false,
            battery: BatteryReading::none(),
            rail: Rail::Expanded,
            glyph: Default::default(),
        };
        for text in [format!("{view:?}"), format!("{view:#?}")] {
            assert!(!text.contains("k7mq2xpa9d"), "{text}");
            assert!(text.contains("NOTA-3F2A") && text.contains("***"), "{text}");
        }
    }

    #[test]
    fn the_menu_lists_memos_tasks_calendar_projects_questions_then_settings() {
        let full = MenuView::new(
            MemoCount::Count(47),
            2,
            BatteryReading::none(),
            Rail::Expanded,
        );
        let entries: Vec<_> = full.rows.iter().map(|r| r.entry).collect();
        assert_eq!(
            entries,
            [
                MenuEntry::Memos,
                MenuEntry::Tasks,
                MenuEntry::Calendar,
                MenuEntry::Projects,
                MenuEntry::Questions,
                MenuEntry::Settings
            ]
        );
        let counts: Vec<_> = full.rows.iter().map(|r| r.count).collect();
        assert_eq!(
            counts,
            [
                Some(MenuCount::Memos(MemoCount::Count(47))),
                None,
                None,
                None,
                None,
                None
            ]
        );
        assert_eq!(full.cursor, 2);
        let real = MenuView::new(MemoCount::NoCard, 9, BatteryReading::none(), Rail::Expanded);
        assert_eq!(
            real.cursor, 5,
            "a cursor past the end stays on the last row"
        );
        assert_eq!(MenuEntry::Settings.screen(), Screen::SETTINGS);
        assert_eq!(MenuEntry::Questions.screen(), Screen::Questions);
    }

    #[test]
    fn a_real_count_is_drawn_for_the_agenda_rows_only() {
        let mut menu = MenuView::new(
            MemoCount::Count(47),
            0,
            BatteryReading::none(),
            Rail::Expanded,
        );
        let of = |menu: &MenuView| -> Vec<Option<MenuCount>> {
            menu.rows.iter().map(|row| menu.count_of(row)).collect()
        };
        assert_eq!(of(&menu)[1], None, "no count until the counts are at hand");
        assert_eq!(of(&menu)[4], None, "no count until the counts are at hand");
        menu.counts = Some(MenuCounts {
            tasks: 5,
            events: 6,
            projects: 7,
            questions: 8,
        });
        assert_eq!(
            of(&menu),
            [
                Some(MenuCount::Memos(MemoCount::Count(47))),
                Some(MenuCount::Real(5)),
                Some(MenuCount::Real(6)),
                Some(MenuCount::Real(7)),
                Some(MenuCount::Real(8)),
                None,
            ]
        );
    }

    #[test]
    fn the_settings_rows_of_each_level_carry_their_values() {
        let state = SettingState::new(WifiState::Hotspot, WebUi::Off);
        let top = state.rows(SettingsLevel::Top);
        let keys: Vec<_> = top.iter().map(|r| r.key).collect();
        assert_eq!(
            keys,
            [
                SettingKey::Wifi,
                SettingKey::Zone,
                SettingKey::WebUi,
                SettingKey::Volume,
                SettingKey::Sleep,
                SettingKey::Transcribe,
                SettingKey::Sending,
                SettingKey::Organise,
                SettingKey::Costs,
                SettingKey::Reminders,
                SettingKey::BatterySaver,
                SettingKey::Menu(SettingsLevel::Defaults),
                SettingKey::Menu(SettingsLevel::Display),
                SettingKey::Menu(SettingsLevel::Buttons),
                SettingKey::Tutorial,
                SettingKey::Advanced,
                SettingKey::Menu(SettingsLevel::Reset),
            ]
        );
        assert_eq!(
            top[4].value,
            SettingValue::Seconds(UiSettings::DEFAULT.sleep)
        );
        assert_eq!(top[6].value, SettingValue::Menu);
        assert_eq!(top[7].value, SettingValue::Toggle(true));
        assert_eq!(top[8].value, SettingValue::Menu, "COSTS ›");
        assert_eq!(top[9].value, SettingValue::Toggle(true));
        assert_eq!(top[10].value, SettingValue::Toggle(true));
        assert_eq!(top[11].value, SettingValue::Menu);
        assert_eq!(top[14].value, SettingValue::Tutorial { seen: false });
        assert_eq!(top[15].value, SettingValue::Toggle(false));
        let defaults = state.rows(SettingsLevel::Defaults);
        assert_eq!(
            defaults.iter().map(|r| &r.value).collect::<Vec<_>>(),
            [
                &SettingValue::EventLen(P_EVT_LEN),
                &SettingValue::Morning(P_MORNING),
            ]
        );
        let display = state.rows(SettingsLevel::Display);
        assert_eq!(
            display.iter().map(|r| &r.value).collect::<Vec<_>>(),
            [
                &SettingValue::Toggle(false),
                &SettingValue::RailMode(UiSettings::DEFAULT.rail),
                &SettingValue::Count(80),
            ]
        );
        let buttons = state.rows(SettingsLevel::Buttons);
        assert_eq!(
            buttons[0].value,
            SettingValue::Millis(UiSettings::DEFAULT.hold)
        );
        assert_eq!(
            state.rows(SettingsLevel::Advanced)[0].value,
            SettingValue::Key(KeyState::NotSet)
        );
        assert_eq!(
            state.rows(SettingsLevel::Advanced)[1].value,
            SettingValue::Draw(DrawMode::Normal)
        );
        assert!(state
            .rows(SettingsLevel::Reset)
            .iter()
            .all(|r| r.value == SettingValue::Action));
        let view = |cursor| SettingsView {
            level: SettingsLevel::Top,
            rows: top.clone(),
            cursor,
            fw: FIRMWARE_VERSION,
            battery: BatteryReading::none(),
            rail: Rail::Expanded,
            glyph: Default::default(),
        };
        let read_only: Vec<_> = (0..top.len()).map(|c| view(c).read_only_row()).collect();
        assert_eq!(read_only.iter().filter(|r| **r).count(), 2);
        assert!(
            read_only[0] && read_only[1],
            "only WIFI and ZONE show state alone"
        );
    }

    /// The Settings view never holds a password; the saved networks reach it as
    /// their number and the joined one as its name (whose `Debug` hides even that).
    #[test]
    fn the_settings_view_never_prints_a_password() {
        let mut networks = Networks::new();
        for (name, pass) in [("Home", "k7mq2xpa9d"), ("Office", "zz81secret")] {
            let input = crate::settings::NetworkInput::parse(name, pass).expect("valid network");
            networks.save(input).expect("room");
        }
        let joined = networks.iter().next().expect("one").ssid.clone();
        for wifi in [WifiState::off(&networks), WifiState::Joined(joined)] {
            let view = SettingsView {
                level: SettingsLevel::Top,
                rows: SettingState::new(wifi, WebUi::On(Ipv4Addr::new(192, 168, 1, 37)))
                    .rows(SettingsLevel::Top),
                cursor: 0,
                fw: FIRMWARE_VERSION,
                battery: BatteryReading::none(),
                rail: Rail::Expanded,
                glyph: Default::default(),
            };
            for text in [format!("{view:?}"), format!("{view:#?}")] {
                for secret in ["k7mq2xpa9d", "zz81secret"] {
                    assert!(!text.contains(secret), "{text}");
                }
            }
        }
        assert_eq!(WifiState::off(&networks), WifiState::Off { saved: 2 });
    }

    #[test]
    fn the_firmware_version_is_the_firmware_packages() {
        let manifest = include_str!("../../../firmware/Cargo.toml");
        let version = manifest
            .lines()
            .find_map(|line| line.strip_prefix("version = "))
            .map(|v| v.trim_matches('"'));
        assert_eq!(version, Some(FIRMWARE_VERSION));
    }

    #[test]
    fn an_empty_or_cardless_list_has_no_rows_and_no_position() {
        for kind in [MemosKind::Empty, MemosKind::NoCard] {
            let view = MemosView::from_model(
                kind,
                &model(4, Select::First),
                header(),
                Rail::Expanded,
                UTC,
            );
            assert!(view.rows.is_empty(), "{kind:?}");
            assert_eq!((view.cursor, view.position), (None, None), "{kind:?}");
            assert!(!view.more_below, "{kind:?}");
        }
        let empty = MemosView::from_model(
            MemosKind::Empty,
            &ListModel::new(),
            header(),
            Rail::Expanded,
            UTC,
        );
        assert_eq!(empty.position, None);
    }

    #[test]
    fn a_set_aside_memo_has_its_own_mark_ranked_below_a_failure() {
        use crate::organise::answer::OrgReason;
        use crate::transcribe::answer::{Class, NetKind};
        use crate::transcribe::state::Reason;
        let class = Class::Net(NetKind::Timeout);
        let tx = MemoState::SetAside(Reason::Transient(class));
        let org = OrgState::SetAside(OrgReason::Transient(class));
        assert_eq!(Mark::of(tx), Mark::SetAside);
        assert_eq!(Mark::of_both(tx, OrgState::NotOrganised), Mark::SetAside);
        assert_eq!(Mark::of_both(MemoState::Done, org), Mark::SetAside);
        assert_eq!(
            Mark::of_both(MemoState::Done, OrgState::Queued),
            Mark::Pending
        );
        assert_eq!(
            Mark::of_both(MemoState::Failed(Reason::BadAnswer), org),
            Mark::Failed
        );
        assert_eq!(Mark::of_both(tx, OrgState::Queued), Mark::SetAside);
        assert!(Preview::State(tx).is_set_aside());
        assert!(Preview::OrganiseFailed(OrgReason::Transient(class)).is_set_aside());
        assert!(!Preview::OrganiseFailed(OrgReason::Refused).is_set_aside());
        assert!(!Preview::State(MemoState::Failed(Reason::BadAnswer)).is_set_aside());
    }
}
