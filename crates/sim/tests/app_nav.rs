// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! The navigation of the organising screens end to end in virtual time: the workbench's cursor and
//! what B long does on each stop, Questions and a question with its dialog, the Menu's `05
//! Clarify`, and (with the sample screens still in the build) Tasks, a project's tasks and the
//! Calendar. The tests read the screen, the path, the labels, the toasts and the agenda in memory;
//! the workbench's view is read at every stop.

mod common;

use common::org::{
    agenda_of, event_op, memo_op, org_device, project_op, seed, sub_project_op, task_in_op,
    task_named, task_op, MONDAY,
};
use common::{bench_at, chord_short, long, recording_bytes, short, tasks_to_all, walk_to};
use nota_core::agenda::journal::{
    ChangeKindRow, ChangeRow, FieldsRow, ItemRow, Op, OriginRow, PendingRow, QuestionRow,
};
use nota_core::agenda::model::QuestionId;
use nota_core::app::{Effect, Screen};
use nota_core::nav::Action;
use nota_core::nav::{DialogKind, Label};
use nota_core::params::P_TOAST;
use nota_core::view::{Bench, MenuEntry, Panel, Pill, Stop, ToastKind, ViewModel};
use nota_core::Button;
use nota_sim::{card_with, ms, World};
use nota_storage::MemVfs;

const WATER: &str = "Water plants";

fn q1() -> QuestionId {
    QuestionId::new(1).unwrap()
}

/// Memo 2 made two tasks (5, 6) and one event (4) and left one question about the two tasks.
fn organised_memo_with_a_question() -> Op {
    let Op::Commit {
        mut memo,
        mut outcome,
    } = memo_op(
        2,
        &[(5, "Call the dentist"), (6, "Pay the dentist")],
        &[(4, "Visit")],
    )
    else {
        unreachable!("memo_op makes a commit")
    };
    memo.title = "Dentist".to_owned();
    memo.summary = vec!["Two dentist jobs".to_owned()];
    outcome.questions.push(QuestionRow {
        id: 1,
        memo: 2,
        text: "Which dentist task?".to_owned(),
        pending: PendingRow::Change {
            kind: ChangeKindRow::Done,
            phrase: "the dentist task".to_owned(),
            new_date: None,
            new_clock: None,
            origin: OriginRow::Unknown,
        },
        candidates: vec![ItemRow::Task(5), ItemRow::Task(6)],
        answer: None,
        asked: 300,
        moment: None,
    });
    Op::Commit { memo, outcome }
}

/// Memo 3 marked task 9 done, and it can be undone.
fn memo_with_a_change() -> Vec<Op> {
    let Op::Commit {
        mut memo,
        mut outcome,
    } = memo_op(3, &[], &[])
    else {
        unreachable!("memo_op makes a commit")
    };
    memo.changes = vec![1];
    outcome.changes.push(ChangeRow {
        id: 1,
        memo: 3,
        kind: ChangeKindRow::Done,
        item: ItemRow::Task(9),
        title: WATER.to_owned(),
        phrase: "water the plants".to_owned(),
        before: FieldsRow::Done {
            done: false,
            done_at: None,
        },
        after: FieldsRow::Done {
            done: true,
            done_at: Some(1_759_000_100),
        },
        at: 1_759_000_100,
        stamp: 1_759_000_100,
        undone: false,
        more: Vec::new(),
    });
    vec![task_op(9, WATER, None), Op::Commit { memo, outcome }]
}

/// Task 9 was edited after the change: an undo meets `Changed since`.
fn edited_since() -> Op {
    let Op::TaskSet { mut task } = task_op(9, WATER, None) else {
        unreachable!("task_op makes a task")
    };
    task.done = true;
    task.done_at = Some(1_759_000_100);
    task.changed = 1_759_000_200;
    Op::TaskSet { task }
}

/// Monday 2025-10-06 09:00: tasks 1 to 4 (overdue, today, later, no date), the lunch today, a
/// dentist on Wednesday and a trip on Monday the 13th, a second project, memo 2 with its question
/// and memo 3 with its change.
fn ops() -> Vec<Op> {
    let mut ops = vec![
        task_op(1, "Overdue", Some(("2025-10-01", None))),
        task_op(2, "Today", Some(("2025-10-06", None))),
        task_op(3, "Later", Some(("2025-10-20", None))),
        task_op(4, "No date", None),
        event_op(1, "Lunch", "2025-10-06", "12:00", 30),
        event_op(2, "Dentist", "2025-10-08", "10:00", 30),
        event_op(3, "Trip", "2025-10-13", "09:00", 30),
        project_op(2, "Home"),
        organised_memo_with_a_question(),
    ];
    ops.extend(memo_with_a_change());
    ops
}

fn device(ops: Vec<Op>) -> World {
    let mut card: MemVfs = card_with(&[1, 2, 3].map(|n| (n, recording_bytes(30))));
    seed(&mut card, ops);
    org_device(card, MONDAY, true, false)
}

fn view_of(world: &World) -> ViewModel {
    match world.app.view() {
        ViewModel::Toast { under, .. } => *under,
        other => other,
    }
}

fn screens(world: &World) -> Vec<Screen> {
    world
        .app
        .path()
        .places()
        .iter()
        .map(|p| p.screen.clone())
        .collect()
}

fn cursor(world: &World) -> usize {
    world.app.path().current().cursor
}

fn b_long_label(world: &World) -> Option<Label> {
    world.app.labels().b[1]
}

/// The toast ends by itself; a press that came earlier would only dismiss it.
fn toast_over(world: &mut World) {
    world.run_for(ms(P_TOAST.get() + 500));
    assert_eq!(world.app.toast(), None);
}

/// Home → the Menu → the row of `entry`, opened, and the agenda has time to load.
fn open_from_menu(world: &mut World, entry: MenuEntry) {
    long(world, Button::B);
    for _ in 0..8 {
        let ViewModel::Menu(menu) = view_of(world) else {
            panic!("the Menu is on show");
        };
        if menu.rows[menu.cursor].entry == entry {
            break;
        }
        short(world, Button::B);
    }
    long(world, Button::B);
    world.run_for(ms(1_000));
}

