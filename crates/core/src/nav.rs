// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The navigation vocabulary: the button labels
//! a screen declares, the Home shortcuts, the rail's modes, the screens, the BACK path and the
//! one table that says which gestures work where ([`labels`]). The label texts live in
//! `nota_ui::strings`.
//!
//! The vocabulary is `Label`, `Labels`, `Slot`, `Rail`, `Section` (the labels and the rail) and
//! `Screen`, `Place`, `Path`, `labels`, `doubles` (where a gesture works).

use crate::agenda::model::{EventId, ProjectId, QuestionId};
use crate::boot::ResetScope;
use crate::params::K_NAV_DEPTH;
use crate::settings::tree::SettingsLevel;
use crate::update::flow::ports::Phase;
use crate::view::SetupPage;
use crate::web::HotspotReason;

/// The label vocabulary of spec §5: one word per gesture, at most `P_LABEL_MAX`
/// characters, uppercase, no punctuation (checked where the texts live).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Label {
    Up,
    Down,
    Back,
    Open,
    Set,
    Play,
    Pause,
    Del,
    Done,
    Ok,
    Later,
    Dismiss,
    Stop,
    /// The joining screen's A long.
    Cancel,
    Rec,
    Yes,
    No,
    Menu,
    Memos,
    Tasks,
    Cal,
    Proj,
    Web,
    /// A change's undo.
    Undo,
    /// A question's drop.
    Drop,
    /// The Home shortcut to Clarify (`CLR`, once called `QST`).
    Clr,
    /// The words of the Calendar's chord, the view it leads to; they stand only in the chord's rail entry.
    Week,
    Month,
    Today,
    /// The words of Tasks' chord, the view it leads to (`Week` and `Today` are
    /// the Calendar's).
    Overdue,
    Inbox,
    All,
    /// The chord's word on the event detail (the Calendar's day at its date) and on
    /// the month of a Calendar opened there (back to that day, not to today).
    Day,
    /// The words of the memo screen's chord, the view it leads to: the transcript
    /// (`Text`, from the workbench), the summary (`Gist`), the workbench (`Memo`).
    Text,
    Gist,
    Memo,
    /// B long on a set-aside memo's `RETRY` row (and on its answer's question).
    Retry,
    /// The `UPDATE` card's A short (the offer), `RESUME` for a kept part.
    Start,
    Resume,
    /// The `UPDATE` card's B short, Check now.
    Check,
    /// "Card not readable"'s A short (format the card as the switch says) and, with encryption on, B
    /// short (use the plain card for now).
    Format,
    Plain,
}

impl Label {
    /// Every label, in the order of spec §5.
    pub const ALL: [Label; 42] = [
        Label::Up,
        Label::Down,
        Label::Back,
        Label::Open,
        Label::Set,
        Label::Play,
        Label::Pause,
        Label::Del,
        Label::Done,
        Label::Ok,
        Label::Later,
        Label::Dismiss,
        Label::Stop,
        Label::Cancel,
        Label::Rec,
        Label::Yes,
        Label::No,
        Label::Menu,
        Label::Memos,
        Label::Tasks,
        Label::Cal,
        Label::Proj,
        Label::Web,
        Label::Undo,
        Label::Drop,
        Label::Clr,
        Label::Week,
        Label::Month,
        Label::Today,
        Label::Overdue,
        Label::Inbox,
        Label::All,
        Label::Day,
        Label::Text,
        Label::Gist,
        Label::Memo,
        Label::Retry,
        Label::Start,
        Label::Resume,
        Label::Check,
        Label::Format,
        Label::Plain,
    ];
}

/// The gestures that work on a screen, as the header and the rail show them:
/// `a` and `b` each in the order short, long. A `None` slot is a gesture the screen ignores.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Labels {
    pub a: [Option<Label>; 2],
    pub b: [Option<Label>; 2],
    /// The short chord's word, the one chord that is labelled : on the Calendar the view it leads to (`Week`, `Month`, `Today`), on Tasks
    /// likewise (`Week`, `Inbox`, `All`, `Today`),
    /// on the event detail `Day`, `None` where the chord is HOME or does nothing. The long chord is never labelled.
    pub chord: Option<Label>,
}

/// The gesture a label slot stands for, in the order the labels are shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    Short,
    Long,
}

impl Labels {
    /// No gesture works (Standby, Boot, the transitions).
    pub const NONE: Labels = Labels {
        a: [None; 2],
        b: [None; 2],
        chord: None,
    };

    pub const fn new(a: [Option<Label>; 2], b: [Option<Label>; 2]) -> Labels {
        Labels { a, b, chord: None }
    }

    /// The same labels with the short chord's word.
    pub const fn with_chord(self, chord: Option<Label>) -> Labels {
        Labels { chord, ..self }
    }

    /// The A labels that exist, with their gesture, in display order.
    pub fn a_pairs(&self) -> impl Iterator<Item = (Slot, Label)> + '_ {
        pairs(&self.a)
    }

    /// The B labels that exist, with their gesture, in display order.
    pub fn b_pairs(&self) -> impl Iterator<Item = (Slot, Label)> + '_ {
        pairs(&self.b)
    }

    /// Whether the rail has anything to show.
    pub fn has_b(&self) -> bool {
        self.b.iter().any(Option::is_some)
    }
}

fn pairs(slots: &[Option<Label>; 2]) -> impl Iterator<Item = (Slot, Label)> + '_ {
    [Slot::Short, Slot::Long]
        .into_iter()
        .zip(*slots)
        .filter_map(|(slot, label)| label.map(|label| (slot, label)))
}

/// The state of the rail: the full 48 px column with the words,
/// the slim column with the glyphs and the words turned sideways, or no rail at all (Standby,
/// Recording).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rail {
    Expanded,
    Slim,
    None,
}

/// The `RAIL` setting (`RailMode`): `AUTO` shows the words and collapses after
/// `P_RAIL_COLLAPSE`, `SLIM` shows the slim rail from the start.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum RailMode {
    #[default]
    Auto,
    Slim,
}

impl RailMode {
    pub const ALL: [RailMode; 2] = [RailMode::Auto, RailMode::Slim];

    pub const fn next(self) -> RailMode {
        match self {
            RailMode::Auto => RailMode::Slim,
            RailMode::Slim => RailMode::Auto,
        }
    }

    /// The number the settings storage keeps (the `rail` key).
    pub const fn code(self) -> u8 {
        match self {
            RailMode::Auto => 0,
            RailMode::Slim => 1,
        }
    }

    pub const fn from_code(code: u8) -> Option<RailMode> {
        match code {
            0 => Some(RailMode::Auto),
            1 => Some(RailMode::Slim),
            _ => None,
        }
    }
}

