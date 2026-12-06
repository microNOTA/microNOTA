// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used)] // helpers of a test file, outside `#[test]` functions

//! The map walk: the real `App` on the in-memory card, driven by every gesture from every state it
//! can reach.
//!
//! The walk is a breadth-first search over the screens, the BACK path, the cursor of the screen
//! on show, the list selection and the labels. A state is reached by replaying its gestures
//! from a fresh device (virtual time is cheap, the `World` is not `Clone`). From each state
//! every gesture is tried, and the walk checks what the specification says of the map:
//!
//! - every label answers (the gesture changes the screen, the path, the selection, the view or asks
//!   for an effect) and a gesture without a label is dropped silently;
//! - a push is undone by BACK (A long) with the opener's path and selection, Home is reached by
//!   repeated BACK and by one HOME (the short chord) from every screen that listens to them;
//! - the long chord is HOME from every screen where the chords act but Home (the path cleared), on
//!   Home it is SETTINGS, and A long on Home starts a recording (`REC`);
//! - every screen has an exit, and the path never grows past `K_NAV_DEPTH`.
//!
//! The mutation tests drop one transition from the driver and require the walk to complain. The
//! storage-identity walk leaves out the gestures that write on purpose (a recording, a deletion, a
//! real setting) and requires the card and the settings to stay byte-identical after every replay.
//! The screens of web mode and the sleep are walked by their own tests below and in `app_sleep.rs`.

mod common;

use std::collections::{BTreeSet, HashSet, VecDeque};
use std::sync::OnceLock;

use nota_core::app::{Effect, Screen, StoreCmd};
use nota_core::nav::{chords_act, has_views, Label, Labels, Place};
use nota_core::params::{K_NAV_DEPTH, P_SLEEP_STEPS};
use nota_core::settings::UiSettings;
use nota_core::view::{LockCard, LockView, SettingKey, SettingsLevel};
use nota_core::view::{ToastKind, ViewModel};
use nota_core::web::WebState;
use nota_core::Button;
use nota_sim::{card_with, home, ms, Script, World};
use nota_storage::CardSnapshot;

/// Gestures a replay is made of before a state is not expanded any further: the real Settings rows
/// take that many presses to walk after a recording.
const MAX_PREFIX: usize = 16;

/// The walk is a bounded search: a state space beyond this is a finding, not a slow test.
const MAX_STATES: usize = 1_500;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum G {
    AShort,
    ALong,
    BShort,
    BLong,
    ChordShort,
    ChordLong,
}

const GESTURES: [G; 6] = [
    G::AShort,
    G::ALong,
    G::BShort,
    G::BLong,
    G::ChordShort,
    G::ChordLong,
];

/// The screens of `nav::Screen` by name; the match is exhaustive so a new screen stops this
/// file from compiling until the walk says where it is covered.
fn kind(screen: &Screen) -> &'static str {
    match screen {
        Screen::Boot => "Boot",
        Screen::TimeSync => "TimeSync",
        Screen::Home => "Home",
        Screen::Menu => "Menu",
        Screen::Memos => "Memos",
        Screen::MemoDetail => "MemoDetail",
        Screen::Tasks => "Tasks",
        Screen::Calendar => "Calendar",
        Screen::Projects => "Projects",
        Screen::Settings(_) => "Settings",
        Screen::Tutorial => "Tutorial",
        Screen::Sending => "Sending",
        Screen::Costs => "Costs",
        Screen::Update => "Update",
        Screen::UpdateRun => "UpdateRun",
        Screen::About => "About",
        Screen::Lock => "Lock",
        Screen::Locked => "Locked",
        Screen::Drive => "Drive",
        Screen::CardNotReadable => "CardNotReadable",
        Screen::RecStarting => "RecStarting",
        Screen::Recording => "Recording",
        Screen::Stopping => "Stopping",
        Screen::PlayStarting => "PlayStarting",
        Screen::Deleting => "Deleting",
        Screen::Dialog { .. } => "Dialog",
        Screen::Setup { .. } => "Setup",
        Screen::Joining => "Joining",
        Screen::WebReady => "WebReady",
        Screen::Standby => "Standby",
        Screen::Unsupported => "Unsupported",
        Screen::Hello => "Hello",
        Screen::Reminder { .. } => "Reminder",
        Screen::Questions => "Questions",
        Screen::Question(_) => "Question",
        Screen::Event(_) => "Event",
        Screen::ProjectTasks(_) => "ProjectTasks",
    }
}

/// The screens the gesture walk must reach, and where the others are walked.
fn walked_kinds() -> Vec<&'static str> {
    let mut kinds = vec![
        "Home",
        "Menu",
        "Memos",
        "MemoDetail",
        "Settings",
        "RecStarting",
        "Recording",
        "Stopping",
        "PlayStarting",
        "Deleting",
        "Dialog",
        "Tutorial",
        "Sending",
        "About",
        "Questions",
    ];
    kinds.extend(["Tasks", "Calendar", "Projects"]);
    kinds
}