/// The detail of memo `n` (the list is newest first: 3, 2, 1), stopped, the workbench's cursor on
/// `PLAY`.
fn open_memo(world: &mut World, n: u32) {
    open_from_menu(world, MenuEntry::Memos);
    let at = 3 - n;
    for _ in 0..at {
        short(world, Button::B);
    }
    long(world, Button::B);
    assert_eq!(world.app.screen(), Screen::MemoDetail);
}

fn places(world: &World) -> Vec<Bench> {
    world.app.bench_places()
}

// --- the Menu and the Questions list ------------------------------------------------------------

#[test]
fn the_menu_has_a_clarify_row_that_opens_the_list_with_its_empty_words() {
    let mut world = device(vec![]);
    open_from_menu(&mut world, MenuEntry::Questions);
    assert_eq!(world.app.screen(), Screen::Questions);
    assert_eq!(
        world.app.labels().a,
        [None, Some(Label::Back)],
        "Nothing to clarify"
    );
    assert_eq!(world.app.labels().b, [None, None]);
    long(&mut world, Button::A);
    assert_eq!(world.app.screen(), Screen::Menu);
}

#[test]
fn a_question_is_opened_from_the_list_and_back_returns_to_it() {
    let mut world = device(ops());
    open_from_menu(&mut world, MenuEntry::Questions);
    assert_eq!(world.app.screen(), Screen::Questions);
    assert_eq!(b_long_label(&world), Some(Label::Open));
    long(&mut world, Button::B);
    assert_eq!(world.app.screen(), Screen::Question(q1()));
    assert_eq!(
        screens(&world),
        [
            Screen::Home,
            Screen::Menu,
            Screen::Questions,
            Screen::Question(q1())
        ]
    );
    // two candidates: no `YES`; `ANSWER` first (its label is REC), then `DROP`
    assert_eq!(b_long_label(&world), Some(Label::Rec));
    short(&mut world, Button::B);
    assert_eq!(b_long_label(&world), Some(Label::Drop));
    short(&mut world, Button::B);
    assert_eq!(cursor(&world), 0, "the items wrap");
    long(&mut world, Button::A);
    assert_eq!(world.app.screen(), Screen::Questions);
}

#[test]
fn answer_starts_the_answer_recording_from_the_question() {
    let mut world = device(ops());
    open_from_menu(&mut world, MenuEntry::Questions);
    long(&mut world, Button::B);
    assert_eq!(world.app.screen(), Screen::Question(q1()));
    long(&mut world, Button::B);
    assert!(
        matches!(world.app.screen(), Screen::RecStarting | Screen::Recording),
        "{:?}",
        world.app.screen()
    );
    // stopped, the device returns to the question it came from
    world.run_for(ms(3_000));
    long(&mut world, Button::A);
    world.run_for(ms(2_000));
    assert_eq!(world.app.screen(), Screen::Question(q1()));
}

#[test]
fn drop_asks_first_no_keeps_the_question_yes_drops_it_with_a_toast() {
    let mut world = device(ops());
    open_from_menu(&mut world, MenuEntry::Questions);
    long(&mut world, Button::B);
    short(&mut world, Button::B);
    long(&mut world, Button::B);
    let Screen::Dialog { kind, under } = world.app.screen() else {
        panic!("the dialog is on show: {:?}", world.app.screen());
    };
    assert_eq!(kind, DialogKind::DropQuestion);
    assert_eq!(under.screen, Screen::Question(q1()));
    assert_eq!(world.app.labels().a, [Some(Label::Yes), Some(Label::No)]);

    // NO
    short(&mut world, Button::B);
    assert_eq!(world.app.screen(), Screen::Question(q1()));
    assert!(agenda_of(&world).question(q1()).is_some());

    // YES
    long(&mut world, Button::B);
    short(&mut world, Button::A);
    assert_eq!(
        world.app.screen(),
        Screen::Questions,
        "the list it came from"
    );
    assert!(common::toast_frames(&world).contains(&ToastKind::Dropped));
    world.run_for(ms(1_000));
    assert!(agenda_of(&world).question(q1()).is_none());
    assert_eq!(
        world.app.labels().a,
        [None, Some(Label::Back)],
        "Nothing to clarify"
    );
}

// --- the refresh --------------------------------------------------------------------------------

/// What one press cost the panel: the frames drawn and the changes they asked for.
fn cost(
    world: &mut World,
    press: impl FnOnce(&mut World),
) -> (usize, Vec<nota_core::refresh::Change>) {
    let (frames, changes) = (world.frames.len(), world.changes.len());
    press(world);
    (
        world.frames.len() - frames,
        world.changes.items()[changes..].to_vec(),
    )
}

/// `refresh::plan` is untouched and these screens add nothing to it: each press of the Menu's `05
/// Clarify`, the question and its drop dialog is one frame that asks for no full refresh, so the
/// planner draws it as one partial; a drop that ends the question draws the list and its toast, two
/// partials.
#[test]
fn the_menu_the_question_and_its_dialog_cost_one_partial_refresh_per_change() {
    use nota_core::ports::RefreshMode;
    use nota_core::refresh::{plan, Change, RefreshState, Tone};

    let mut world = device(ops());
    long(&mut world, Button::B);
    let mut presses: Vec<(&str, usize, Vec<Change>)> = Vec::new();
    let mut press = |world: &mut World, what, f: &dyn Fn(&mut World)| {
        let (frames, changes) = cost(world, |w| f(w));
        presses.push((what, frames, changes));
    };
    press(&mut world, "the Menu's cursor", &|w| short(w, Button::B));
    while !matches!(view_of(&world), ViewModel::Menu(ref m) if m.rows[m.cursor].entry == MenuEntry::Questions)
    {
        short(&mut world, Button::B);
    }
    press(&mut world, "open Questions", &|w| long(w, Button::B));
    world.run_for(ms(1_000));
    press(&mut world, "open a question", &|w| long(w, Button::B));
    press(&mut world, "the question's cursor", &|w| {
        short(w, Button::B)
    });
    press(&mut world, "open the drop dialog", &|w| long(w, Button::B));
    press(&mut world, "NO", &|w| short(w, Button::B));
    long(&mut world, Button::B);
    press(&mut world, "YES", &|w| short(w, Button::A));

    let mut shown = RefreshState::new();
    shown.shown(RefreshMode::Full, Tone::Light);
    for (what, frames, changes) in presses {
        let expected = if what == "YES" { 2 } else { 1 };
        assert_eq!(frames, expected, "{what}: frames");
        assert_eq!(changes.len(), expected, "{what}: one change per frame");
        for change in changes {
            assert_eq!(change, Change::NONE, "{what}: no full refresh asked");
            assert_eq!(
                plan(&shown, Tone::Light, change, 8),
                RefreshMode::Partial,
                "{what}"
            );
        }
    }
}