/// A Home shortcut (`Shortcut`): what A short or B short opens
/// on Home. The codes are fixed, not list indices.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Shortcut {
    Menu,
    Memos,
    Tasks,
    Calendar,
    Projects,
    /// The Clarify list (`CLR`, once `QST`) (`Screen::Questions`).
    Questions,
    Settings,
    Web,
    Off,
}

impl Shortcut {
    /// Every target in the order the `A SHORT` / `B SHORT` rows step through them.
    pub const ALL: [Shortcut; 9] = [
        Shortcut::Menu,
        Shortcut::Memos,
        Shortcut::Tasks,
        Shortcut::Calendar,
        Shortcut::Projects,
        Shortcut::Questions,
        Shortcut::Settings,
        Shortcut::Web,
        Shortcut::Off,
    ];

    /// The default: A opens Tasks, B the Calendar.
    pub const DEFAULTS: [Shortcut; 2] = [Shortcut::Tasks, Shortcut::Calendar];

    /// The next target of the list, wrapping.
    pub const fn next(self) -> Shortcut {
        self.following()
    }

    const fn following(self) -> Shortcut {
        match self {
            Shortcut::Menu => Shortcut::Memos,
            Shortcut::Memos => Shortcut::Tasks,
            Shortcut::Tasks => Shortcut::Calendar,
            Shortcut::Calendar => Shortcut::Projects,
            Shortcut::Projects => Shortcut::Questions,
            Shortcut::Questions => Shortcut::Settings,
            Shortcut::Settings => Shortcut::Web,
            Shortcut::Web => Shortcut::Off,
            Shortcut::Off => Shortcut::Menu,
        }
    }

    /// The word on Home's label and on the Settings row; none for `Off`.
    pub const fn label(self) -> Option<Label> {
        match self {
            Shortcut::Menu => Some(Label::Menu),
            Shortcut::Memos => Some(Label::Memos),
            Shortcut::Tasks => Some(Label::Tasks),
            Shortcut::Calendar => Some(Label::Cal),
            Shortcut::Projects => Some(Label::Proj),
            Shortcut::Questions => Some(Label::Clr),
            Shortcut::Settings => Some(Label::Set),
            Shortcut::Web => Some(Label::Web),
            Shortcut::Off => None,
        }
    }

    /// The screen the shortcut pushes; `Web` and `Off` have none (web mode is the chord's
    /// function).
    pub const fn screen(self) -> Option<Screen> {
        match self {
            Shortcut::Menu => Some(Screen::Menu),
            Shortcut::Memos => Some(Screen::Memos),
            Shortcut::Tasks => Some(Screen::Tasks),
            Shortcut::Calendar => Some(Screen::Calendar),
            Shortcut::Projects => Some(Screen::Projects),
            Shortcut::Questions => Some(Screen::Questions),
            Shortcut::Settings => Some(Screen::SETTINGS),
            Shortcut::Web | Shortcut::Off => None,
        }
    }

    /// The number the settings storage keeps (the `sha` and `shb` keys).
    pub const fn code(self) -> u8 {
        match self {
            Shortcut::Menu => 0,
            Shortcut::Memos => 1,
            Shortcut::Tasks => 2,
            Shortcut::Calendar => 3,
            Shortcut::Projects => 4,
            Shortcut::Settings => 5,
            Shortcut::Web => 6,
            Shortcut::Off => 7,
            Shortcut::Questions => 8,
        }
    }

    pub const fn from_code(code: u8) -> Option<Shortcut> {
        match code {
            0 => Some(Shortcut::Menu),
            1 => Some(Shortcut::Memos),
            2 => Some(Shortcut::Tasks),
            3 => Some(Shortcut::Calendar),
            4 => Some(Shortcut::Projects),
            5 => Some(Shortcut::Settings),
            6 => Some(Shortcut::Web),
            7 => Some(Shortcut::Off),
            8 => Some(Shortcut::Questions),
            _ => None,
        }
    }
}

/// What a dialog asks: the delete of a memo and, for a memo that made tasks or
/// events, the second question whether they go too.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DialogKind {
    Delete,
    /// `Also delete 2 tasks, 1 event?`: YES deletes them, NO keeps them as `source deleted`.
    DeleteItems {
        tasks: u16,
        events: u16,
    },
    /// `Drop this question?`.
    DropQuestion,
    /// `Changed since. Undo anyway?`.
    UndoAnyway,
    /// `Reset the device?`, from `SETTINGS ONLY`: about the
    /// device, not a memo; the card is kept.
    Reset,
    /// `Reset device and card?`, from `SETTINGS AND CARD`.
    ResetCard,
    /// `Remove the page password?`, from `PAGE PASSWORD`: the password and
    /// every API token go, nothing else, and the device does not restart.
    ResetPassword,
    /// `Restart as a USB device?`, from `USB FLASH`: the board restarts
    /// into the ROM's download mode for the flasher; nothing is erased.
    UsbFlash,
    /// `Erase and encrypt it?` over "Card not readable".
    CardEncrypt,
    /// `Erase and format it?` over "Card not readable".
    CardPlain,
    /// `Install 0.2.0 now?` over the `UPDATE` card: the version is the view's.
    Install,
}

impl DialogKind {
    /// The question of one of the reset rows.
    pub const fn is_reset(self) -> bool {
        matches!(
            self,
            DialogKind::Reset
                | DialogKind::ResetCard
                | DialogKind::ResetPassword
                | DialogKind::UsbFlash
        )
    }

    /// The scope a reset question asks about; `None` for any other dialog.
    pub const fn reset_scope(self) -> Option<ResetScope> {
        match self {
            DialogKind::Reset => Some(ResetScope::Device),
            DialogKind::ResetCard => Some(ResetScope::DeviceAndCard),
            DialogKind::ResetPassword => Some(ResetScope::Password),
            DialogKind::UsbFlash => Some(ResetScope::Download),
            _ => None,
        }
    }
}