/// The levels of the settings tree by name, as the walk notes them beside the screens.
fn settings_level_kind(level: SettingsLevel) -> &'static str {
    match level {
        SettingsLevel::Top => "Settings/top",
        SettingsLevel::Defaults => "Settings/defaults",
        SettingsLevel::Display => "Settings/display",
        SettingsLevel::Buttons => "Settings/buttons",
        SettingsLevel::Advanced => "Settings/advanced",
        SettingsLevel::Reset => "Settings/reset",
    }
}

/// The levels the gesture walk must reach and leave: every level with rows that no setting
/// hides. `ADVANCED ›` needs the `ADVANCED` toggle, a real setting the walk does not press: its
/// own test below opens and leaves it.
fn settings_levels_walked() -> Vec<&'static str> {
    [
        SettingsLevel::Top,
        SettingsLevel::Defaults,
        SettingsLevel::Display,
        SettingsLevel::Buttons,
        SettingsLevel::Reset,
    ]
    .map(settings_level_kind)
    .to_vec()
}

/// Screens that need a boot of their own: `app_boot.rs` (Boot, TimeSync, Unsupported), `app_hello.rs` (Hello), the web
/// tests below (Setup, Joining, WebReady), `app_sleep.rs` (Standby) and `app/tests/reminder.rs` of the core crate
/// (Reminder: only an alarm or a deadline opens it) and `app_nav.rs` (Question, Event and ProjectTasks: only an agenda
/// with a question, an event or a project's tasks leads to them; the walk's card has no agenda), and `app/tests/device.rs`
/// of the core crate (Update: the sim's device has no update facts, so the row is not in its tree).
const WALKED_ELSEWHERE: [&str; 13] = [
    "Boot",
    "TimeSync",
    "Unsupported",
    "Hello",
    "Setup",
    "Joining",
    "WebReady",
    "Standby",
    "Reminder",
    "Question",
    "Event",
    "ProjectTasks",
    "Update",
];

fn transient(screen: &Screen) -> bool {
    matches!(
        screen,
        Screen::RecStarting | Screen::Stopping | Screen::PlayStarting | Screen::Deleting
    )
}

// --- the device ------------------------------------------------------------------------

fn recording_bytes(secs: u64) -> u64 {
    secs * 16_000 * 2
}

/// Home with three memos of 30 s, set up, and the longest idle time so that no replay sleeps.
fn fresh() -> World {
    let mut boot = common::boot(true, false);
    boot.ui_settings = UiSettings {
        sleep: *P_SLEEP_STEPS.last().expect("sleep steps"),
        ..boot.ui_settings
    };
    let card = card_with(&[
        (1, recording_bytes(30)),
        (2, recording_bytes(30)),
        (3, recording_bytes(30)),
    ]);
    let mut world = World::new(boot, Some(card));
    world.net.in_range = vec![home()];
    world.store_latency = ms(120); // a card answers in tens of milliseconds: the transitions can be seen
    world.start();
    world.run_for(ms(1_000));
    world
}

/// Everything a check compares: the screen, the path, the selection, the view without its rail
/// (the rail collapses by itself) and the labels.
#[derive(Debug, Clone, PartialEq)]
struct Look {
    screen: Screen,
    places: Vec<Place>,
    selected: Option<usize>,
    ids: Vec<u32>,
    web_on: bool,
    view: String,
    labels: Labels,
    /// The Settings row under the cursor, on Settings.
    row: Option<SettingKey>,
    /// The lock's pattern or PIN entry takes the raw edges of the buttons: it has no labels and every press is a symbol or a digit,
    /// so the walk does not try gestures there (the entry's own tests do, `lock_row.rs`).
    raw_entry: bool,
}

fn look(world: &World) -> Look {
    let row = match world.app.view() {
        ViewModel::Settings(view) => view.rows.get(view.cursor).map(|row| row.key),
        _ => None,
    };
    let raw_entry = matches!(
        world.app.view(),
        ViewModel::Lock(LockView {
            card: LockCard::Pattern { .. } | LockCard::Pin { .. },
            ..
        })
    ) && world.app.screen() == Screen::Lock;
    let view = format!("{:?}", world.app.view())
        .replace("rail: Expanded", "")
        .replace("rail: Slim", "")
        .replace("rail: None", "");
    Look {
        screen: world.app.screen(),
        places: world.app.path().places().to_vec(),
        selected: world.app.list().selected_index(),
        ids: world
            .app
            .list()
            .ids()
            .iter()
            .map(|id| id.number())
            .collect(),
        web_on: world.app.web().is_on(),
        view,
        labels: world.app.labels(),
        row,
        raw_entry,
    }
}

impl Look {
    /// The state the search deduplicates on: the screens of the path, the cursor of the place
    /// on show, the selection (not on Settings and the tutorial) and the labels (they tell a
    /// playing detail from a stopped one).
    fn signature(&self) -> String {
        let screens: Vec<&str> = self.places.iter().map(|p| kind(&p.screen)).collect();
        let cursor = self.places.last().map_or(0, |p| p.cursor);
        // on Settings and the tutorial the list selection below plays no part: one state for
        // all of them (the BACK checks still compare the selection)
        let selected = match self.screen {
            Screen::Settings(_) | Screen::Tutorial => None,
            _ => self.selected,
        };
        format!(
            "{:?} {screens:?} cursor {cursor} selected {selected:?} {:?}",
            self.screen, self.labels
        )
    }
}