// --- the workbench --------------------------------------------------------------------------------

/// The shorts walk `PLAY`, each pill and `DELETE` and wrap, B long on a pill enters its list, B long
/// on a task toggles it, A long returns to the pill, a second A long leaves the memo; the list's
/// items are a ring of their own.
#[test]
fn the_main_walk_goes_play_each_pill_delete_and_a_pill_opens_its_list() {
    let mut world = device(ops());
    open_memo(&mut world, 2);
    let main = |stop| Bench::Main(stop);
    let ring = [
        main(Stop::Play),
        main(Stop::Pill(Pill::Tasks)),
        main(Stop::Pill(Pill::Events)),
        main(Stop::Pill(Pill::Changes)),
        main(Stop::Delete),
    ];
    // B long on each stop says what it does: PLAY, OPEN on a pill (it enters the list), DEL
    let labels = [
        Some(Label::Play),
        Some(Label::Open),
        Some(Label::Open),
        Some(Label::Open),
        Some(Label::Del),
    ];
    for (stop, label) in ring.into_iter().zip(labels) {
        assert_eq!(bench_at(&world), stop);
        assert_eq!(b_long_label(&world), label, "{stop:?}");
        short(&mut world, Button::B);
    }
    assert_eq!(
        bench_at(&world),
        ring[0],
        "B short wraps from DELETE to PLAY"
    );
    short(&mut world, Button::A);
    assert_eq!(bench_at(&world), ring[4], "A short wraps up");
    short(&mut world, Button::A);
    short(&mut world, Button::A);
    short(&mut world, Button::A);
    short(&mut world, Button::A);
    short(&mut world, Button::B);
    assert_eq!(bench_at(&world), ring[1], "the pill TASKS");
    // B long enters the list on its first task; the shorts walk the two tasks around
    long(&mut world, Button::B);
    assert_eq!(bench_at(&world), Bench::List(Pill::Tasks, 0));
    assert_eq!(b_long_label(&world), Some(Label::Done));
    short(&mut world, Button::B);
    assert_eq!(bench_at(&world), Bench::List(Pill::Tasks, 1));
    short(&mut world, Button::B);
    assert_eq!(
        bench_at(&world),
        Bench::List(Pill::Tasks, 0),
        "the list wraps"
    );
    short(&mut world, Button::A);
    assert_eq!(
        bench_at(&world),
        Bench::List(Pill::Tasks, 1),
        "and wraps up"
    );
    // B long toggles the task
    short(&mut world, Button::A);
    assert!(!task_named(&world, "Call the dentist").unwrap().done);
    long(&mut world, Button::B);
    toast_over(&mut world);
    assert!(task_named(&world, "Call the dentist").unwrap().done);
    // A long goes back to the pill, a second leaves the memo
    long(&mut world, Button::A);
    assert_eq!(world.app.screen(), Screen::MemoDetail);
    assert_eq!(bench_at(&world), ring[1], "back on TASKS");
    long(&mut world, Button::A);
    assert_eq!(world.app.screen(), Screen::Memos);
}

/// The rail names the walk: `OPEN` on a pill and the item's own word in its list, and the header
/// stays `BACK` in the list.
#[test]
fn the_rail_says_open_on_a_pill_and_the_header_stays_back_in_its_list() {
    let mut world = device(ops());
    open_memo(&mut world, 2);
    short(&mut world, Button::B);
    assert_eq!(world.app.labels().a[1], Some(Label::Back));
    assert_eq!(b_long_label(&world), Some(Label::Open));
    let asked = |world: &World| {
        let others = world.asked();
        others
            .iter()
            .filter(|e| !matches!(e, Effect::Render))
            .count()
    };
    let before = asked(&world);
    long(&mut world, Button::B);
    assert!(matches!(bench_at(&world), Bench::List(Pill::Tasks, 0)));
    assert_eq!(world.app.screen(), Screen::MemoDetail);
    assert_eq!(asked(&world), before, "nothing was asked of anyone");
    assert_eq!(world.app.labels().a[1], Some(Label::Back));
    // the pill stays the cursor's pill and its list is the middle
    let ViewModel::Workbench(view) = view_of(&world) else {
        panic!("the workbench");
    };
    assert_eq!(view.bench.pill(), Some(Pill::Tasks));
    assert!(matches!(view.panel, Panel::Tasks(_)));
}

#[test]
fn b_long_on_a_task_of_the_workbench_toggles_it_at_once_with_a_toast() {
    let mut world = device(ops());
    open_memo(&mut world, 2);
    walk_to(&mut world, Bench::List(nota_core::view::Pill::Tasks, 0));
    assert_eq!(b_long_label(&world), Some(Label::Done));
    long(&mut world, Button::B);
    assert!(common::toast_frames(&world).contains(&ToastKind::Done));
    toast_over(&mut world);
    assert!(task_named(&world, "Call the dentist").unwrap().done);
    assert_eq!(
        b_long_label(&world),
        Some(Label::Open),
        "a done task says OPEN"
    );
    long(&mut world, Button::B);
    assert!(common::toast_frames(&world).contains(&ToastKind::Reopened));
    toast_over(&mut world);
    assert!(!task_named(&world, "Call the dentist").unwrap().done);
}

