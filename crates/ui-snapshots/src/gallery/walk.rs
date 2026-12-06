// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The walk sheet: the workbench with the new walk (the cursor on `PLAY`, on a pill, in a pill's list, on `DELETE`), the
//! summary that scrolls (first, middle and last step), the play strip (stopped, playing, paused) and the memos that are
//! not organised or set aside, walked. Every picture is the real drawers' scene (`workbench`, `memo_detail`): the strip
//! shows the play icon while stopped or paused, the pause icon while playing, and ten segments hatched until played.

use nota_core::agenda::model::{ChangeId, ChangeKind, EventId, QuestionId, TaskId};
use nota_core::nav::{Action, Label, Rail};
use nota_core::transcribe::answer::{Class, NetKind};
use nota_core::transcribe::preview::Excerpt;
use nota_core::transcribe::session::Glyph;
use nota_core::transcribe::state::{MemoState, Reason};
use nota_core::tz::UTC;
use nota_core::view::{
    Bench, ChangeWhat, Chrome, DueLabel, MemoDetailView, Panel, PanelChange, PanelEvent, PanelTask,
    Pill, PlayState, Preview, Stop, Subject, WorkbenchView,
};
use nota_core::{BatteryReading, Theme};
use nota_ui::screens::memo_detail::memo_detail;
use nota_ui::screens::workbench::workbench;
use nota_ui::{Scene, EN};

use crate::{at, id, need, Fallible, Fixture};

/// A 185 s memo (`03:05`): 30 % is 55 s, 60 % is 111 s.
const LENGTH: u64 = 185;

const SUMMARY: [&str; 3] = [
    "Demo build on the board by noon",
    "Ana takes the slides",
    "Dentist moved to next Thursday",
];

/// Three long bullets: more lines than the middle has rows.
const LONG: [&str; 3] = [
    "Demo build on the board by noon, Ana brings the slides",
    "Dentist moved to next Thursday at 15:00, so leave the review early and bring the insurance card",
    "Book the early train to Hamburg on Monday, two seats",
];

const TRANSCRIPT: &str = "Okay so for the sprint review on Thursday we need the demo build on \
    the board by noon, Ana takes the slides and I will write up the open questions.";

fn battery() -> BatteryReading {
    BatteryReading::new(3900, 80).unwrap_or_else(BatteryReading::none)
}

fn chrome() -> Chrome {
    Chrome {
        battery: battery(),
        web: None,
        rail: Rail::Expanded,
        glyph: Glyph::ABSENT,
    }
}

fn subject() -> Fallible<Subject> {
    Ok(Subject {
        id: id(48)?,
        recorded_at: Some(at(22, 9, 10)?),
        tz: UTC,
    })
}

// --- the memo's result ---------------------------------------------------------------------------------

fn task(n: u32, title: &str, done: bool, due: DueLabel) -> Fallible<PanelTask> {
    Ok(PanelTask {
        id: need(TaskId::new(n), "task id")?,
        title: title.to_string(),
        done,
        due,
    })
}

fn tasks() -> Fallible<Vec<PanelTask>> {
    Ok(vec![
        task(1, "Demo build on the board", false, DueLabel::Time(12 * 60))?,
        task(
            2,
            "Write up the battery questions",
            false,
            DueLabel::Weekday(nota_core::time::Weekday::Fri),
        )?,
        task(3, "Order oat milk", true, DueLabel::None)?,
    ])
}

fn events() -> Fallible<Vec<PanelEvent>> {
    let date = |day| need(nota_core::date::CivilDate::new(2026, 10, day), "date");
    Ok(vec![
        PanelEvent {
            id: need(EventId::new(1), "event id")?,
            title: "Sprint review".to_string(),
            day: Some(date(22)?),
            minute: Some(10 * 60),
        },
        PanelEvent {
            id: need(EventId::new(2), "event id")?,
            title: "Dentist".to_string(),
            day: Some(date(29)?),
            minute: Some(15 * 60),
        },
    ])
}

fn changes() -> Fallible<Vec<PanelChange>> {
    Ok(vec![
        PanelChange {
            what: ChangeWhat::Applied {
                id: need(ChangeId::new(1), "change id")?,
                undone: false,
            },
            kind: ChangeKind::Done,
            title: "Send the invoice to Berger".to_string(),
            more: 0,
        },
        PanelChange {
            what: ChangeWhat::Asked(need(QuestionId::new(2), "question id")?),
            kind: ChangeKind::RescheduleEvent,
            title: "Dentist".to_string(),
            more: 0,
        },
    ])
}