/// Whether `gesture` has a label here: the chords exist wherever they act.
fn labelled(look: &Look, gesture: G) -> bool {
    match gesture {
        G::AShort => look.labels.a[0].is_some(),
        G::ALong => look.labels.a[1].is_some(),
        G::BShort => look.labels.b[0].is_some(),
        G::BLong => look.labels.b[1].is_some(),
        // the short chord of a screen with views switches the view and is labelled with the view it
        // leads to; without a word it does nothing
        G::ChordShort if has_views(&look.screen) => look.labels.chord.is_some(),
        G::ChordShort | G::ChordLong => chords_act(&look.screen),
    }
}

/// Whether A long is BACK on the screen of `look`.
fn back_here(look: &Look) -> bool {
    look.labels.a[1] == Some(Label::Back)
}

// --- the driver ------------------------------------------------------------------------

/// One transition the driver swallows, to prove that the walk notices a missing one.
#[derive(Debug, Clone, Copy)]
struct Mutation {
    screens: &'static [&'static str],
    gesture: G,
}

/// Runs `by` in slices of 50 ms and notes the screens on show in between, so the transitions
/// are seen too.
fn run_sampled(world: &mut World, seen: &mut BTreeSet<&'static str>, by: u64) {
    for _ in 0..by / 50 {
        world.run_for(ms(50));
        seen.insert(kind(&world.app.screen()));
        if let Screen::Settings(level) = world.app.screen() {
            seen.insert(settings_level_kind(level));
        }
        if world.app.screen() == Screen::Calendar {
            seen.insert(calendar_view_kind(&world.app.view()));
        }
    }
}

/// Which of the Calendar's views is on show: the walk notes them beside the screens, so a test can
/// require that the week and the month were reached.
fn calendar_view_kind(view: &ViewModel) -> &'static str {
    match view {
        ViewModel::CalendarWeek(_) => "Calendar/week",
        ViewModel::CalendarMonth(_) => "Calendar/month",
        ViewModel::Undated(_) => "Calendar/undated",
        _ => "Calendar/day",
    }
}

/// The gesture as the buttons do it, with the pause the screen needs to answer.
fn perform(world: &mut World, seen: &mut BTreeSet<&'static str>, gesture: G) {
    if world.app.screen() == Screen::Recording {
        run_sampled(world, seen, 3_500); // P_MIN_KEEP (3 s): shorter recordings are discarded
    }
    let script = match gesture {
        G::AShort => Script::new().press(Button::A, ms(120)),
        G::ALong => Script::new().press(Button::A, ms(700)),
        G::BShort => Script::new().press(Button::B, ms(120)),
        G::BLong => Script::new().press(Button::B, ms(700)),
        G::ChordShort => chord(100),
        G::ChordLong => chord(700),
    };
    let pause = match gesture {
        G::AShort | G::BShort | G::ChordShort => 700,
        _ => 1_000,
    };
    world.play(&script);
    run_sampled(world, seen, pause);
    settle(world, seen);
}

fn chord(hold: u64) -> Script {
    Script::new()
        .down(Button::A)
        .wait(ms(20))
        .down(Button::B)
        .wait(ms(hold))
        .up(Button::A)
        .up(Button::B)
}

/// Waits until a transition is over, web mode has joined or ended, and the toast has ended (it
/// would swallow the next press).
fn settle(world: &mut World, seen: &mut BTreeSet<&'static str>) {
    for _ in 0..400 {
        let radio_busy = matches!(
            world.app.web().state(),
            WebState::Joining | WebState::SetupJoining | WebState::Ending
        );
        if !transient(&world.app.screen()) && world.app.toast().is_none() && !radio_busy {
            return;
        }
        run_sampled(world, seen, 100);
    }
    panic!("the screen {:?} never settled", world.app.screen());
}

// --- the walk --------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Rule {
    Reached,
    Label,
    Dropped,
    Back,
    Home,
    LongChord,
    Rec,
    Exit,
    Depth,
    Leak,
    Identity,
    Size,
}

#[derive(Debug, Default)]
struct Report {
    errors: Vec<(Rule, String)>,
    seen: BTreeSet<&'static str>,
    states: usize,
    edges: usize,
    labels_checked: usize,
    pushes_checked: usize,
    max_depth: usize,
    /// States first met at the longest replay, not expanded: 0 when the search closed by itself.
    unexpanded: usize,
}

impl Report {
    fn fail(&mut self, rule: Rule, text: String) {
        self.errors.push((rule, text));
    }

    fn failed(&self, rule: Rule) -> Vec<&str> {
        self.errors
            .iter()
            .filter(|(r, _)| *r == rule)
            .map(|(_, text)| text.as_str())
            .collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// Every gesture, recordings and deletions included.
    Full,
    /// Only gestures that write nothing; the card and the settings must stay identical.
    Safe,
}

struct Walker {
    mode: Mode,
    mutation: Option<Mutation>,
    report: Report,
}

/// A world replayed to a state, and what the device held when it had just started.
struct Replay {
    world: World,
    card: CardSnapshot,
    settings: String,
}

impl Walker {
    fn new(mode: Mode, mutation: Option<Mutation>) -> Walker {
        Walker {
            mode,
            mutation,
            report: Report::default(),
        }
    }