#[test]
fn an_event_of_the_workbench_opens_its_detail_whose_memo_item_returns_to_the_workbench() {
    let mut world = device(ops());
    open_memo(&mut world, 2);
    walk_to(&mut world, Bench::List(nota_core::view::Pill::Events, 0));
    let before = screens(&world);
    let at = cursor(&world);
    long(&mut world, Button::B);
    let event = agenda_of(&world)
        .events()
        .find(|e| agenda_of(&world).text(e.title) == "Visit")
        .unwrap()
        .id;
    assert_eq!(world.app.screen(), Screen::Event(event));
    assert_eq!(screens(&world).len(), before.len() + 1);
    // `MEMO`: the event has a source memo; its workbench is the one below
    assert_eq!(b_long_label(&world), Some(Label::Open));
    long(&mut world, Button::B);
    assert_eq!(world.app.screen(), Screen::MemoDetail);
    assert_eq!(screens(&world), before);
    assert_eq!(cursor(&world), at, "the cursor where it was left");
    assert_eq!(places(&world).len(), 9);
}

#[test]
fn a_question_plays_its_answer_and_back_gives_the_workbench_its_playback_again() {
    let mut all = ops();
    for op in &mut all {
        if let Op::Commit { outcome, .. } = op {
            for question in &mut outcome.questions {
                question.answer = Some(1);
            }
        }
    }
    let mut world = device(all);
    // recording 1 is an answer now: the list holds 3 and 2
    open_from_menu(&mut world, MenuEntry::Memos);
    short(&mut world, Button::B);
    long(&mut world, Button::B);
    assert_eq!(world.app.screen(), Screen::MemoDetail);
    walk_to(&mut world, Bench::List(nota_core::view::Pill::Changes, 0));
    let at = cursor(&world);
    long(&mut world, Button::B);
    assert_eq!(world.app.screen(), Screen::Question(q1()));
    assert_eq!(b_long_label(&world), Some(Label::Play), "an answer waits");
    long(&mut world, Button::B);
    assert_eq!(
        world.app.screen(),
        Screen::Question(q1()),
        "the question stays on show"
    );
    assert_eq!(b_long_label(&world), Some(Label::Pause), "it plays");
    // it plays: the device does not fall asleep under it
    assert_eq!(world.sleeps.len(), 0);
    long(&mut world, Button::A);
    assert_eq!(world.app.screen(), Screen::MemoDetail);
    assert_eq!(cursor(&world), at);
    assert_eq!(places(&world).len(), 9, "the workbench has its memo again");
}

#[test]
fn a_change_that_waits_as_a_question_opens_the_question_and_back_returns() {
    let mut world = device(ops());
    open_memo(&mut world, 2);
    walk_to(&mut world, Bench::List(nota_core::view::Pill::Changes, 0));
    assert_eq!(b_long_label(&world), Some(Label::Open));
    long(&mut world, Button::B);
    assert_eq!(world.app.screen(), Screen::Question(q1()));
    long(&mut world, Button::A);
    assert_eq!(world.app.screen(), Screen::MemoDetail);
}

#[test]
fn a_change_offers_undo_which_reopens_the_item_with_a_toast() {
    let mut world = device(ops());
    open_memo(&mut world, 3);
    assert!(task_named(&world, WATER).unwrap().done);
    walk_to(&mut world, Bench::List(nota_core::view::Pill::Changes, 0));
    assert_eq!(b_long_label(&world), Some(Label::Undo));
    long(&mut world, Button::B);
    assert!(common::toast_frames(&world).contains(&ToastKind::Undone));
    toast_over(&mut world);
    assert!(!task_named(&world, WATER).unwrap().done);
    assert_eq!(
        b_long_label(&world),
        None,
        "an undone change offers no second undo"
    );
}

#[test]
fn an_item_edited_since_asks_undo_anyway_and_no_leaves_it() {
    let mut world = device({
        let mut all = ops();
        all.push(edited_since());
        all
    });
    open_memo(&mut world, 3);
    walk_to(&mut world, Bench::List(nota_core::view::Pill::Changes, 0));
    long(&mut world, Button::B);
    let Screen::Dialog { kind, under } = world.app.screen() else {
        panic!("the dialog is on show: {:?}", world.app.screen());
    };
    assert_eq!(kind, DialogKind::UndoAnyway);
    assert_eq!(under.screen, Screen::MemoDetail);
    // NO: nothing changed
    short(&mut world, Button::B);
    assert_eq!(world.app.screen(), Screen::MemoDetail);
    assert!(task_named(&world, WATER).unwrap().done);
    // YES
    long(&mut world, Button::B);
    short(&mut world, Button::A);
    assert_eq!(world.app.screen(), Screen::MemoDetail);
    assert!(common::toast_frames(&world).contains(&ToastKind::Undone));
    toast_over(&mut world);
    assert!(!task_named(&world, WATER).unwrap().done);
}

/// The workbench on show at every place of an organised memo: its place is the cursor's, its panel
/// is the pill's list on the pill and in it and the summary elsewhere, and what B long says in its
/// `action` is what the navigation labels.
#[test]
fn an_organised_memo_is_shown_as_the_workbench_with_its_place_panel_and_action() {
    let mut world = device(ops());
    open_memo(&mut world, 2);
    for at in places(&world) {
        walk_to(&mut world, at);
        let ViewModel::Workbench(view) = view_of(&world) else {
            panic!("the workbench is on show at {at:?}");
        };
        assert_eq!(view.bench, at);
        assert_eq!(view.subject.id.number(), 2);
        let usual = if view.bench == Bench::Main(Stop::Delete) {
            Label::Del
        } else {
            Label::Play
        };
        let label = match view.action {
            Action::Usual => Some(usual),
            Action::Is(label) => Some(label),
            Action::Nothing => None,
        };
        assert_eq!(label, b_long_label(&world), "the label of {at:?}");
        match at.pill() {
            None => assert!(matches!(view.panel, Panel::Summary(_))),
            Some(Pill::Tasks) => assert!(matches!(view.panel, Panel::Tasks(_))),
            Some(Pill::Events) => assert!(matches!(view.panel, Panel::Events(_))),
            Some(Pill::Changes) => assert!(matches!(view.panel, Panel::Changes(_))),
        }
    }
}