/// The screens of the device. Playback (`Playing`/`Paused`/`Stopped`) is a field of
/// the memo detail's view, not a screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Screen {
    Boot,
    TimeSync,
    Home,
    Menu,
    Memos,
    MemoDetail,
    Tasks,
    Calendar,
    Projects,
    /// A level of the settings tree; each level is a place of its own.
    Settings(SettingsLevel),
    /// The tutorial cards.
    Tutorial,
    /// The card of `SENDING ›`: read only, A long closes it.
    Sending,
    /// The card of `COSTS ›`: read only, A long closes it.
    Costs,
    /// The `UPDATE` card: the offer or the last look.
    Update,
    /// The card of `ABOUT ›`: the device, then the trusted keys.
    About,
    /// The update running: the steps and the bar over the `UPDATE` card, not on the path (BACK returns to the
    /// card). Not one of the screens that may stand while the lock is closed (`open_while_locked`): a start is refused on a locked device.
    UpdateRun,
    /// The `LOCK` row's flow: the options card, the pattern, the combination lock; the flow's state
    /// is the `App`'s, not the screen's.
    Lock,
    /// The lock screen of a device whose lock is on and not yet opened: Standby drawn as the lock, the
    /// combination lock, or the wait; the state is the `App`'s. Every screen that shows what the device holds is redirected here until an unlock.
    Locked,
    /// The card offered to a computer as a USB drive: the free space; no button is labelled, the recording gesture answers
    /// "Eject first". Not on the path (the end returns to Home) and not one of the screens that may stand while the lock is closed.
    Drive,
    /// "Card not readable": a card in the slot that the device does not mount, and the owner's choices; on the path
    /// (BACK returns), opened by the application when the card is refused and the screen is Home. Not one of the screens that may stand while
    /// the lock is closed.
    CardNotReadable,
    RecStarting,
    Recording,
    Stopping,
    PlayStarting,
    Deleting,
    /// A question over the place it was opened from; NO returns there. Boxed because a place
    /// holds a screen.
    Dialog {
        kind: DialogKind,
        under: Box<Place>,
    },
    /// The setup screen or the hotspot screen with one of its three views.
    Setup {
        kind: HotspotReason,
        page: SetupPage,
    },
    Joining,
    WebReady,
    Standby,
    Unsupported,
    /// The hello screen of a new owner: no chrome, left on the panel while the device sleeps.
    Hello,
    /// A reminder that is due, inverted; `event`: the item is an event, so B
    /// long says `OK` and not `DONE`. It covers the screen it came over and is not on the path.
    Reminder {
        event: bool,
    },
    /// The Questions list.
    Questions,
    /// One question; its id is part of the screen so that BACK finds it again.
    Question(QuestionId),
    /// An event's detail.
    Event(EventId),
    /// The Tasks screen limited to one project.
    ProjectTasks(ProjectId),
}

impl Screen {
    /// The top level of Settings, the one the long chord and the Menu open.
    pub const SETTINGS: Screen = Screen::Settings(SettingsLevel::Top);

    /// Any level of Settings.
    pub const fn is_settings(&self) -> bool {
        matches!(self, Screen::Settings(_))
    }

    /// A screen that lists the agenda: entering it asks for the full load.
    pub const fn needs_agenda(&self) -> bool {
        matches!(
            self,
            Screen::Tasks
                | Screen::Calendar
                | Screen::Projects
                | Screen::Questions
                | Screen::Question(_)
                | Screen::Event(_)
                | Screen::ProjectTasks(_)
        )
    }
}

/// A screen and the row its cursor is on (the item of a list, the item of a detail).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub screen: Screen,
    pub cursor: usize,
}

impl Place {
    pub const fn new(screen: Screen) -> Place {
        Place { screen, cursor: 0 }
    }

    pub const fn at(screen: Screen, cursor: usize) -> Place {
        Place { screen, cursor }
    }
}

/// The BACK stack: the places from Home to the one on show, the one on
/// show last. It is never empty; at most [`K_NAV_DEPTH`] places, the oldest dropped when a push
/// would exceed it (the map never gets there).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Path {
    places: Vec<Place>,
}

impl Default for Path {
    fn default() -> Path {
        Path::new()
    }
}

impl Path {
    /// `[Home]`: how every wake starts.
    pub fn new() -> Path {
        Path {
            places: vec![Place::new(Screen::Home)],
        }
    }

    pub fn current(&self) -> &Place {
        // `places` is never empty: `pop` keeps the last place and `push` adds one.
        &self.places[self.places.len() - 1]
    }

    pub fn current_mut(&mut self) -> &mut Place {
        let last = self.places.len() - 1;
        &mut self.places[last]
    }

    /// Moves the cursor of the place on show; BACK to it later finds it there.
    pub fn set_cursor(&mut self, cursor: usize) {
        self.current_mut().cursor = cursor;
    }

    /// Where BACK goes, `None` on the first place.
    pub fn previous(&self) -> Option<&Place> {
        self.places.len().checked_sub(2).map(|i| &self.places[i])
    }

    pub fn places(&self) -> &[Place] {
        &self.places
    }

    pub fn depth(&self) -> usize {
        self.places.len()
    }

    /// Opens a place on top of the one on show (a Menu row, a memo detail, a shortcut's target,
    /// Settings by the long chord, the tutorial).
    pub fn push(&mut self, place: Place) {
        if self.places.len() == K_NAV_DEPTH {
            self.places.remove(0);
        }
        self.places.push(place);
    }

    /// BACK (A long): leaves the place on show and returns it; the place below shows again with
    /// its cursor where it was left. `None` and no change on the first place.
    pub fn pop(&mut self) -> Option<Place> {
        if self.places.len() > 1 {
            self.places.pop()
        } else {
            None
        }
    }

    /// HOME (the short chord): forgets the path.
    pub fn clear(&mut self) {
        *self = Path::new();
    }
}

/// The row kinds of Settings that change the B long label.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsRow {
    /// A row whose value B long steps.
    #[default]
    Normal,
    /// `WIFI` and `ZONE`: state only, nothing to set.
    ReadOnly,
    /// `TUTORIAL`: B long opens the cards.
    Tutorial,
    /// A sub-menu: B long opens its level.
    SubMenu,
    /// `SETTINGS ONLY`, `SETTINGS AND CARD`: B long opens the reset question.
    Reset,
}

/// The item the memo detail's cursor is on: the playback strip first, then the
/// summary items, `DELETE` last.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DetailItem {
    #[default]
    Play,
    Summary,
    /// A set-aside memo's `RETRY` row, between the strip and `DELETE`.
    Retry,
    Delete,
}

impl DetailItem {
    /// The item at `cursor` of a detail with `bullets` summary items.
    pub const fn at(cursor: usize, bullets: usize) -> DetailItem {
        if cursor == 0 {
            DetailItem::Play
        } else if cursor <= bullets {
            DetailItem::Summary
        } else {
            DetailItem::Delete
        }
    }

    /// The number of cursor items of a detail with `bullets` summary items.
    pub const fn count(bullets: usize) -> usize {
        bullets + 2
    }

    /// The item at `cursor` of a detail with no summary items: the strip, `RETRY` while the memo is
    /// set aside (`retry`), `DELETE`.
    pub const fn of(cursor: usize, retry: bool) -> DetailItem {
        match (cursor, retry) {
            (0, _) => DetailItem::Play,
            (1, true) => DetailItem::Retry,
            _ => DetailItem::Delete,
        }
    }