    fn step(&mut self, world: &mut World, gesture: G) {
        let dropped = self.mutation.is_some_and(|m| {
            m.screens.contains(&kind(&world.app.screen())) && m.gesture == gesture
        });
        if dropped {
            // the transition is missing: the button was pressed and nothing answered
            let pause = if matches!(gesture, G::AShort | G::BShort | G::ChordShort) {
                700
            } else {
                1_000
            };
            run_sampled(world, &mut self.report.seen, pause);
        } else {
            perform(world, &mut self.report.seen, gesture);
        }
    }

    fn replay(&mut self, prefix: &[G]) -> Replay {
        let mut world = fresh();
        let card = world.card().snapshot();
        let settings = world.settings.snapshot();
        for &gesture in prefix {
            self.step(&mut world, gesture);
        }
        Replay {
            world,
            card,
            settings,
        }
    }

    /// Whether the mode lets `gesture` be tried in `look`: the safe walk leaves out the
    /// gestures that write on purpose.
    fn allowed(&self, look: &Look, gesture: G) -> bool {
        if look.raw_entry {
            return false;
        }
        if self.mode == Mode::Full {
            return true;
        }
        let records = look.screen == Screen::Home && gesture == G::ALong;
        // a delete, and the YES of a reset question
        let deletes = matches!(look.screen, Screen::Dialog { .. }) && gesture == G::AShort;
        // every row but the ones that open a level, the card or a reset question: the real settings,
        // `TUTORIAL` among them (leaving it stores the seen flag)
        let real_setting = look.screen.is_settings()
            && gesture == G::BLong
            && !matches!(
                look.row,
                Some(
                    SettingKey::Menu(_)
                        | SettingKey::Sending
                        | SettingKey::Costs
                        | SettingKey::Update
                        | SettingKey::About
                        | SettingKey::ResetSettings
                        | SettingKey::ResetAll
                        | SettingKey::ResetPassword
                        | SettingKey::UsbFlash
                )
            );
        !(records || deletes || real_setting)
    }

    fn run(mut self) -> Report {
        let root = look(&self.replay(&[]).world);
        let mut known: HashSet<String> = HashSet::from([root.signature()]);
        let mut queue: VecDeque<Vec<G>> = VecDeque::from([Vec::new()]);
        while let Some(prefix) = queue.pop_front() {
            self.report.states += 1;
            let here = look(&self.replay(&prefix).world);
            self.report.max_depth = self.report.max_depth.max(here.places.len());
            if here.places.len() > K_NAV_DEPTH {
                self.report.fail(
                    Rule::Depth,
                    format!("{prefix:?}: {} places on the path", here.places.len()),
                );
            }
            self.check_home_by_back(&prefix, &here);
            let mut exits = false;
            let mut tried = false;
            for gesture in GESTURES {
                if !self.allowed(&here, gesture) {
                    continue;
                }
                tried = true;
                let after = self.edge(&prefix, &here, gesture);
                exits |= labelled(&here, gesture) && after.screen != here.screen;
                if known.insert(after.signature()) {
                    if prefix.len() < MAX_PREFIX {
                        let mut next = prefix.clone();
                        next.push(gesture);
                        queue.push_back(next);
                    } else {
                        self.report.unexpanded += 1;
                    }
                }
            }
            if tried && !exits && self.mode == Mode::Full {
                self.report.fail(
                    Rule::Exit,
                    format!("{prefix:?} on {:?}: no exit", here.screen),
                );
            }
            if known.len() > MAX_STATES {
                self.report
                    .fail(Rule::Size, format!("more than {MAX_STATES} states"));
                break;
            }
        }
        for kind in walked_kinds().into_iter().chain(settings_levels_walked()) {
            if !self.report.seen.contains(kind) {
                self.report
                    .fail(Rule::Reached, format!("{kind} was never on show"));
            }
        }
        self.report
    }

    /// Tries `gesture` in the state `prefix` leads to and checks what came of it.
    fn edge(&mut self, prefix: &[G], before: &Look, gesture: G) -> Look {
        self.report.edges += 1;
        let mut replay = self.replay(prefix);
        let effects = replay.world.asked().len();
        let frames = replay.world.frames.len();
        self.step(&mut replay.world, gesture);
        let after = look(&replay.world);
        let asked: Vec<Effect> = replay.world.asked().split_off(effects);
        let toast = replay
            .world
            .frames
            .items()
            .split_off(frames)
            .iter()
            // the clock sync that web mode starts by itself shows its own toast
            .any(|frame| matches!(frame, ViewModel::Toast { toast, .. } if toast.kind != ToastKind::SettingClock));
        let at = format!("{prefix:?} + {gesture:?} on {:?}", before.screen);

        self.check_answer(&at, before, &after, &asked, toast, gesture);
        self.check_leaks(&at, &replay.world);
        if self.mode == Mode::Safe {
            if replay.world.card().snapshot() != replay.card {
                self.report
                    .fail(Rule::Identity, format!("{at}: the card changed"));
            }
            if replay.world.settings.snapshot() != replay.settings {
                self.report
                    .fail(Rule::Identity, format!("{at}: the settings changed"));
            }
        }
        if after.places.len() > before.places.len() && back_here(&after) {
            self.check_back(&at, prefix, before, gesture);
        }
        if gesture == G::ChordLong && chords_act(&before.screen) {
            let expected = if before.screen == Screen::Home {
                after.screen.is_settings()
            } else {
                after.screen == Screen::Home && after.places.len() <= 1
            };
            if !expected {
                self.report.fail(
                    Rule::LongChord,
                    format!(
                        "{at}: the long chord led to {:?} {:?}",
                        after.screen, after.places
                    ),
                );
            }
        }
        if gesture == G::ALong && before.labels.a[1] == Some(Label::Rec) {
            let started = matches!(after.screen, Screen::Recording | Screen::Stopping);
            if !started {
                self.report
                    .fail(Rule::Rec, format!("{at}: REC led to {:?}", after.screen));
            }
        }
        after
    }