/// The dialog of a delete is drawn over the workbench, not over Home.
#[test]
fn the_delete_dialog_of_an_organised_memo_stands_over_its_workbench() {
    let mut world = device(ops());
    open_memo(&mut world, 2);
    walk_to(&mut world, Bench::Main(Stop::Delete));
    long(&mut world, Button::B);
    let ViewModel::Dialog(dialog) = view_of(&world) else {
        panic!("the dialog is on show: {:?}", world.app.screen());
    };
    let ViewModel::Workbench(under) = *dialog.under else {
        panic!("the workbench is below the dialog");
    };
    assert_eq!(under.bench, Bench::Main(Stop::Delete));
}

#[test]
fn a_memo_without_a_result_is_shown_as_the_plain_detail() {
    let mut world = device(ops());
    open_memo(&mut world, 1);
    assert!(matches!(view_of(&world), ViewModel::MemoDetail(_)));
}

#[test]
fn a_memo_without_a_result_keeps_the_plain_detail_play_and_delete() {
    let mut world = device(ops());
    open_memo(&mut world, 1);
    assert_eq!(
        places(&world),
        [Bench::Main(Stop::Play), Bench::Main(Stop::Delete)]
    );
    assert_eq!(b_long_label(&world), Some(Label::Play));
    short(&mut world, Button::A);
    assert_eq!(b_long_label(&world), Some(Label::Del));
}

// --- Tasks, a project's tasks and Projects, as the agenda shows them -------------------

/// The rail's labels the drawer derives from the view are the ones the dispatch answers: the
/// picture cannot disagree with the gesture.
mod task_and_project_screens {
    use super::*;
    use nota_core::agenda::model::ProjectId;
    use nota_core::nav;
    use nota_core::view::{TaskGroup, TasksFilter, TasksScope};

    pub(super) fn drawn_labels(world: &World) -> nota_core::nav::Labels {
        match view_of(world) {
            ViewModel::TaskList(view) => nav::labels(&Screen::Tasks, &view.label_state()),
            ViewModel::ProjectList(view) => nav::labels(&Screen::Projects, &view.label_state()),
            other => panic!("a list of the agenda is on show: {other:?}"),
        }
    }

    #[test]
    fn tasks_are_shown_in_their_groups_and_the_labels_follow_the_cursor_across_a_toggle() {
        let mut world = device(ops());
        open_from_menu(&mut world, MenuEntry::Tasks);
        tasks_to_all(&mut world);
        let ViewModel::TaskList(view) = view_of(&world) else {
            panic!("Tasks is on show: {:?}", view_of(&world));
        };
        assert_eq!(view.scope, TasksScope::View(TasksFilter::All));
        assert_eq!(view.window.total, 6);
        assert_eq!(view.window.cursor, Some(0));
        assert_eq!(view.rows[0].group, TaskGroup::Today);
        assert!(view.rows[0].starts_group);
        let last_open = &view.rows[view.window.total - 1];
        assert_eq!(
            last_open.group,
            TaskGroup::Overdue,
            "overdue is the last group"
        );
        for step in 0..=6 {
            assert_eq!(drawn_labels(&world), world.app.labels(), "cursor {step}");
            short(&mut world, Button::B);
        }
        // a done task: the cursor goes with it to the last row, which says OPEN
        long(&mut world, Button::B);
        toast_over(&mut world);
        let ViewModel::TaskList(view) = view_of(&world) else {
            panic!("Tasks is on show");
        };
        let last = view.window.total - 1;
        assert_eq!(view.window.cursor, Some(last));
        let done = &view.rows[last - view.window.first];
        assert!(done.done && done.group == TaskGroup::Done);
        assert_eq!(drawn_labels(&world), world.app.labels());
        assert_eq!(b_long_label(&world), Some(Label::Open));
    }

    fn tasks_on_show(world: &World) -> nota_core::view::TasksView {
        let ViewModel::TaskList(view) = view_of(world) else {
            panic!("Tasks is on show: {:?}", view_of(world));
        };
        view
    }

    /// Tasks opens on `TODAY`, the short chord walks the five views and the rail names the next
    /// one; the open count is in the header's view, which says what the rows are. `TODAY` lists
    /// today's task and the overdue one, `WEEK` no overdue one.
    #[test]
    fn the_short_chord_walks_today_week_late_inbox_all_and_the_rail_names_the_next() {
        let mut world = device(ops());
        open_from_menu(&mut world, MenuEntry::Tasks);
        let order = [
            (TasksFilter::Today, Label::Week, 2),
            (TasksFilter::Week, Label::Overdue, 1),
            (TasksFilter::Overdue, Label::Inbox, 1),
            (TasksFilter::Inbox, Label::All, 6),
            (TasksFilter::All, Label::Today, 6),
            (TasksFilter::Today, Label::Week, 2),
        ];
        for (filter, next, open) in order {
            let view = tasks_on_show(&world);
            assert_eq!(view.scope, TasksScope::View(filter));
            assert_eq!(view.open, open, "{filter:?}");
            assert_eq!(view.window.total, open as usize, "{filter:?}");
            assert_eq!(world.app.labels().chord, Some(next), "{filter:?}");
            assert_eq!(drawn_labels(&world), world.app.labels());
            assert_eq!(world.app.screen(), Screen::Tasks);
            let rows: Vec<_> = view
                .rows
                .iter()
                .map(|r| (r.title.as_str(), r.group))
                .collect();
            match filter {
                TasksFilter::Today => assert_eq!(
                    rows,
                    [("Today", TaskGroup::Today), ("Overdue", TaskGroup::Overdue)]
                ),
                TasksFilter::Week => assert_eq!(rows, [("Today", TaskGroup::Today)]),
                TasksFilter::Overdue => assert_eq!(rows, [("Overdue", TaskGroup::Overdue)]),
                _ => {}
            }
            chord_short(&mut world);
        }
    }