    /// The number of cursor items of [`DetailItem::of`].
    pub const fn count_of(retry: bool) -> usize {
        if retry {
            3
        } else {
            2
        }
    }
}

/// What B long does on the item under the cursor when that is not the screen's usual action
/// : a done task says `OPEN`, a pill nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Action {
    #[default]
    Usual,
    Is(Label),
    Nothing,
}

/// What the screen's own state adds to its labels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LabelState {
    /// A memo detail whose playback is running: the play item says PAUSE, not PLAY.
    pub playing: bool,
    /// The memo list has nothing to open (empty or no card).
    pub list_empty: bool,
    /// The kind of the Settings row under the cursor.
    pub settings_row: SettingsRow,
    /// The item of the memo detail under the cursor.
    pub detail_item: DetailItem,
    /// The Home shortcuts of A and B as they act in this build.
    pub shortcuts: [Shortcut; 2],
    /// B long on the item under the cursor, where it is not the screen's usual one.
    pub action: Action,
    /// A list of the agenda with nothing to walk to (no rows, no event day, a detail without a
    /// cursor item): only BACK is left, as on an empty memo list.
    pub still: bool,
    /// Exactly one row: the shorts have nowhere to go, only B long and BACK are labelled.
    pub alone: bool,
    /// The short chord of a screen with views: the view it leads to, `None` when it does nothing.
    /// Read by no other screen.
    pub chord: Option<Label>,
    /// The memo screen shows a card of the transcript or the summary: its page and the page count.
    /// A state word or a card still being read is page 0 of 1.
    pub card: Option<(usize, usize)>,
    /// The `UPDATE` card's A short: `START`, `RESUME`, or nothing without an offer.
    pub start: Option<Label>,
    /// The phase of the update on the run screen: from the keeping on no button is labelled.
    pub run: Option<Phase>,
    /// The `LOCK` flow's options card: B long's word (`SET` on a value, `OK` on the lines that go on). `None` is an entry, which takes
    /// the raw presses and is labelled with nothing.
    pub lock_form: Option<Label>,
    /// "Card not readable": B short is `PLAIN` (a plain card while encryption is on).
    pub plain_offer: bool,
}

impl Default for LabelState {
    fn default() -> LabelState {
        LabelState {
            playing: false,
            list_empty: false,
            settings_row: SettingsRow::Normal,
            detail_item: DetailItem::Play,
            shortcuts: Shortcut::DEFAULTS,
            action: Action::Usual,
            still: false,
            alone: false,
            chord: None,
            card: None,
            start: None,
            run: None,
            lock_form: None,
            plain_offer: false,
        }
    }
}

/// The gestures that work on `screen`: the single source of the header, the rail and the
/// dispatch. A gesture without a label is dropped before
/// any handler runs. The chords are never labelled but the Calendar's short chord,
/// which switches the view and says to which.
pub fn labels(screen: &Screen, state: &LabelState) -> Labels {
    let labels = screen_labels(screen, state);
    match screen {
        Screen::Calendar | Screen::Event(_) | Screen::Tasks | Screen::MemoDetail => {
            labels.with_chord(state.chord)
        }
        _ => labels,
    }
}

fn screen_labels(screen: &Screen, state: &LabelState) -> Labels {
    use Label::*;
    let standard = [Some(Up), Some(Back)];
    let b_long = |usual: Label| match state.action {
        Action::Usual => Some(usual),
        Action::Is(label) => Some(label),
        Action::Nothing => None,
    };
    match screen {
        Screen::Home => Labels::new(
            [state.shortcuts[0].label(), Some(Rec)],
            [state.shortcuts[1].label(), Some(Menu)],
        ),
        // Only A long acts, it stops the radio start
        Screen::Joining => Labels::new([None, Some(Cancel)], [None; 2]),
        Screen::Menu => Labels::new(standard, [Some(Down), Some(Open)]),
        Screen::Tasks
        | Screen::Calendar
        | Screen::Projects
        | Screen::Questions
        | Screen::Event(_)
        | Screen::ProjectTasks(_)
            if state.still =>
        {
            Labels::new([None, Some(Back)], [None; 2])
        }
        Screen::Tasks
        | Screen::ProjectTasks(_)
        | Screen::Projects
        | Screen::Questions
        | Screen::Calendar
            if state.alone =>
        {
            let usual = if matches!(screen, Screen::Tasks | Screen::ProjectTasks(_)) {
                Done
            } else {
                Open
            };
            Labels::new([None, Some(Back)], [None, b_long(usual)])
        }
        Screen::Tasks | Screen::ProjectTasks(_) => {
            Labels::new(standard, [Some(Down), b_long(Done)])
        }
        Screen::Calendar | Screen::Projects | Screen::Questions | Screen::Event(_) => {
            Labels::new(standard, [Some(Down), b_long(Open)])
        }
        Screen::Question(_) => Labels::new(standard, [Some(Down), b_long(Rec)]),
        Screen::Memos if state.list_empty => Labels::new([None, Some(Back)], [None; 2]),
        Screen::Memos => Labels::new(standard, [Some(Down), Some(Open)]),
        // The paged card, B short the next page and A short the previous
        // one, each labelled only where it acts; A long BACK
        Screen::MemoDetail | Screen::Sending | Screen::About if state.card.is_some() => {
            let (page, pages) = state.card.unwrap_or((0, 1));
            Labels::new(
                [(page > 0).then_some(Up), Some(Back)],
                [(page + 1 < pages).then_some(Down), None],
            )
        }
        Screen::MemoDetail => {
            let usual = match state.detail_item {
                DetailItem::Play if state.playing => Pause,
                DetailItem::Play => Play,
                DetailItem::Summary => Open,
                DetailItem::Retry => Retry,
                DetailItem::Delete => Del,
            };
            Labels::new(standard, [Some(Down), b_long(usual)])
        }
        Screen::Settings(_) => {
            let action = match state.settings_row {
                SettingsRow::Normal => Some(Set),
                SettingsRow::ReadOnly => None,
                SettingsRow::Tutorial | SettingsRow::SubMenu | SettingsRow::Reset => Some(Open),
            };
            Labels::new(standard, [Some(Down), action])
        }
        Screen::Tutorial => Labels::new(standard, [Some(Down), None]),
        // A read-only card, only A long acts (the slim rail); with its
        // pages in `state.card` the page turns are labelled as the memo card's
        Screen::Sending | Screen::Costs | Screen::About => {
            Labels::new([None, Some(Back)], [None; 2])
        }
        // A short starts the offer, B short is Check now
        Screen::Update => Labels::new([state.start, Some(Back)], [Some(Check), None]),
        Screen::CardNotReadable => Labels::new(
            [Some(Format), Some(Back)],
            [state.plain_offer.then_some(Plain), None],
        ),
        // Until the keeping A long records and B short stops the download; from there the buttons are the update's
        Screen::UpdateRun => match state.run {
            Some(phase) if phase.owns_buttons() => Labels::NONE,
            _ => Labels::new([None, Some(Rec)], [Some(Stop), None]),
        },
        // The options card is a short list (A up, B down, B long sets or goes on); an entry is blind and unlabelled
        Screen::Lock => match state.lock_form {
            Some(b_long) => Labels::new([Some(Up), Some(Back)], [Some(Down), Some(b_long)]),
            None => Labels::NONE,
        },
        Screen::Recording => Labels::new([None, Some(Stop)], [None; 2]),
        // B short and the chords are ignored, as in a dialog
        Screen::Reminder { event } => Labels::new(
            [Some(Later), Some(Dismiss)],
            [None, Some(if *event { Label::Ok } else { Done })],
        ),
        Screen::Dialog { .. } => Labels::new([Some(Yes), Some(No)], [Some(No), None]),
        // the web screens: A long ends web mode, OK leaves it running (user's change)
        Screen::Setup { .. } => Labels::new([Some(Up), Some(Stop)], [Some(Down), Some(Label::Ok)]),
        Screen::WebReady => Labels::new([None, Some(Stop)], [Some(Label::Ok), None]),
        Screen::Boot
        | Screen::TimeSync
        | Screen::RecStarting
        | Screen::Stopping
        | Screen::PlayStarting
        | Screen::Deleting
        | Screen::Standby
        | Screen::Locked
        | Screen::Drive
        | Screen::Hello
        | Screen::Unsupported => Labels::NONE,
    }
}