/// What B long does at `at`: a pill is opened (`OPEN`), an item acts as it does on the workbench.
fn action_of(at: Bench, tasks: &[PanelTask]) -> Action {
    match at {
        Bench::Main(Stop::Play | Stop::Delete) => Action::Usual,
        Bench::Main(Stop::Pill(_)) => Action::Is(Label::Open),
        Bench::List(Pill::Tasks, at) => match tasks.get(at) {
            Some(task) if task.done => Action::Is(Label::Open),
            Some(_) => Action::Is(Label::Done),
            None => Action::Nothing,
        },
        Bench::List(Pill::Events, _) => Action::Is(Label::Open),
        Bench::List(Pill::Changes, _) => Action::Is(Label::Undo),
    }
}

// --- the workbench -------------------------------------------------------------------------------------------

/// What one picture of the walk shows.
struct Walk<'a> {
    at: Bench,
    play: PlayState,
    elapsed: u64,
    summary: &'a [&'a str],
    /// The first summary line shown (the scroll's step).
    skip: usize,
    /// A memo with a summary only: no pills, the middle starts higher.
    pills: bool,
}

impl<'a> Walk<'a> {
    fn on(at: impl Into<Bench>) -> Walk<'a> {
        Walk {
            at: at.into(),
            play: PlayState::Stopped,
            elapsed: 0,
            summary: &SUMMARY,
            skip: 0,
            pills: true,
        }
    }

    fn scene(&self) -> Fallible<Scene> {
        let tasks = tasks()?;
        let events = events()?;
        let changes = changes()?;
        let pills = if self.pills {
            vec![
                (Pill::Tasks, tasks.len() as u32),
                (Pill::Events, events.len() as u32),
                (Pill::Changes, changes.len() as u32),
            ]
        } else {
            Vec::new()
        };
        let action = action_of(self.at, &tasks);
        let panel = match self.at.pill() {
            None => Panel::Summary(self.summary.iter().map(|b| b.to_string()).collect()),
            Some(Pill::Tasks) => Panel::Tasks(tasks),
            Some(Pill::Events) => Panel::Events(events),
            Some(Pill::Changes) => Panel::Changes(changes),
        };
        let view = WorkbenchView {
            subject: subject()?,
            title: "Sprint review prep, dentist".to_string(),
            length_secs: LENGTH,
            play: self.play,
            elapsed_secs: self.elapsed,
            pills,
            panel,
            scroll: self.skip,
            action,
            bench: self.at,
            chord: Some(Label::Text),
            chrome: chrome(),
        };
        Ok(workbench(&view, &EN))
    }
}

// --- the memos with no result ----------------------------------------------------------------------------------

/// A memo with no result: transcribed and not organised, or set aside; `cursor` counts
/// `PLAY`, `RETRY` (only while set aside) and `DELETE`.
fn bare(cursor: usize, preview: Preview, play: PlayState, elapsed: u64) -> Fallible<Scene> {
    let view = MemoDetailView {
        subject: subject()?,
        title: "Memo 048".to_string(),
        length_secs: LENGTH,
        play,
        elapsed_secs: elapsed,
        cursor,
        preview,
        battery: battery(),
        web: None,
        rail: Rail::Expanded,
        glyph: Glyph::ABSENT,
        chord: Some(Label::Text),
    };
    Ok(memo_detail(&view, &EN))
}

fn aside(cursor: usize) -> Fallible<Scene> {
    let state = MemoState::SetAside(Reason::Transient(Class::Net(NetKind::Timeout)));
    bare(cursor, Preview::State(state), PlayState::Stopped, 0)
}

fn on(at: impl Into<Bench>) -> Walk<'static> {
    Walk::on(at)
}

fn walk_playing(at: impl Into<Bench>, elapsed: u64) -> Walk<'static> {
    Walk {
        play: PlayState::Playing,
        elapsed,
        ..on(at)
    }
}

fn walk_long(at: impl Into<Bench>, skip: usize) -> Walk<'static> {
    Walk {
        summary: &LONG,
        skip,
        ..on(at)
    }
}

// --- the sheet -------------------------------------------------------------------------------------------------