    #[test]
    fn a_new_view_starts_on_its_first_row_and_tasks_opens_on_today_again() {
        let mut world = device(ops());
        open_from_menu(&mut world, MenuEntry::Tasks);
        short(&mut world, Button::B);
        assert_eq!(cursor(&world), 1);
        chord_short(&mut world);
        assert_eq!(cursor(&world), 0, "the cursor goes to the first row");
        long(&mut world, Button::A);
        assert_eq!(world.app.screen(), Screen::Menu);
        long(&mut world, Button::B);
        world.run_for(ms(1_000));
        assert_eq!(world.app.screen(), Screen::Tasks);
        assert_eq!(
            tasks_on_show(&world).scope,
            TasksScope::View(TasksFilter::Today),
            "Today at every open"
        );
    }

    #[test]
    fn a_projects_tasks_have_no_views_and_their_short_chord_is_home() {
        let mut world = device(ops());
        open_from_menu(&mut world, MenuEntry::Projects);
        long(&mut world, Button::B);
        assert!(matches!(
            tasks_on_show(&world).scope,
            TasksScope::Project(_)
        ));
        assert_eq!(world.app.labels().chord, None);
        chord_short(&mut world);
        assert_eq!(world.app.screen(), Screen::Home);
    }

    #[test]
    fn projects_and_a_project_without_tasks_are_labelled_as_the_dispatch_answers() {
        let mut world = device(ops());
        open_from_menu(&mut world, MenuEntry::Projects);
        let ViewModel::ProjectList(view) = view_of(&world) else {
            panic!("Projects is on show: {:?}", view_of(&world));
        };
        assert_eq!(view.window.total, 2);
        assert_eq!(view.rows[0].id, ProjectId::INBOX);
        assert_eq!(drawn_labels(&world), world.app.labels());
        short(&mut world, Button::B);
        assert_eq!(drawn_labels(&world), world.app.labels());
        long(&mut world, Button::B);
        let ViewModel::TaskList(view) = view_of(&world) else {
            panic!("the project's tasks are on show: {:?}", view_of(&world));
        };
        assert_eq!(view.scope, TasksScope::Project("Home".to_owned()));
        assert!(view.rows.is_empty());
        assert_eq!(drawn_labels(&world), world.app.labels());
        assert_eq!(world.app.labels().a, [None, Some(Label::Back)]);
    }

    #[test]
    fn the_inbox_lists_every_task_under_its_name() {
        let mut world = device(ops());
        open_from_menu(&mut world, MenuEntry::Projects);
        long(&mut world, Button::B);
        let ViewModel::TaskList(view) = view_of(&world) else {
            panic!("the project's tasks are on show");
        };
        assert!(matches!(view.scope, TasksScope::Project(_)));
        assert!(view.window.total >= 6);
        assert_eq!(drawn_labels(&world), world.app.labels());
    }
}

mod sub_projects {
    use super::task_and_project_screens::drawn_labels;
    use super::*;
    use nota_core::agenda::model::ProjectId;
    use nota_core::view::TasksScope;

    fn tree() -> World {
        device(vec![
            project_op(2, "Work"),
            sub_project_op(3, "Alpha", 2),
            sub_project_op(4, "Beta", 2),
            project_op(5, "Home"),
            task_in_op(1, "Book the offsite", 2),
            task_in_op(2, "Write the script", 3),
            task_in_op(3, "Plan the sprint", 4),
            task_in_op(4, "Retro notes", 4),
            task_in_op(5, "Paint the door", 5),
            task_op(6, "In the inbox", None),
        ])
    }

    /// The Projects screen counts `Work` with its sub-projects' tasks and stands `Alpha` and `Beta`
    /// below it; opening `Work` lists its own task and then each sub-project's under its name;
    /// opening `Alpha` lists only its own.
    #[test]
    fn the_projects_screen_counts_a_parent_with_its_sub_projects_and_opens_them_in_order() {
        let mut world = tree();
        open_from_menu(&mut world, MenuEntry::Projects);
        let ViewModel::ProjectList(view) = view_of(&world) else {
            panic!("Projects is on show");
        };
        let rows: Vec<_> = view
            .rows
            .iter()
            .map(|r| (r.title.as_str(), r.child, r.total, r.open))
            .collect();
        assert_eq!(
            rows,
            [
                ("Inbox", false, 1, 1),
                ("Work", false, 4, 4),
                ("Alpha", true, 1, 1),
                ("Beta", true, 2, 2),
                ("Home", false, 1, 1),
            ]
        );
        assert_eq!(drawn_labels(&world), world.app.labels());
        short(&mut world, Button::B);
        long(&mut world, Button::B);
        let ViewModel::TaskList(view) = view_of(&world) else {
            panic!("Work's tasks are on show");
        };
        assert_eq!(view.scope, TasksScope::Project("Work".to_owned()));
        let rows: Vec<_> = view
            .rows
            .iter()
            .map(|r| (r.title.as_str(), r.under.as_deref()))
            .collect();
        assert_eq!(
            rows,
            [
                ("Book the offsite", None),
                ("Write the script", Some("Alpha")),
                ("Plan the sprint", Some("Beta")),
                ("Retro notes", Some("Beta")),
            ]
        );
        assert_eq!(drawn_labels(&world), world.app.labels());
        long(&mut world, Button::A);
        assert_eq!(world.app.screen(), Screen::Projects);
        short(&mut world, Button::B);
        long(&mut world, Button::B);
        assert_eq!(
            world.app.screen(),
            Screen::ProjectTasks(ProjectId::new(3).unwrap()),
            "the cursor on Alpha opens Alpha"
        );
        let ViewModel::TaskList(view) = view_of(&world) else {
            panic!("Alpha's tasks are on show");
        };
        assert_eq!(view.scope, TasksScope::Project("Alpha".to_owned()));
        assert_eq!(view.rows.len(), 1);
        assert_eq!(view.rows[0].under, None);
    }
}