/// Whether the chords act on `screen`: not in a dialog, not while a recording
/// starts or runs, not on the terminal screens. The hello screen takes the short
/// chord while the device is still awake; the long one does nothing there. On the transitions the presses wait
/// in the deferral queue and act on the screen that follows.
pub const fn chords_act(screen: &Screen) -> bool {
    !matches!(
        screen,
        Screen::Dialog { .. }
            | Screen::Reminder { .. }
            | Screen::RecStarting
            | Screen::Recording
            | Screen::Standby
            | Screen::Unsupported
            | Screen::Lock
            | Screen::Locked
            | Screen::Drive
            | Screen::UpdateRun
    )
}

/// Whether `screen` has views the short chord switches: the Calendar, the event
/// detail (whose chord opens the Calendar at its date), Tasks (a project's tasks
/// have no views) and the memo screen (workbench, transcript, summary). On such a screen the
/// short chord is labelled with the next view and never HOME.
pub const fn has_views(screen: &Screen) -> bool {
    matches!(
        screen,
        Screen::Calendar | Screen::Event(_) | Screen::Tasks | Screen::MemoDetail
    )
}

/// Whether A long is BACK on `screen`: everywhere it is labelled `BACK`; on Home and
/// Joining it records, on the recording screen it stops, in a dialog it is NO.
pub fn a_long_is_back(screen: &Screen, state: &LabelState) -> bool {
    labels(screen, state).a[1] == Some(Label::Back)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agenda::model::EventId;

    #[test]
    fn pairs_keep_the_order_short_long_and_skip_empty_slots() {
        let labels = Labels::new([None, Some(Label::Rec)], [Some(Label::Down), None]);
        assert_eq!(
            labels.a_pairs().collect::<Vec<_>>(),
            [(Slot::Long, Label::Rec)]
        );
        assert_eq!(
            labels.b_pairs().collect::<Vec<_>>(),
            [(Slot::Short, Label::Down)]
        );
    }

    #[test]
    fn none_has_no_pairs_and_no_rail_content() {
        assert_eq!(Labels::NONE.a_pairs().count(), 0);
        assert!(!Labels::NONE.has_b());
        assert_eq!(Labels::default(), Labels::NONE);
        assert!(Labels::new([None; 2], [None, Some(Label::Open)]).has_b());
    }

    #[test]
    fn the_label_vocabulary_has_distinct_words() {
        let mut all = Label::ALL.to_vec();
        all.dedup();
        assert_eq!(all.len(), Label::ALL.len());
    }

    /// The short chord is labelled on the
    /// Calendar and the event detail; the state's word reaches the labels on those and on no
    /// other screen.
    #[test]
    fn only_screens_with_views_label_their_short_chord() {
        let state = |chord| LabelState {
            chord,
            ..LabelState::default()
        };
        for word in [Label::Week, Label::Month, Label::Today, Label::Day] {
            assert_eq!(
                labels(&Screen::Calendar, &state(Some(word))).chord,
                Some(word)
            );
        }
        assert_eq!(labels(&Screen::Calendar, &state(None)).chord, None);
        let still = LabelState {
            still: true,
            ..state(Some(Label::Week))
        };
        let calendar = labels(&Screen::Calendar, &still);
        assert_eq!(
            calendar.chord,
            Some(Label::Week),
            "a still day can switch the view"
        );
        assert_eq!(calendar.a, [None, Some(Label::Back)]);
        for screen in [Screen::Home, Screen::Menu, Screen::Memos] {
            assert_eq!(
                labels(&screen, &state(Some(Label::Week))).chord,
                None,
                "{screen:?}"
            );
        }
        for word in [Label::Week, Label::Inbox, Label::All, Label::Today] {
            assert_eq!(labels(&Screen::Tasks, &state(Some(word))).chord, Some(word));
        }
        assert_eq!(labels(&Screen::Tasks, &state(None)).chord, None);
        let event = Screen::Event(EventId::new(1).expect("an id"));
        assert_eq!(
            labels(&event, &state(Some(Label::Day))).chord,
            Some(Label::Day)
        );
        assert_eq!(labels(&event, &state(None)).chord, None);
        assert!(has_views(&event) && has_views(&Screen::Calendar));
        assert!(has_views(&Screen::Tasks) && has_views(&Screen::MemoDetail));
        for word in [Label::Text, Label::Gist, Label::Memo] {
            assert_eq!(
                labels(&Screen::MemoDetail, &state(Some(word))).chord,
                Some(word)
            );
        }
        assert!(!has_views(&Screen::Home) && !has_views(&Screen::Memos));
        assert_eq!(Labels::NONE.chord, None);
        assert_eq!(LabelState::default().chord, None);
    }

    /// A paged card labels A short (`UP`) and B short (`DOWN`) only where they
    /// act; A long is BACK, B long nothing.
    #[test]
    fn a_card_labels_its_page_turns_only_where_they_act() {
        let card = |page, pages| {
            labels(
                &Screen::MemoDetail,
                &LabelState {
                    card: Some((page, pages)),
                    ..LabelState::default()
                },
            )
        };
        let first = card(0, 5);
        assert_eq!(
            (first.a, first.b),
            ([None, Some(Label::Back)], [Some(Label::Down), None])
        );
        let middle = card(2, 5);
        assert_eq!(
            (middle.a, middle.b),
            (
                [Some(Label::Up), Some(Label::Back)],
                [Some(Label::Down), None]
            )
        );
        let last = card(4, 5);
        assert_eq!(
            (last.a, last.b),
            ([Some(Label::Up), Some(Label::Back)], [None, None])
        );
        let one = card(0, 1);
        assert_eq!((one.a, one.b), ([None, Some(Label::Back)], [None, None]));
        assert!(!one.has_b() && !last.has_b() && first.has_b());
        assert!(a_long_is_back(
            &Screen::MemoDetail,
            &LabelState {
                card: Some((0, 1)),
                ..LabelState::default()
            }
        ));
    }

    #[test]
    fn the_shortcut_list_wraps_through_every_target() {
        let mut seen = vec![Shortcut::Menu];
        let mut s = Shortcut::Menu.next();
        while s != Shortcut::Menu {
            seen.push(s);
            s = s.next();
        }
        assert_eq!(seen, Shortcut::ALL);
        for s in Shortcut::ALL {
            assert_eq!(Shortcut::from_code(s.code()), Some(s));
            assert_eq!(
                s.screen().is_some(),
                !matches!(s, Shortcut::Web | Shortcut::Off)
            );
        }
        assert_eq!(Shortcut::from_code(9), None);
        assert_eq!(Shortcut::Off.label(), None);
    }

    #[test]
    fn the_default_shortcuts_are_tasks_and_calendar_in_every_build() {
        assert_eq!(
            LabelState::default().shortcuts,
            [Shortcut::Tasks, Shortcut::Calendar]
        );
    }

    #[test]
    fn the_rail_mode_round_trips_through_its_code() {
        for mode in RailMode::ALL {
            assert_eq!(RailMode::from_code(mode.code()), Some(mode));
            assert_ne!(mode.next(), mode);
        }
        assert_eq!(RailMode::from_code(2), None);
    }

    #[test]
    fn the_detail_items_are_play_the_bullets_and_delete() {
        assert_eq!(DetailItem::count(0), 2);
        assert_eq!(DetailItem::at(0, 3), DetailItem::Play);
        assert_eq!(DetailItem::at(1, 3), DetailItem::Summary);
        assert_eq!(DetailItem::at(3, 3), DetailItem::Summary);
        assert_eq!(DetailItem::at(4, 3), DetailItem::Delete);
        assert_eq!(DetailItem::at(1, 0), DetailItem::Delete);
    }

    #[test]
    fn a_set_aside_memo_has_retry_between_the_strip_and_delete() {
        let walk = |retry| -> Vec<DetailItem> {
            (0..DetailItem::count_of(retry))
                .map(|at| DetailItem::of(at, retry))
                .collect()
        };
        assert_eq!(walk(false), [DetailItem::Play, DetailItem::Delete]);
        assert_eq!(
            walk(true),
            [DetailItem::Play, DetailItem::Retry, DetailItem::Delete]
        );
        let state = LabelState {
            detail_item: DetailItem::Retry,
            ..LabelState::default()
        };
        let labels = labels(&Screen::MemoDetail, &state);
        assert_eq!(labels.b, [Some(Label::Down), Some(Label::Retry)]);
    }

    fn setup() -> Screen {
        Screen::Setup {
            kind: HotspotReason::Setup,
            page: SetupPage::Join,
        }
    }

    fn dialog() -> Screen {
        Screen::Dialog {
            kind: DialogKind::Delete,
            under: Box::new(Place::new(Screen::Memos)),
        }
    }

    fn every_screen() -> Vec<Screen> {
        vec![
            Screen::Boot,
            Screen::TimeSync,
            Screen::Home,
            Screen::Menu,
            Screen::Memos,
            Screen::MemoDetail,
            Screen::Tasks,
            Screen::Calendar,
            Screen::Projects,
            Screen::SETTINGS,
            Screen::Tutorial,
            Screen::RecStarting,
            Screen::Recording,
            Screen::Stopping,
            Screen::PlayStarting,
            Screen::Deleting,
            dialog(),
            setup(),
            Screen::Joining,
            Screen::WebReady,
            Screen::Standby,
            Screen::Hello,
            Screen::Unsupported,
        ]
    }

    fn plain(screen: &Screen) -> Labels {
        labels(screen, &LabelState::default())
    }

    #[test]
    fn every_cursor_screen_has_the_standard_set() {
        for screen in [
            Screen::Menu,
            Screen::Memos,
            Screen::MemoDetail,
            Screen::Tasks,
            Screen::Calendar,
            Screen::Projects,
            Screen::SETTINGS,
            Screen::Tutorial,
        ] {
            let all = plain(&screen);
            assert_eq!(all.a, [Some(Label::Up), Some(Label::Back)], "{screen:?}");
            assert_eq!(all.b[0], Some(Label::Down), "{screen:?}");
        }
    }

    #[test]
    fn the_web_screens_stop_with_a_long_and_leave_with_ok() {
        let views = plain(&setup());
        assert_eq!(views.a, [Some(Label::Up), Some(Label::Stop)]);
        assert_eq!(views.b, [Some(Label::Down), Some(Label::Ok)]);
        let ready = plain(&Screen::WebReady);
        assert_eq!(ready.a, [None, Some(Label::Stop)]);
        assert_eq!(ready.b, [Some(Label::Ok), None]);
    }

    #[test]
    fn a_long_is_rec_on_home_cancel_on_joining_stop_on_the_recording_and_web_screens_no_in_a_dialog(
    ) {
        for screen in every_screen() {
            let long = plain(&screen).a[1];
            match screen {
                Screen::Home => assert_eq!(long, Some(Label::Rec)),
                Screen::Joining => assert_eq!(long, Some(Label::Cancel)),
                Screen::Recording | Screen::Setup { .. } | Screen::WebReady => {
                    assert_eq!(long, Some(Label::Stop), "{screen:?}");
                }
                Screen::Dialog { .. } => assert_eq!(long, Some(Label::No)),
                _ if plain(&screen) == Labels::NONE => assert_eq!(long, None),
                _ => assert_eq!(long, Some(Label::Back), "{screen:?}"),
            }
            assert_eq!(
                a_long_is_back(&screen, &LabelState::default()),
                long == Some(Label::Back)
            );
        }
    }

    #[test]
    fn the_reminder_answers_with_a_short_and_a_long_and_ignores_b_short_and_the_chords() {
        // `A: LATER / DISMISS` · `B: — / DONE` (`OK` for an event)
        let task = plain(&Screen::Reminder { event: false });
        assert_eq!(task.a, [Some(Label::Later), Some(Label::Dismiss)]);
        assert_eq!(task.b, [None, Some(Label::Done)]);
        let event = plain(&Screen::Reminder { event: true });
        assert_eq!(event.a, task.a);
        assert_eq!(event.b, [None, Some(Label::Ok)]);
        for screen in [
            Screen::Reminder { event: false },
            Screen::Reminder { event: true },
        ] {
            assert!(!chords_act(&screen));
            assert!(!a_long_is_back(&screen, &LabelState::default()));
        }
    }

    #[test]
    fn home_shows_the_shortcuts_and_the_menu() {
        let state = LabelState {
            shortcuts: [Shortcut::Memos, Shortcut::Off],
            ..LabelState::default()
        };
        let all = labels(&Screen::Home, &state);
        assert_eq!(all.a, [Some(Label::Memos), Some(Label::Rec)]);
        assert_eq!(all.b, [None, Some(Label::Menu)]);
    }

    /// Only `CANCEL` is longer than 5 letters, and the slim rail's sideways text
    /// holds 5, so a word of 6 letters never stands in a B slot.
    #[test]
    fn a_six_letter_label_is_never_on_b() {
        let state = LabelState::default();
        for screen in every_screen() {
            for label in plain(&screen).b.into_iter().flatten() {
                assert!(format!("{label:?}").len() <= 5, "{screen:?} B: {label:?}");
            }
        }
        assert_eq!(format!("{:?}", Label::Cancel).len(), 6);
        assert_eq!(labels(&Screen::Joining, &state).b, [None; 2]);
    }

    /// The only gesture of the joining screen is A long, whatever the shortcuts.
    #[test]
    fn joining_labels_only_a_long_cancel_whatever_the_shortcuts() {
        for shortcuts in [Shortcut::DEFAULTS, [Shortcut::Memos, Shortcut::Off]] {
            let state = LabelState {
                shortcuts,
                ..LabelState::default()
            };
            let joining = labels(&Screen::Joining, &state);
            assert_eq!(joining.a, [None, Some(Label::Cancel)]);
            assert_eq!(joining.b, [None; 2]);
            assert!(!a_long_is_back(&Screen::Joining, &state));
        }
    }

    #[test]
    fn the_screens_without_buttons_are_the_transitions_and_the_terminal_ones() {
        let none: Vec<_> = every_screen()
            .into_iter()
            .filter(|s| plain(s) == Labels::NONE)
            .collect();
        assert_eq!(
            none,
            [
                Screen::Boot,
                Screen::TimeSync,
                Screen::RecStarting,
                Screen::Stopping,
                Screen::PlayStarting,
                Screen::Deleting,
                Screen::Standby,
                Screen::Hello,
                Screen::Unsupported,
            ]
        );
    }

    #[test]
    fn the_recording_screen_answers_a_only() {
        let all = plain(&Screen::Recording);
        assert_eq!(all.a, [None, Some(Label::Stop)]);
        assert!(!all.has_b());
        assert!(!chords_act(&Screen::Recording));
        assert!(!chords_act(&Screen::RecStarting));
    }

    #[test]
    fn the_dialog_answers_yes_and_no_and_no_chord() {
        let all = plain(&dialog());
        assert_eq!(all.a, [Some(Label::Yes), Some(Label::No)]);
        assert_eq!(all.b, [Some(Label::No), None]);
        assert!(!chords_act(&dialog()));
        assert!(chords_act(&setup()));
        assert!(chords_act(&Screen::Tutorial));
        assert!(!chords_act(&Screen::Standby));
    }

    #[test]
    fn the_agenda_screens_say_what_b_long_does_on_the_item_and_drop_what_has_nowhere_to_go() {
        let with = |action, still, alone| LabelState {
            action,
            still,
            alone,
            ..LabelState::default()
        };
        let q = Screen::Question(QuestionId::new(1).expect("an id"));
        let project = Screen::ProjectTasks(ProjectId::INBOX);
        // the usual set, and a done row says OPEN
        assert_eq!(
            plain(&Screen::Tasks).b,
            [Some(Label::Down), Some(Label::Done)]
        );
        let done = labels(&project, &with(Action::Is(Label::Open), false, false));
        assert_eq!(done.b, [Some(Label::Down), Some(Label::Open)]);
        // no row: BACK is all that is left, as on an empty memo list
        for screen in [
            Screen::Tasks,
            project.clone(),
            Screen::Calendar,
            Screen::Projects,
            Screen::Questions,
            Screen::Event(EventId::new(1).expect("an id")),
        ] {
            let empty = labels(&screen, &with(Action::Nothing, true, false));
            assert_eq!(empty.a, [None, Some(Label::Back)], "{screen:?}");
            assert!(!empty.has_b(), "{screen:?}");
        }
        // one row: the shorts have nowhere to go
        let alone = labels(&Screen::Questions, &with(Action::Usual, false, true));
        assert_eq!(
            (alone.a, alone.b),
            ([None, Some(Label::Back)], [None, Some(Label::Open)])
        );
        // a day without events still steps to its neighbours but opens nothing
        let day = labels(&Screen::Calendar, &with(Action::Nothing, false, false));
        assert_eq!(day.b, [Some(Label::Down), None]);
        // a question: ANSWER records, the other items name themselves
        assert_eq!(plain(&q).b, [Some(Label::Down), Some(Label::Rec)]);
        for label in [Label::Play, Label::Pause, Label::Yes, Label::Drop] {
            let item = labels(&q, &with(Action::Is(label), false, false));
            assert_eq!(item.b[1], Some(label));
        }
        // the workbench: a pill has no action, a change says UNDO
        let pill = labels(&Screen::MemoDetail, &with(Action::Nothing, false, false));
        assert_eq!(pill.b, [Some(Label::Down), None]);
        let undo = labels(
            &Screen::MemoDetail,
            &with(Action::Is(Label::Undo), false, false),
        );
        assert_eq!(undo.b[1], Some(Label::Undo));
    }

    #[test]
    fn the_questions_shortcut_opens_the_list_in_every_build() {
        assert_eq!(Shortcut::Questions.label(), Some(Label::Clr));
        assert_eq!(Shortcut::Questions.screen(), Some(Screen::Questions));
        assert_eq!(Shortcut::Questions.code(), 8);
        assert_eq!(Shortcut::Projects.next(), Shortcut::Questions);
        assert_eq!(Shortcut::Questions.next(), Shortcut::Settings);
    }

    #[test]
    fn the_state_changes_only_what_the_plan_names() {
        let playing = LabelState {
            playing: true,
            ..LabelState::default()
        };
        assert_eq!(
            labels(&Screen::MemoDetail, &playing).b[1],
            Some(Label::Pause)
        );
        assert_eq!(plain(&Screen::MemoDetail).b[1], Some(Label::Play));
        let on_delete = LabelState {
            detail_item: DetailItem::Delete,
            ..LabelState::default()
        };
        assert_eq!(
            labels(&Screen::MemoDetail, &on_delete).b[1],
            Some(Label::Del)
        );
        let on_summary = LabelState {
            detail_item: DetailItem::Summary,
            ..LabelState::default()
        };
        assert_eq!(
            labels(&Screen::MemoDetail, &on_summary).b[1],
            Some(Label::Open)
        );

        let empty = LabelState {
            list_empty: true,
            ..LabelState::default()
        };
        assert_eq!(labels(&Screen::Memos, &empty).a, [None, Some(Label::Back)]);
        assert_eq!(labels(&Screen::Memos, &empty).b, [None; 2]);

        let read_only = LabelState {
            settings_row: SettingsRow::ReadOnly,
            ..LabelState::default()
        };
        assert_eq!(
            labels(&Screen::SETTINGS, &read_only).b,
            [Some(Label::Down), None]
        );
        let tutorial = LabelState {
            settings_row: SettingsRow::Tutorial,
            ..LabelState::default()
        };
        assert_eq!(labels(&Screen::SETTINGS, &tutorial).b[1], Some(Label::Open));
        assert_eq!(plain(&Screen::SETTINGS).b[1], Some(Label::Set));

        // The flags mean nothing on other screens.
        for screen in [Screen::Menu, Screen::Tasks, Screen::Projects] {
            let all = LabelState {
                playing: true,
                list_empty: true,
                settings_row: SettingsRow::Tutorial,
                detail_item: DetailItem::Delete,
                ..LabelState::default()
            };
            assert_eq!(labels(&screen, &all), plain(&screen), "{screen:?}");
        }
    }

    fn at(screen: Screen, cursor: usize) -> Place {
        Place::at(screen, cursor)
    }

    #[test]
    fn a_new_path_is_home() {
        let path = Path::new();
        assert_eq!(path.places(), [Place::new(Screen::Home)]);
        assert_eq!(path.depth(), 1);
        assert_eq!(path.previous(), None);
    }

    #[test]
    fn back_restores_the_cursor_of_the_place_it_returns_to() {
        let mut path = Path::new();
        path.push(Place::new(Screen::Menu));
        path.set_cursor(3);
        path.push(Place::new(Screen::Memos));
        path.set_cursor(41);
        path.push(Place::new(Screen::MemoDetail));
        assert_eq!(path.previous(), Some(&at(Screen::Memos, 41)));
        assert_eq!(path.pop(), Some(Place::new(Screen::MemoDetail)));
        assert_eq!(path.current(), &at(Screen::Memos, 41));
        assert_eq!(path.pop(), Some(at(Screen::Memos, 41)));
        assert_eq!(path.current(), &at(Screen::Menu, 3));
        assert_eq!(path.pop(), Some(at(Screen::Menu, 3)));
        assert_eq!(path.current(), &Place::new(Screen::Home));
    }

    #[test]
    fn back_on_the_first_place_changes_nothing() {
        let mut path = Path::new();
        assert_eq!(path.pop(), None);
        assert_eq!(path.current(), &Place::new(Screen::Home));
    }

    #[test]
    fn the_path_never_exceeds_the_cap_and_drops_the_oldest() {
        let mut path = Path::new();
        for i in 1..=K_NAV_DEPTH + 3 {
            path.push(at(Screen::Memos, i));
            assert!(path.depth() <= K_NAV_DEPTH);
        }
        assert_eq!(path.depth(), K_NAV_DEPTH);
        assert_eq!(path.current().cursor, K_NAV_DEPTH + 3);
    }

    #[test]
    fn the_deepest_map_path_fits() {
        // Home → Menu → Memos → Detail → Settings → Tutorial: six places.
        let mut path = Path::new();
        path.push(Place::new(Screen::Menu));
        path.push(Place::new(Screen::Memos));
        path.push(Place::new(Screen::MemoDetail));
        path.push(Place::new(Screen::SETTINGS));
        path.push(Place::new(Screen::Tutorial));
        assert_eq!(path.depth(), K_NAV_DEPTH);
        assert_eq!(path.places()[0], Place::new(Screen::Home));
    }

    #[test]
    fn clear_forgets_the_path() {
        let mut path = Path::new();
        path.push(at(Screen::Menu, 2));
        path.push(at(Screen::SETTINGS, 4));
        path.clear();
        assert_eq!(path, Path::new());
    }

    mod properties {
        use super::*;
        use proptest::prelude::*;

        #[derive(Debug, Clone)]
        enum Op {
            Push(usize),
            Pop,
            Clear,
            Cursor(usize),
        }

        fn op() -> impl Strategy<Value = Op> {
            prop_oneof![
                (0usize..1000).prop_map(Op::Push),
                Just(Op::Pop),
                Just(Op::Clear),
                (0usize..1000).prop_map(Op::Cursor),
            ]
        }

        proptest! {
            #[test]
            fn the_path_is_never_empty_and_never_deeper_than_the_cap(
                ops in proptest::collection::vec(op(), 0..60)
            ) {
                let mut path = Path::new();
                for op in ops {
                    match op {
                        Op::Push(c) => path.push(Place::at(Screen::Memos, c)),
                        Op::Pop => { path.pop(); }
                        Op::Clear => path.clear(),
                        Op::Cursor(c) => path.set_cursor(c),
                    }
                    prop_assert!(path.depth() >= 1);
                    prop_assert!(path.depth() <= K_NAV_DEPTH);
                    prop_assert_eq!(path.current(), &path.places()[path.depth() - 1]);
                }
            }

            #[test]
            fn a_push_then_a_pop_leaves_the_path_as_it_was(
                before in proptest::collection::vec(0usize..1000, 0..K_NAV_DEPTH - 1),
                pushed in 0usize..1000,
            ) {
                let mut path = Path::new();
                for c in before {
                    path.push(Place::at(Screen::Memos, c));
                }
                let saved = path.clone();
                path.push(Place::at(Screen::MemoDetail, pushed));
                prop_assert_eq!(path.pop(), Some(Place::at(Screen::MemoDetail, pushed)));
                prop_assert_eq!(path, saved);
            }
        }
    }
}