    /// A labelled gesture does something (it changes the place or the view, shows a toast or asks for
    /// an effect); a gesture without a label does nothing at all. MARK shows on the next tick of the
    /// band, which the recording tests read.
    fn check_answer(
        &mut self,
        at: &str,
        before: &Look,
        after: &Look,
        asked: &[Effect],
        toast: bool,
        g: G,
    ) {
        // The recording screen redraws every second by itself; `settle` waits for the radio, so
        // web mode is quiet between gestures.
        let steady = before.screen != Screen::Recording;
        let looks_other = (
            &before.screen,
            &before.places,
            &before.labels,
            before.web_on,
        ) != (&after.screen, &after.places, &after.labels, after.web_on)
            || before.ids != after.ids
            || (steady && before.view != after.view);
        let acted = looks_other
            || toast
            || asked.iter().any(|e| {
                !matches!(
                    e,
                    Effect::Render | Effect::Store(StoreCmd::Probe) | Effect::QueryActivity
                )
            });
        if labelled(before, g) {
            self.report.labels_checked += 1;
            let nowhere_to_go = before.screen == Screen::Recording && g == G::AShort; // MARK: `app_record.rs`
            if !acted && !nowhere_to_go {
                self.report.fail(
                    Rule::Label,
                    format!("{at}: the label promises an action and nothing happened"),
                );
            }
        } else if acted {
            self.report.fail(
                Rule::Dropped,
                format!(
                    "{at}: no label, and the screen answered anyway ({}; effects {asked:?})",
                    if before.view != after.view {
                        "the view changed"
                    } else {
                        "the place changed"
                    }
                ),
            );
        }
    }

    /// BACK (A long) after a push returns to the opener with its path, cursor and selection.
    fn check_back(&mut self, at: &str, prefix: &[G], before: &Look, gesture: G) {
        self.report.pushes_checked += 1;
        let mut replay = self.replay(prefix);
        self.step(&mut replay.world, gesture);
        self.step(&mut replay.world, G::ALong);
        let back = look(&replay.world);
        let opener = before.places.last().map(|p| p.screen.clone());
        // a recording makes a new memo and selects it: the selection is only compared while the
        // list is the one that was left
        let selection_kept = back.ids != before.ids || back.selected == before.selected;
        if back.places != before.places || Some(&back.screen) != opener.as_ref() || !selection_kept
        {
            self.report.fail(
                Rule::Back,
                format!(
                    "{at}: BACK returned to {:?} {:?} selected {:?}, not to {:?} {:?} selected {:?}",
                    back.screen,
                    back.places,
                    back.selected,
                    before.screen,
                    before.places,
                    before.selected
                ),
            );
        }
    }

    /// Repeated BACK (A long) and one HOME (the short chord) reach Home from every screen that
    /// listens to them; the dialog and the recording screen ignore the chord.
    fn check_home_by_back(&mut self, prefix: &[G], here: &Look) {
        if !chords_act(&here.screen) {
            let mut replay = self.replay(prefix);
            self.step(&mut replay.world, G::ChordShort);
            if look(&replay.world).screen != here.screen {
                self.report.fail(
                    Rule::Home,
                    format!("{prefix:?}: HOME left {:?}, which ignores it", here.screen),
                );
            }
            return;
        }
        if here.screen == Screen::Home {
            return;
        }
        let mut replay = self.replay(prefix);
        self.step(&mut replay.world, G::ChordShort);
        // on a screen with views the short chord is the view switch, never HOME: BACK leaves it in
        // one press and is walked below
        let home_expected = !has_views(&here.screen);
        if (replay.world.app.screen() == Screen::Home) != home_expected {
            self.report.fail(
                Rule::Home,
                format!(
                    "{prefix:?} on {:?}: HOME ended on {:?}",
                    here.screen,
                    replay.world.app.screen()
                ),
            );
        }
        if !back_here(here) {
            return;
        }
        let mut replay = self.replay(prefix);
        for _ in 0..=K_NAV_DEPTH {
            let now = look(&replay.world);
            if now.screen == Screen::Home || !back_here(&now) {
                break;
            }
            self.step(&mut replay.world, G::ALong);
        }
        if replay.world.app.screen() != Screen::Home {
            self.report.fail(
                Rule::Home,
                format!(
                    "{prefix:?} on {:?}: BACK ended on {:?}",
                    here.screen,
                    replay.world.app.screen()
                ),
            );
        }
    }