mod question_screens {
    use super::*;
    use nota_core::nav;
    use nota_core::view::{AnswerState, PendingView, QuestionItem};

    fn question_labels(world: &World) -> nota_core::nav::Labels {
        match view_of(world) {
            ViewModel::QuestionList(view) => nav::labels(&Screen::Questions, &view.label_state()),
            ViewModel::Question(view) => {
                nav::labels(&Screen::Question(view.id), &view.label_state())
            }
            other => panic!("Questions or a question is on show: {other:?}"),
        }
    }

    #[test]
    fn the_list_is_drawn_from_the_agenda_and_labelled_as_the_dispatch_answers() {
        let mut world = device(ops());
        open_from_menu(&mut world, MenuEntry::Questions);
        let ViewModel::QuestionList(view) = view_of(&world) else {
            panic!("Questions is on show: {:?}", view_of(&world));
        };
        assert_eq!(view.window.total, 1);
        assert_eq!(view.window.cursor, Some(0));
        assert_eq!(view.rows[0].id, q1());
        assert_eq!(question_labels(&world), world.app.labels());
        assert_eq!(b_long_label(&world), Some(Label::Open));
    }

    #[test]
    fn an_empty_list_is_drawn_and_labelled_with_back_alone() {
        let mut world = device(vec![]);
        open_from_menu(&mut world, MenuEntry::Questions);
        let ViewModel::QuestionList(view) = view_of(&world) else {
            panic!("Questions is on show: {:?}", view_of(&world));
        };
        assert!(view.rows.is_empty());
        assert_eq!(question_labels(&world), world.app.labels());
        assert_eq!(world.app.labels().a, [None, Some(Label::Back)]);
    }

    #[test]
    fn a_question_is_drawn_with_its_items_and_b_long_follows_the_cursor() {
        let mut world = device(ops());
        open_from_menu(&mut world, MenuEntry::Questions);
        long(&mut world, Button::B);
        let ViewModel::Question(view) = view_of(&world) else {
            panic!("the question is on show: {:?}", view_of(&world));
        };
        assert_eq!(view.id, q1());
        assert!(matches!(view.pending, PendingView::Change { .. }));
        assert_eq!(view.candidates.len(), 2);
        assert_eq!(view.items, [QuestionItem::Answer, QuestionItem::Drop]);
        for step in 0..=2 {
            assert_eq!(question_labels(&world), world.app.labels(), "item {step}");
            short(&mut world, Button::B);
        }
    }

    #[test]
    fn a_waiting_answer_says_play_then_pause_in_the_picture_as_in_the_gesture() {
        let mut all = ops();
        for op in &mut all {
            if let Op::Commit { outcome, .. } = op {
                for question in &mut outcome.questions {
                    question.answer = Some(1);
                }
            }
        }
        let mut world = device(all);
        open_from_menu(&mut world, MenuEntry::Questions);
        long(&mut world, Button::B);
        let ViewModel::Question(view) = view_of(&world) else {
            panic!("the question is on show");
        };
        assert_eq!(view.answer, AnswerState::Waiting);
        assert_eq!(view.items[0], QuestionItem::Play);
        assert!(!view.playing);
        assert_eq!(question_labels(&world), world.app.labels());
        assert_eq!(b_long_label(&world), Some(Label::Play));

        long(&mut world, Button::B);
        let ViewModel::Question(view) = view_of(&world) else {
            panic!("the question stays on show");
        };
        assert!(view.playing, "the answer plays");
        assert_eq!(question_labels(&world), world.app.labels());
        assert_eq!(b_long_label(&world), Some(Label::Pause));
    }

    #[test]
    fn the_drop_dialog_stands_over_the_question() {
        let mut world = device(ops());
        open_from_menu(&mut world, MenuEntry::Questions);
        long(&mut world, Button::B);
        short(&mut world, Button::B);
        long(&mut world, Button::B);
        let ViewModel::Dialog(dialog) = view_of(&world) else {
            panic!("the dialog is on show: {:?}", view_of(&world));
        };
        assert_eq!(dialog.kind, DialogKind::DropQuestion);
        assert!(
            matches!(*dialog.under, ViewModel::Question(_)),
            "{:?}",
            dialog.under
        );
        assert_eq!(dialog.subject.id.number(), 2, "the memo that asked");
        assert_eq!(dialog.item, None);
    }

    /// `Changed since. Undo anyway?` names the item that was changed since.
    #[test]
    fn the_undo_anyway_dialog_names_the_changed_item() {
        let mut world = device({
            let mut all = ops();
            all.push(edited_since());
            all
        });
        open_memo(&mut world, 3);
        walk_to(&mut world, Bench::List(nota_core::view::Pill::Changes, 0));
        long(&mut world, Button::B);
        let ViewModel::Dialog(dialog) = view_of(&world) else {
            panic!("the dialog is on show: {:?}", view_of(&world));
        };
        assert_eq!(dialog.kind, DialogKind::UndoAnyway);
        assert_eq!(dialog.subject.id.number(), 3);
        assert_eq!(dialog.item.as_deref(), Some(WATER));
    }
}

// --- the screens that walk the agenda ---------------------------------------------------------------

mod walking_the_agenda {
    use super::*;
    use nota_core::agenda::model::ProjectId;
    use nota_core::date::CivilDate;

    fn day(d: u8) -> CivilDate {
        CivilDate::new(2025, 10, d).unwrap()
    }