pub(crate) fn fixtures() -> Fallible<Vec<Fixture>> {
    let mut sheets: Vec<(String, Scene, Theme)> = Vec::new();
    let mut add = |name: &str, scene: Scene, theme: Theme| {
        sheets.push((format!("walk_{name}"), scene, theme));
    };
    // the main walk: the summary on PLAY and on DELETE, a pill with its list below (B long enters it)
    add("play", on(Stop::Play).scene()?, Theme::NORMAL);
    add("play_inverted", on(Stop::Play).scene()?, Theme::INVERTED);
    for (name, pill) in [
        ("tasks", Pill::Tasks),
        ("events", Pill::Events),
        ("edits", Pill::Changes),
    ] {
        let scene = on(Stop::Pill(pill)).scene()?;
        add(&format!("pill_{name}"), scene, Theme::NORMAL);
    }
    add("delete", on(Stop::Delete).scene()?, Theme::NORMAL);
    add(
        "delete_inverted",
        on(Stop::Delete).scene()?,
        Theme::INVERTED,
    );
    // a pill's list entered: the cursor on an item, B long acts on it
    for (name, stop) in [
        ("task", Bench::List(Pill::Tasks, 1)),
        ("task_done", Bench::List(Pill::Tasks, 2)),
        ("event", Bench::List(Pill::Events, 0)),
        ("edit", Bench::List(Pill::Changes, 0)),
    ] {
        add(&format!("list_{name}"), on(stop).scene()?, Theme::NORMAL);
    }
    // the scroll: the first step (before the rest), one in the middle, the last (before the top again)
    add(
        "scroll_first",
        walk_long(Stop::Play, 0).scene()?,
        Theme::NORMAL,
    );
    add(
        "scroll_mid",
        walk_long(Stop::Play, 3).scene()?,
        Theme::NORMAL,
    );
    add(
        "scroll_last",
        walk_long(Stop::Play, 99).scene()?,
        Theme::NORMAL,
    );
    add(
        "scroll_last_inverted",
        walk_long(Stop::Play, 99).scene()?,
        Theme::INVERTED,
    );
    add(
        "scroll_delete",
        walk_long(Stop::Delete, 3).scene()?,
        Theme::NORMAL,
    );
    let flat = |skip| Walk {
        pills: false,
        ..walk_long(Stop::Play, skip)
    };
    add("scroll_nopills_first", flat(0).scene()?, Theme::NORMAL);
    add("scroll_nopills_last", flat(99).scene()?, Theme::NORMAL);
    // the strip: stopped, playing at 30 % (3 segments), paused at 60 %, at the end, and with the cursor elsewhere
    add("strip_stopped", on(Stop::Play).scene()?, Theme::NORMAL);
    add(
        "strip_playing_30",
        walk_playing(Stop::Play, 56).scene()?,
        Theme::NORMAL,
    );
    add(
        "strip_playing_30_inverted",
        walk_playing(Stop::Play, 56).scene()?,
        Theme::INVERTED,
    );
    let paused = Walk {
        play: PlayState::Paused,
        elapsed: 111,
        ..on(Stop::Play)
    };
    add("strip_paused_60", paused.scene()?, Theme::NORMAL);
    // the end of the playback: stopped, every segment solid
    let ended = Walk {
        play: PlayState::Stopped,
        elapsed: LENGTH,
        ..on(Stop::Play)
    };
    add("strip_end", ended.scene()?, Theme::NORMAL);
    add(
        "strip_playing_30_off",
        walk_playing(Stop::Pill(Pill::Tasks), 56).scene()?,
        Theme::NORMAL,
    );
    // the memos with no result: PLAY and DELETE (a set-aside one with RETRY between, the cursor back on PLAY after it)
    let text = || Preview::Text(Excerpt::new(TRANSCRIPT));
    add(
        "bare_play",
        bare(0, text(), PlayState::Stopped, 0)?,
        Theme::NORMAL,
    );
    add(
        "bare_delete",
        bare(1, text(), PlayState::Stopped, 0)?,
        Theme::NORMAL,
    );
    add("aside_play", aside(0)?, Theme::NORMAL);
    add("aside_retry", aside(1)?, Theme::NORMAL);
    add("aside_delete", aside(2)?, Theme::NORMAL);
    let queued = bare(0, Preview::State(MemoState::Queued), PlayState::Stopped, 0)?;
    add("aside_queued", queued, Theme::NORMAL);
    Ok(sheets
        .into_iter()
        .map(|(name, scene, theme)| Fixture::themed(&name, scene, theme))
        .collect())
}