    /// No sample memo in the list, none in what the device asked of its stores, no sample title in
    /// the text of the events and effects (what the `trace` build logs).
    fn check_leaks(&mut self, at: &str, world: &World) {
        let on_card = |id: u32| {
            world
                .card()
                .contents(&format!("{}/R{id:07}.WAV", nota_core::card_root!()))
                .is_some()
        };
        for id in world.app.list().ids() {
            if (9_001..=9_008).contains(&id.number()) || !on_card(id.number()) {
                self.report.fail(
                    Rule::Leak,
                    format!("{at}: memo {} is not on the card", id.number()),
                );
            }
        }
        let mut text = String::new();
        for effect in world.effects.items() {
            text.push_str(&format!("{effect:?}\n"));
        }
        for event in world.events.items() {
            text.push_str(&format!("{event:?}\n"));
        }
        for title in sample_titles() {
            if text.contains(title) {
                self.report
                    .fail(Rule::Leak, format!("{at}: the log text holds {title:?}"));
            }
        }
        if (9_001..=9_008)
            .any(|n| text.contains(&format!("({n})")) || text.contains(&format!(" {n}")))
        {
            self.report.fail(
                Rule::Leak,
                format!("{at}: a sample memo number in the log text"),
            );
        }
    }
}

#[cfg(feature = "placeholders")]
fn sample_titles() -> Vec<&'static str> {
    use nota_core::sample;
    sample::MEMOS.iter().map(|m| m.title).collect()
}

#[cfg(not(feature = "placeholders"))]
fn sample_titles() -> Vec<&'static str> {
    Vec::new()
}

fn full_walk() -> &'static Report {
    static REPORT: OnceLock<Report> = OnceLock::new();
    REPORT.get_or_init(|| Walker::new(Mode::Full, None).run())
}

fn safe_walk() -> &'static Report {
    static REPORT: OnceLock<Report> = OnceLock::new();
    REPORT.get_or_init(|| Walker::new(Mode::Safe, None).run())
}

fn assert_none(report: &Report, rule: Rule) {
    let found = report.failed(rule);
    assert!(
        found.is_empty(),
        "{rule:?}: {} finding(s), the first ones:\n{}",
        found.len(),
        found.iter().take(8).copied().collect::<Vec<_>>().join("\n")
    );
}

// --- the tests -------------------------------------------------------------------------

#[test]
fn the_walk_is_big_enough_to_mean_something() {
    let report = full_walk();
    assert_none(report, Rule::Size);
    assert!(report.states > 40, "{} states", report.states);
    assert!(report.edges > 8 * 40, "{} edges", report.edges);
    assert!(report.labels_checked > 100);
    assert!(report.pushes_checked > 10);
    // without the sample screens the search closes by itself; with them the lists, the
    // recordings and the sample cursors keep producing states past `MAX_PREFIX` gestures
    if cfg!(not(feature = "placeholders")) {
        assert_eq!(report.unexpanded, 0, "the walk did not close");
    }
}

#[test]
fn every_screen_of_the_map_is_reached() {
    assert_none(full_walk(), Rule::Reached);
    let walked = walked_kinds();
    for &name in WALKED_ELSEWHERE.iter().chain(walked.iter()) {
        assert!(
            ALL_KINDS.contains(&name),
            "{name} is not a screen of the map"
        );
    }
    for name in ALL_KINDS {
        let known = walked.contains(&name) || WALKED_ELSEWHERE.contains(&name);
        assert!(known, "{name} is walked by no test: add it to one");
    }
}

const ALL_KINDS: [&str; 31] = [
    "Boot",
    "TimeSync",
    "Home",
    "Menu",
    "Memos",
    "MemoDetail",
    "Tasks",
    "Calendar",
    "Projects",
    "Settings",
    "Tutorial",
    "Sending",
    "About",
    "RecStarting",
    "Recording",
    "Stopping",
    "PlayStarting",
    "Deleting",
    "Dialog",
    "Setup",
    "Joining",
    "WebReady",
    "Standby",
    "Unsupported",
    "Hello",
    "Reminder",
    "Questions",
    "Question",
    "Event",
    "ProjectTasks",
    "Update",
];

/// The Calendar's week and month are states of the walk, reached by the chord, and every gesture in
/// them is checked like any other (the label answers, BACK leaves).
#[test]
fn the_walk_reaches_the_calendars_week_and_month() {
    for report in [full_walk(), safe_walk()] {
        for view in ["Calendar/day", "Calendar/week", "Calendar/month"] {
            assert!(report.seen.contains(view), "{view} was never on show");
        }
    }
}

#[test]
fn every_label_does_what_it_says_and_a_gesture_without_one_does_nothing() {
    let report = full_walk();
    assert_none(report, Rule::Label);
    assert_none(report, Rule::Dropped);
}

#[test]
fn back_returns_to_the_opener_and_repeated_back_reaches_home() {
    let report = full_walk();
    assert_none(report, Rule::Back);
    assert_none(report, Rule::Home);
}

#[test]
fn the_long_chord_is_home_and_settings_on_home_and_rec_starts_a_recording() {
    let report = full_walk();
    assert_none(report, Rule::LongChord);
    assert_none(report, Rule::Rec);
}