    /// The tasks screen lists tasks 1 to 4, 5 and 6 and no done one (task 9 was done too long ago).
    #[test]
    fn tasks_walk_across_the_groups_wrapping_and_b_long_toggles_the_task_under_the_cursor() {
        let mut world = device(ops());
        open_from_menu(&mut world, MenuEntry::Tasks);
        assert_eq!(world.app.screen(), Screen::Tasks);
        tasks_to_all(&mut world);
        let total = world.app.tasks_screen(None, 0).unwrap().window.total;
        assert_eq!(total, 6);
        for step in 1..=total {
            short(&mut world, Button::B);
            assert_eq!(cursor(&world), step % total);
        }
        short(&mut world, Button::A);
        assert_eq!(cursor(&world), total - 1, "A short wraps up");
        short(&mut world, Button::B);
        assert_eq!(cursor(&world), 0);
        assert_eq!(b_long_label(&world), Some(Label::Done));

        // task 2 is `TODAY`, the first row; done, it moves to `DONE`, last, and the cursor goes
        // with it
        long(&mut world, Button::B);
        assert!(common::toast_frames(&world).contains(&ToastKind::Done));
        toast_over(&mut world);
        assert!(task_named(&world, "Today").unwrap().done);
        assert_eq!(cursor(&world), total - 1);
        assert_eq!(
            b_long_label(&world),
            Some(Label::Open),
            "a done row says OPEN"
        );
        // reopened, it returns to its group and the cursor stays on it
        long(&mut world, Button::B);
        assert!(common::toast_frames(&world).contains(&ToastKind::Reopened));
        toast_over(&mut world);
        assert!(!task_named(&world, "Today").unwrap().done);
        assert_eq!(cursor(&world), 0);
    }

    #[test]
    fn projects_open_a_project_s_tasks_and_back_returns_to_projects() {
        let mut world = device(ops());
        open_from_menu(&mut world, MenuEntry::Projects);
        assert_eq!(world.app.screen(), Screen::Projects);
        assert_eq!(world.app.projects_screen(0).unwrap().window.total, 2);
        assert_eq!(b_long_label(&world), Some(Label::Open));
        short(&mut world, Button::B);
        short(&mut world, Button::A);
        assert_eq!(cursor(&world), 0, "Inbox first");
        long(&mut world, Button::B);
        assert_eq!(world.app.screen(), Screen::ProjectTasks(ProjectId::INBOX));
        // the Inbox holds every task the seeds made
        assert!(
            world
                .app
                .tasks_screen(Some(ProjectId::INBOX), 0)
                .unwrap()
                .window
                .total
                >= 6
        );
        assert_eq!(b_long_label(&world), Some(Label::Done));
        long(&mut world, Button::A);
        assert_eq!(world.app.screen(), Screen::Projects);
        // the project `Home` has no task: its screen is empty and only BACK is left
        short(&mut world, Button::B);
        long(&mut world, Button::B);
        assert_eq!(
            world.app.screen(),
            Screen::ProjectTasks(ProjectId::new(2).unwrap())
        );
        assert_eq!(world.app.labels().a, [None, Some(Label::Back)]);
    }

    #[test]
    fn the_calendar_opens_on_today_and_steps_over_the_days_with_events() {
        let mut world = device(ops());
        open_from_menu(&mut world, MenuEntry::Calendar);
        assert_eq!(world.app.screen(), Screen::Calendar);
        assert_eq!(world.app.calendar_day(), Some(day(6)));
        assert_eq!(cursor(&world), 0, "the next event today: the lunch");

        // past the last event: the next day with one, the cursor on its first
        short(&mut world, Button::B);
        assert_eq!(world.app.calendar_day(), Some(day(8)));
        short(&mut world, Button::B);
        assert_eq!(world.app.calendar_day(), Some(day(13)));
        short(&mut world, Button::B);
        assert_eq!(
            world.app.calendar_day(),
            Some(day(20)),
            "the Visit of memo 2"
        );
        short(&mut world, Button::B);
        assert_eq!(world.app.calendar_day(), Some(day(20)), "no wrapping");

        // before the first: the previous day with one, the cursor on its last
        short(&mut world, Button::A);
        assert_eq!(world.app.calendar_day(), Some(day(13)));

        // B long opens the event; BACK returns to the day that was left
        assert_eq!(b_long_label(&world), Some(Label::Open));
        long(&mut world, Button::B);
        let Screen::Event(_) = world.app.screen() else {
            panic!("the event detail: {:?}", world.app.screen());
        };
        assert_eq!(
            world.app.labels().a,
            [None, Some(Label::Back)],
            "a page event: no memo"
        );
        long(&mut world, Button::A);
        assert_eq!(world.app.screen(), Screen::Calendar);
        assert_eq!(world.app.calendar_day(), Some(day(13)));
    }

    #[test]
    fn an_event_made_by_a_memo_opens_that_memo_s_workbench_and_back_returns_to_the_event() {
        let mut world = device(ops());
        open_from_menu(&mut world, MenuEntry::Calendar);
        for _ in 0..3 {
            short(&mut world, Button::B);
        }
        assert_eq!(world.app.calendar_day(), Some(day(20)));
        long(&mut world, Button::B);
        let event = world.app.screen();
        assert!(matches!(event, Screen::Event(_)));
        assert_eq!(b_long_label(&world), Some(Label::Open), "MEMO");
        long(&mut world, Button::B);
        assert_eq!(world.app.screen(), Screen::MemoDetail);
        assert_eq!(places(&world).len(), 9, "memo 2's workbench");
        long(&mut world, Button::A);
        assert_eq!(world.app.screen(), event);
        long(&mut world, Button::A);
        assert_eq!(world.app.screen(), Screen::Calendar);
        assert_eq!(world.app.calendar_day(), Some(day(20)));
    }

    #[test]
    fn leaving_the_calendar_and_coming_back_opens_it_on_today_again() {
        let mut world = device(ops());
        open_from_menu(&mut world, MenuEntry::Calendar);
        short(&mut world, Button::B);
        assert_eq!(world.app.calendar_day(), Some(day(8)));
        long(&mut world, Button::A);
        long(&mut world, Button::B);
        world.run_for(ms(500));
        assert_eq!(world.app.calendar_day(), Some(day(6)));
    }
}