#[test]
fn no_screen_is_a_dead_end_and_the_path_stays_within_k_nav_depth() {
    let report = full_walk();
    assert_none(report, Rule::Exit);
    assert_none(report, Rule::Depth);
    assert!(
        report.max_depth >= 4,
        "the deepest walk is {}",
        report.max_depth
    );
    assert!(report.max_depth <= K_NAV_DEPTH);
}

#[test]
fn the_full_walk_finds_no_sample_memo_in_the_list_the_stores_or_the_log_text() {
    assert_none(full_walk(), Rule::Leak);
}

#[test]
fn a_walk_without_deliberate_writes_leaves_the_card_and_the_settings_byte_identical() {
    let report = safe_walk();
    assert_none(report, Rule::Identity);
    assert_none(report, Rule::Leak);
    assert_none(report, Rule::Size);
    assert!(report.states > 30, "{} states", report.states);
    assert!(
        cfg!(not(feature = "placeholders")) || report.seen.contains("Calendar"),
        "the sample screens were walked"
    );
}

// --- the mutation checks ---------------------------------------------------------------

/// A walk with one transition swallowed by the driver must fail: a dropped label is found.
#[test]
fn a_missing_transition_on_the_menu_fails_the_walk() {
    let walk = Walker::new(
        Mode::Safe,
        Some(Mutation {
            screens: &["Menu"],
            gesture: G::AShort,
        }),
    )
    .run();
    let lost = walk.failed(Rule::Label);
    assert!(
        lost.iter().any(|text| text.contains("on Menu")),
        "the walk did not notice that A short on the Menu does nothing: {:?}",
        walk.errors.iter().take(5).collect::<Vec<_>>()
    );
}

/// A chord that does nothing on the Calendar, though its label promises a view, fails the walk, and
/// the week and the month are then never reached.
#[test]
fn a_missing_calendar_chord_fails_the_walk() {
    let walk = Walker::new(
        Mode::Safe,
        Some(Mutation {
            screens: &["Calendar"],
            gesture: G::ChordShort,
        }),
    )
    .run();
    assert!(
        walk.failed(Rule::Label)
            .iter()
            .any(|text| text.contains("on Calendar")),
        "{:?}",
        walk.errors.iter().take(5).collect::<Vec<_>>()
    );
    assert!(!walk.seen.contains("Calendar/week"));
}

/// The guard itself is checked against a case that must trip it (a control, not only the walks
/// that must not): a memo numbered like a sample one on the card shows in the list.
#[test]
fn the_leak_guard_notices_a_sample_memo_number() {
    let card = card_with(&[(1, recording_bytes(5)), (9_001, recording_bytes(5))]);
    let mut world = World::new(common::boot(true, false), Some(card));
    world.start();
    world.run_for(ms(1_000));
    let mut walker = Walker::new(Mode::Full, None);
    walker.check_leaks("control", &world);
    assert!(
        !walker.report.failed(Rule::Leak).is_empty(),
        "memo 9001 is on the card and in the list"
    );

    let mut clean = Walker::new(Mode::Full, None);
    clean.check_leaks("control", &fresh());
    assert!(clean.report.failed(Rule::Leak).is_empty());
}

/// Without A long on Home nothing reaches the recording screen: the walk names it.
#[test]
fn a_missing_record_transition_leaves_the_recording_screen_unreached() {
    let walk = Walker::new(
        Mode::Full,
        Some(Mutation {
            screens: &["Home", "Joining"],
            gesture: G::ALong,
        }),
    )
    .run();
    assert!(
        walk.failed(Rule::Reached)
            .iter()
            .any(|text| text.contains("Recording")),
        "{:?} seen {:?}",
        walk.failed(Rule::Reached),
        walk.seen
    );
    assert!(!walk.failed(Rule::Label).is_empty());
}

/// BACK that does nothing from the list is found by the pushes and by the way home.
#[test]
fn a_missing_back_transition_fails_the_back_and_home_checks() {
    let walk = Walker::new(
        Mode::Safe,
        Some(Mutation {
            screens: &["Memos"],
            gesture: G::ALong,
        }),
    )
    .run();
    assert!(!walk.failed(Rule::Back).is_empty() || !walk.failed(Rule::Home).is_empty());
}

// --- the screens outside the gesture walk ----------------------------------------------

/// The place web mode was started from, as BACK must show it again.
fn place(world: &World) -> (Screen, Vec<Place>, Option<usize>) {
    (
        world.app.screen(),
        world.app.path().places().to_vec(),
        world.app.list().selected_index(),
    )
}

fn press(world: &mut World, gesture: G) {
    let mut seen = BTreeSet::new();
    perform(world, &mut seen, gesture);
}

/// Web mode starts from Home (the short chord) or from the `WEB UI` row of Settings (B long); the
/// ready screen leaves to that place by OK (B short) with web mode running, A long stops it, and
/// the short chord on Home shows it again.
#[test]
fn the_web_screens_return_to_where_web_mode_was_started() {
    let starts: [(&str, Way, G); 2] = [
        ("Home", |_| {}, G::ChordShort),
        (
            "Settings",
            |w| {
                press(w, G::ChordLong);
                press(w, G::BShort);
                press(w, G::BShort);
            },
            G::BLong,
        ),
    ];
    for (name, way, start) in starts {
        let mut world = fresh();
        way(&mut world);
        let started = place(&world);
        press(&mut world, start);
        world.run_for(ms(4_000));
        assert_eq!(
            world.app.screen(),
            Screen::WebReady,
            "{name}: the ready screen"
        );
        assert!(world.app.web().is_on(), "{name}: web mode runs");
        press(&mut world, G::BShort);
        assert_eq!(place(&world), started, "{name}: OK from the ready screen");
        assert!(world.app.web().is_on(), "{name}: web mode runs after OK");
    }
    let mut world = fresh();
    press(&mut world, G::ChordShort);
    world.run_for(ms(4_000));
    press(&mut world, G::ChordShort);
    assert_eq!(world.app.screen(), Screen::Home);
    press(&mut world, G::ChordShort);
    assert_eq!(world.app.screen(), Screen::WebReady, "shown again");
    press(&mut world, G::ALong);
    assert!(!world.app.web().is_on(), "A long stops web mode");
    assert_eq!(world.app.screen(), Screen::Home);
}

/// How a scenario gets from Home to a starting point.
type Way = fn(&mut World);

#[test]
fn a_device_that_is_not_set_up_walks_its_setup_views_and_back_returns() {
    let mut world = common::device(false, false);
    let started = place(&world);
    press(&mut world, G::ChordShort);
    world.run_for(ms(1_000));
    let Screen::Setup { page, .. } = world.app.screen() else {
        panic!("setup mode: {:?}", world.app.screen());
    };
    assert!(world.app.web().is_on());

    // B short and A short walk the views, forward and back
    press(&mut world, G::BShort);
    let Screen::Setup { page: next, .. } = world.app.screen() else {
        panic!("still on the setup screen");
    };
    assert_ne!(page, next, "B short shows the next view");
    press(&mut world, G::AShort);
    assert!(matches!(world.app.screen(), Screen::Setup { page: p, .. } if p == page));

    press(&mut world, G::BLong);
    assert_eq!(place(&world), started, "OK from the setup screen");
    assert!(world.app.web().is_on(), "web mode keeps running");
    press(&mut world, G::ChordShort);
    assert!(
        matches!(world.app.screen(), Screen::Setup { .. }),
        "shown again"
    );
    // A long is STOP there
    press(&mut world, G::ALong);
    assert!(!world.app.web().is_on(), "A long stops web mode");
    assert_eq!(world.app.screen(), Screen::Home);
}

/// A long while joining is `CANCEL`; no recording starts, the radio is off and Home shows again.
#[test]
fn cancel_while_joining_stops_the_radio_and_records_nothing() {
    let mut world = common::device(true, false);
    common::combo(&mut world);
    assert_eq!(world.app.screen(), Screen::Joining, "the join is under way");
    let labels = world.app.labels();
    assert_eq!(labels.a, [None, Some(Label::Cancel)]);
    assert_eq!(labels.b, [None; 2]);

    world.press(Button::A, ms(700));
    world.run_for(ms(1_500));
    assert_eq!(world.app.screen(), Screen::Home);
    assert!(!world.app.web().is_on(), "the radio is off");
    assert!(
        !world
            .asked()
            .iter()
            .any(|e| matches!(e, Effect::Store(StoreCmd::BeginCapture))),
        "no recording"
    );
}

/// `ADVANCED ›` appears with its toggle; B long opens it, A long leaves it with the cursor on its
/// row, and the toggle off hides it again.
#[test]
fn the_advanced_level_is_reached_and_left_once_its_toggle_is_on() {
    let mut world = fresh();
    press(&mut world, G::ChordLong);
    let top = |world: &World| match world.app.view() {
        ViewModel::Settings(view) => view.rows.iter().map(|row| row.key).collect::<Vec<_>>(),
        other => panic!("Settings expected, got {other:?}"),
    };
    let toggle = top(&world)
        .iter()
        .position(|key| *key == SettingKey::Advanced)
        .expect("ADVANCED");
    for _ in 0..toggle {
        press(&mut world, G::BShort);
    }
    press(&mut world, G::BLong);
    assert_eq!(
        top(&world)[toggle + 1],
        SettingKey::Menu(SettingsLevel::Advanced)
    );
    press(&mut world, G::BShort);
    press(&mut world, G::BLong);
    assert_eq!(
        world.app.screen(),
        Screen::Settings(SettingsLevel::Advanced)
    );
    assert_eq!(world.app.labels().a[1], Some(Label::Back));
    press(&mut world, G::ALong);
    assert_eq!(world.app.screen(), Screen::SETTINGS);
    assert_eq!(world.app.path().current().cursor, toggle + 1);
    press(&mut world, G::AShort);
    press(&mut world, G::BLong);
    assert!(!top(&world).contains(&SettingKey::Menu(SettingsLevel::Advanced)));
}

/// The walk's list holds only the card's memos, whatever the build.
#[test]
fn the_list_holds_only_the_cards_memos_after_the_walk() {
    let mut world = fresh();
    press(&mut world, G::AShort);
    press(&mut world, G::BShort);
    assert!(full_walk().seen.contains("Tasks"));
    assert!(world.app.list().ids().iter().all(|id| id.number() <= 3));
}
