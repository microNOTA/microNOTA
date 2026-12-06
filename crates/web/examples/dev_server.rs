// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The real server and pages over the fake device, for a browser on this computer or a phone on
//! the same network:
//! `cargo run -p nota-web --example dev_server --features fake -- 127.0.0.1:8080 [recordings] [switches]`.
//!
//! Switches put the fake into another state: `--setup` (setup mode on the hotspot, no network
//! saved; saving one joins after two reloads of the progress page), `--hotspot` (the hotspot
//! after a failed join), `--no-network`, `--networks=N` (N networks saved, 1 to 5), `--no-zone`, `--no-clock`, `--no-card`, `--no-battery`,
//! `--joining`, `--joined`, `--join-failed` (the setup join's progress page), `--transcripts` (the
//! newest memos in every transcription state, two of them done; `TRANSCRIBE` on and a key saved),
//! then `--tx-off`, `--no-key`, `--key-rejected`, `--no-credit` (the transcription settings and
//! the pending service problem), `--states` (the newest twelve memos in every transcription
//! state, set aside too, and transcribed ones in every organising state), `--vocab` (six
//! words in the vocabulary list), `--organised` (the newest memos organised, queued and failed,
//! with tags, changes to undo, a question, an answer recording the list hides, and a title with
//! markup in it; `TRANSCRIBE` on, a key saved, all memos transcribed; also tasks in every group of the tasks page, one from the newest memo, a
//! series and one with markup in its title; three waiting questions: two candidates, one candidate with `YES` and an answer recording, and one with markup in every word), `--calendar` (events in
//! the fake's week and the next: timed, overlapping, all-day, a trip, a point in the day, a weekend
//! one, undated ones and one with markup in it), `--outlet` (the Outlet group on, with an address
//! that has markup in it, a token set, three items waiting and a last delivery; saving a new
//! address asks to empty the outbox) and `--outlet-problem` (the same with the receiver having
//! refused the token) and `--password` (a page password, `dev-password`, and two API tokens, one
//! with markup in its name; the login asks for it, the tokens' texts are not kept) and `--usage` (
//! a small agenda, so that the data page's export and merge preview, the statistics and the
//! calendar's `.ics` answer, and the usage of four months, the last with estimates) and `--first-run` (the gate as a new
//! device has it, no password: the page is the password step and the API answers 403; without it
//! the fake is a ready device and the first run's step is not asked, `--password` aside). Runs until CTRL+C.

use std::error::Error;
use std::net::{Ipv4Addr, TcpListener};
use std::process::ExitCode;
use std::sync::Arc;
use std::thread;

use nota_core::agenda::edit::{EventForm, TaskForm};
use nota_core::agenda::journal::EndRow;
use nota_core::agenda::model::{Agenda, Event, Source, Task, TaskBody, When};
use nota_core::agenda::model::{ChangeId, ChangeKind, EventId, ItemRef, QuestionId, TaskId};
use nota_core::agenda::series::Rule;
use nota_core::battery::BatteryReading;
use nota_core::date::CivilDate;
use nota_core::date::Clock;
use nota_core::organise::answer::OrgReason;
use nota_core::organise::queue::OrgState;
use nota_core::outlet::answer::{Class, Problem as OutletProblem};
use nota_core::outlet::existing::{Counts, View as ExistingView};
use nota_core::outlet::settings::{validate_token, OutletForm, OutletUrl};
use nota_core::outlet::state::Note;
use nota_core::outlet::undo::{Head, Item, Src, What};
use nota_core::recording::RecordingId;
use nota_core::settings::{NetworkInput, Networks, Secret, SettingsChange, Ssid};
use nota_core::time::UnixSecs;
use nota_core::transcribe::answer::Problem;
use nota_core::transcribe::state::{MemoState, Reason};
use nota_core::usage::{Month, Months, Usage};
use nota_core::vocab::VocabEdit;
use nota_core::web::{ApInfo, JoinError, WebReply};
use nota_web::backend::{
    AnswerRecording, Candidate, PendingChange, SeriesRule, TaskSource, WaitingQuestion, WebBackend,
};
use nota_web::fake::blank_task;
use nota_web::{
    start, std_spawn, Activity, ChangeLine, ChangeValue, FakeBackend, JoinProgress, Linked,
    MemoResult, NextReminder, OrgDone, QuestionLine, Service, Transcript,
};

const USAGE: &str = "usage: dev_server <addr:port> [recordings] [--setup | --hotspot] [--no-network] [--networks=N] [--no-zone] [--no-clock] [--no-card] [--no-battery] [--joining | --joined | --join-failed] [--transcripts] [--states] [--vocab] [--organised] [--calendar] [--outlet | --outlet-problem] [--password] [--first-run] [--usage] [--tx-off] [--no-key] [--key-rejected | --no-credit]";

fn hotspot() -> ApInfo {
    ApInfo {
        ssid: "NOTA-3F2A".to_string(),
        pass: Secret::new("devpass123".to_string()),
        addr: Ipv4Addr::new(192, 168, 4, 1),
    }
}

/// The newest memos in every transcription state; the two done ones carry a short and a long text
/// (with markup in it: the page must show it as text).
fn transcripts(fake: &FakeBackend) {
    let newest = fake.ids().last().map_or(0, |id| id.number());
    let memo = |back: u32| RecordingId::new(newest.saturating_sub(back));
    let done = |id: RecordingId, text: &str| Transcript {
        text: text.to_string(),
        at: fake
            .recorded_at(id)
            .map(|made| UnixSecs::new(made.get() + 90)),
        model: "gpt-transcribe".to_string(),
    };
    let states = [
        (1, MemoState::Queued),
        (2, MemoState::Working),
        (3, MemoState::Failed(Reason::RejectedAudio)),
        (4, MemoState::NoSpeech),
    ];
    for (back, state) in states {
        if let Some(id) = memo(back) {
            fake.set_tx_state(id, state);
        }
    }
    if let Some(id) = memo(5) {
        fake.set_transcript(
            id,
            done(
                id,
                "Call the plumber about the drip under the sink. <b>Not bold.</b>",
            ),
        );
    }
    if let Some(id) = memo(6) {
        let paragraph = "So the plan for the weekend is to get the shopping done on Saturday morning before it gets busy, then drop the books back at the library, and in the afternoon sort out the shed because the door is still stuck.";
        fake.set_transcript(
            id,
            done(id, &format!(
                "{paragraph}\nSecond line of the same paragraph.\n\nThen on Sunday we visit Anna and bring the cake. {paragraph}"
            )),
        );
    }
}

/// The newest memos in every pair of icons of the list: each transcription state,
/// set aside too, then transcribed memos in each organising state; `TRANSCRIBE` on, a key saved.
fn states(fake: &FakeBackend) {
    fake.set_transcribe_on(true);
    fake.set_key(Some("sk-dev-key-0000"));
    let newest = fake.ids().last().map_or(0, |id| id.number());
    let memo = |back: u32| RecordingId::new(newest.saturating_sub(back));
    let tx = [
        MemoState::NotQueued,
        MemoState::Queued,
        MemoState::Working,
        MemoState::NoSpeech,
        MemoState::Failed(Reason::RejectedAudio),
        MemoState::SetAside(Reason::BadAnswer),
    ];
    for (back, state) in (0..).zip(tx) {
        if let Some(id) = memo(back) {
            fake.set_tx_state(id, state);
        }
    }
    let org = [
        OrgState::NotOrganised,
        OrgState::Queued,
        OrgState::Working,
        OrgState::Organised,
        OrgState::Failed(OrgReason::Refused),
        OrgState::SetAside(OrgReason::BadAnswer),
    ];
    for (back, state) in (6..).zip(org) {
        let Some(id) = memo(back) else { continue };
        fake.set_transcript(
            id,
            Transcript {
                text: "Buy milk and call Anna.".to_string(),
                at: None,
                model: "gpt-transcribe".to_string(),
            },
        );
        if state == OrgState::Organised {
            fake.set_result(id, MemoResult::titled("Groceries and a call"));
        } else {
            fake.set_org_state(id, state);
        }
    }
}

/// A vocabulary list of a few words, one of them with markup.
fn vocab(fake: &FakeBackend) -> Result<(), Box<dyn Error>> {
    for word in [
        "microNOTA",
        "Nota",
        "Anneliese",
        "Kubernetes",
        "Zürich",
        "<b>Bold</b>",
    ] {
        let reply = fake.vocab_edit(VocabEdit::Add(word.to_string()));
        if reply != WebReply::Saved {
            return Err(format!("vocabulary word {word}: {reply:?}").into());
        }
    }
    Ok(())
}

/// The newest memos organised in different ways, one queued, one failed, one the answer to a
/// question; every memo is transcribed so *organise* can be pressed.
fn organised(fake: &FakeBackend) {
    fake.set_transcribe_on(true);
    fake.set_key(Some("sk-dev-key-0000"));
    let ids = fake.ids();
    for &id in &ids {
        fake.set_transcript(
            id,
            Transcript {
                text: "Buy milk and call Anna.".to_string(),
                at: None,
                model: "gpt-transcribe".to_string(),
            },
        );
    }
    let newest = ids.last().map_or(0, |id| id.number());
    let memo = |back: u32| RecordingId::new(newest.saturating_sub(back));
    let mut full = MemoResult::titled("Groceries and a call");
    full.summary = vec![
        "Buy milk and bread".to_string(),
        "Call Anna at five".to_string(),
    ];
    full.tags = vec!["home".to_string(), "family".to_string()];
    full.people = vec!["Anna".to_string()];
    full.projects = vec!["Household".to_string()];
    full.tasks = vec![Linked {
        id: TaskId::new(1).unwrap_or_else(|| unreachable!("nonzero")),
        title: "Buy milk".to_string(),
    }];
    full.events = vec![Linked {
        id: EventId::new(1).unwrap_or_else(|| unreachable!("nonzero")),
        title: "Call Anna".to_string(),
    }];
    full.changes = vec![ChangeLine {
        id: ChangeId::new(1).unwrap_or_else(|| unreachable!("nonzero")),
        kind: ChangeKind::Done,
        title: "Pay the rent".to_string(),
        phrase: "the rent".to_string(),
        before: ChangeValue::Done(false),
        after: ChangeValue::Done(true),
        at: UnixSecs::new(1_792_000_000),
        undone: false,
        more: 0,
    }];
    full.questions = vec![QuestionLine {
        id: QuestionId::new(1).unwrap_or_else(|| unreachable!("nonzero")),
        text: "Which dentist?".to_string(),
        day: None,
    }];
    full.notes = vec!["One task was cut".to_string()];
    full.model = "gpt-5-mini".to_string();
    full.at = Some(UnixSecs::new(1_792_000_000));
    if let Some(id) = memo(0) {
        fake.set_result(id, full.clone());
        fake.set_item_edited(ChangeId::new(1).unwrap_or_else(|| unreachable!("nonzero")));
    }
    if let Some(id) = memo(1) {
        let mut hostile = MemoResult::titled("<b>Not bold</b> & <script>alert(1)</script>");
        hostile.summary = vec!["<i>Not italic</i>".to_string()];
        hostile.tags = vec!["<tag>".to_string()];
        fake.set_result(id, hostile);
    }
    if let Some(id) = memo(2) {
        fake.set_org_state(id, OrgState::Queued);
    }
    if let Some(id) = memo(3) {
        fake.set_org_state(id, OrgState::Failed(OrgReason::Refused));
    }
    if let Some(id) = memo(4) {
        fake.set_answer_recording(id);
    }
    fake.set_org_report(
        Some(OrgDone {
            at: Some(UnixSecs::new(1_792_000_000)),
            model: "gpt-5-mini".to_string(),
        }),
        None,
        1,
        NextReminder::NoClock,
    );
    tasks(fake, memo(0));
    questions(fake, memo(0), memo(4));
}

/// Three waiting questions: two candidates, one candidate (`YES` offered) with
/// an answer recording, and one with markup in every word.
fn questions(fake: &FakeBackend, memo: Option<RecordingId>, answer: Option<RecordingId>) {
    let Some(memo) = memo else {
        return;
    };
    let id = |n: u32| QuestionId::new(n).unwrap_or_else(|| unreachable!("nonzero"));
    let task = |n: u32, title: &str| Candidate {
        item: ItemRef::Task(TaskId::new(n).unwrap_or_else(|| unreachable!("nonzero"))),
        title: title.to_string(),
        date: CivilDate::new(2026, 10, 23),
        clock: None,
    };
    let asked = Some(UnixSecs::new(1_792_000_000));
    let done = PendingChange::Change {
        kind: ChangeKind::Done,
        new_date: None,
        new_clock: None,
        phrase: "the rent".to_string(),
    };
    fake.add_question(WaitingQuestion {
        id: id(1),
        memo,
        memo_title: "Groceries and a call".to_string(),
        text: "Which dentist?".to_string(),
        pending: done.clone(),
        candidates: vec![task(1, "Buy milk"), task(2, "Pay the rent")],
        asked,
        answer: None,
        yes_offered: false,
    });
    fake.add_question(WaitingQuestion {
        id: id(2),
        memo,
        memo_title: "Groceries and a call".to_string(),
        text: "Did you mean Pay the rent?".to_string(),
        pending: done,
        candidates: vec![task(2, "Pay the rent")],
        asked,
        answer: answer.map(|id| AnswerRecording { id, length_secs: 6 }),
        yes_offered: true,
    });
    fake.add_question(WaitingQuestion {
        id: id(3),
        memo,
        memo_title: "<b>Not bold</b>".to_string(),
        text: "<script>alert(1)</script>".to_string(),
        pending: PendingChange::Series {
            title: "<i>Not italic</i>".to_string(),
        },
        candidates: Vec::new(),
        asked,
        answer: None,
        yes_offered: false,
    });
}

/// Tasks in every group of the list (the fake's day is Wednesday 21 October 2026): one from the
/// newest organised memo, a series, and one with markup in its title.
fn tasks(fake: &FakeBackend, memo: Option<RecordingId>) {
    fake.add_project(2, "Household", false);
    fake.add_tag(1, "home");
    fake.add_tag(2, "errands");
    fake.add_project(3, "Autumn release", false);
    fake.add_project(4, "<b>Old</b> plans", true);
    fake.add_tag(3, "<tag>");
    let dated = |title: &str, date: &str, time: Option<&str>| TaskForm {
        due_date: Some(date.to_string()),
        due_time: time.map(str::to_string),
        ..blank_task(title)
    };
    let from = memo.map_or(TaskSource::Page, TaskSource::Memo);
    fake.add_task_from(
        TaskForm {
            project: 2,
            tags: vec![1, 2],
            description: "Two litres, oat".to_string(),
            ..dated("Buy milk", "2026-10-23", None)
        },
        from,
    );
    fake.add_task(dated("Pay the rent", "2026-10-19", None));
    fake.add_task(TaskForm {
        priority: 4,
        ..dated("Call Anna", "2026-10-21", Some("17:00"))
    });
    fake.add_task(blank_task("Fix the tap"));
    fake.add_task(blank_task("<b>Not bold</b> & <script>alert(1)</script>"));
    let done = fake.add_task(blank_task("Send the form"));
    fake.set_task_done(done, true, fake.now());
    if let Some(until) = CivilDate::new(2026, 11, 12) {
        let rule = SeriesRule {
            rule: Rule::Days(7),
            until,
        };
        let _ = fake.new_series(dated("Water the plants", "2026-10-22", None), rule);
    }
}

/// Events in the week of the fake's clock (Wednesday 21 October 2026) and the next.
fn calendar(fake: &FakeBackend) {
    let event = |title: &str, date: Option<&str>, time: Option<&str>, end: EndRow| EventForm {
        title: title.to_string(),
        start_date: date.map(str::to_string),
        start_time: time.map(str::to_string),
        end,
        place: String::new(),
        people: Vec::new(),
        notes: String::new(),
        reminders: Vec::new(),
    };
    let add = |form: EventForm| {
        fake.add_event(form);
    };
    let mut dentist = event(
        "Dentist",
        Some("2026-10-21"),
        Some("10:00"),
        EndRow::Length(60),
    );
    dentist.place = "Main Street 4".to_string();
    dentist.people = vec!["Dr. Weber".to_string()];
    add(dentist);
    add(event(
        "Team sync",
        Some("2026-10-21"),
        Some("10:30"),
        EndRow::Length(45),
    ));
    add(event(
        "Call Anna",
        Some("2026-10-21"),
        Some("14:00"),
        EndRow::Point,
    ));
    add(event("Conference", Some("2026-10-22"), None, EndRow::Point));
    add(event(
        "Trip to Hamburg",
        Some("2026-10-20"),
        None,
        EndRow::Until {
            date: "2026-10-22".to_string(),
            time: None,
        },
    ));
    add(event(
        "Brunch",
        Some("2026-10-24"),
        Some("11:00"),
        EndRow::Length(90),
    ));
    add(event(
        "Planning",
        Some("2026-10-27"),
        Some("09:00"),
        EndRow::Length(120),
    ));
    add(event(
        "Dentist <b>and</b> <script>alert(1)</script>",
        Some("2026-10-23"),
        Some("16:00"),
        EndRow::Length(30),
    ));
    add(event("Find a gift", None, None, EndRow::Point));
    add(event("Visit the Müllers", None, None, EndRow::Point));
}

/// An outlet that is on with a token and three items waiting; `problem` stops its deliveries.
fn outlet(fake: &FakeBackend, problem: Option<OutletProblem>) {
    let form = OutletForm {
        on: true,
        url: OutletUrl::parse("https://n8n.example.com/webhook/0123?a=1&b=<i>two</i>").ok(),
        ..OutletForm::DEFAULT
    };
    fake.change(SettingsChange::Outlet(form));
    if let Ok(token) = validate_token("dev-server-token-never-shown") {
        fake.change(SettingsChange::SetOutletToken(token));
    }
    let note = match problem {
        Some(problem) => Note::Problem(problem),
        None => Note::Last {
            at: UnixSecs::new(1_792_000_000),
            class: Class::Delivered,
        },
    };
    fake.set_outbox(3, note);
    fake.set_outlet_existing(ExistingView {
        on: true,
        ready: true,
        running: false,
        audio_on: false,
        counts: Counts {
            organised: 2,
            transcribed: 1,
            recorded: 4,
            tasks: 3,
            events: 5,
        },
    });
    let change = |n: u32, what, title: &str, undone| Head {
        n,
        at: UnixSecs::new(1_792_000_000 + i64::from(n) * 60),
        src: Src::Command,
        lost: false,
        item: Item::Task(n),
        what,
        title: title.to_owned(),
        undone,
    };
    fake.set_outlet_changes(vec![
        change(1, What::Done, "Call Anna", true),
        change(2, What::Changed, "Water <b>the</b> plants", false),
        change(3, What::Created, "Book the dentist", false),
    ]);
}

/// A page password and two tokens: the login, the Password and API group's list.
fn password(fake: &FakeBackend) -> Result<(), Box<dyn Error>> {
    let word = "dev-password";
    fake.set_password(word).map_err(|e| format!("{e:?}"))?;
    for name in ["laptop", "<b>n8n</b> & co"] {
        fake.add_token(name).map_err(|e| format!("{e:?}"))?;
    }
    println!("The page password is {word}.");
    Ok(())
}

/// A small agenda (the data page's export and merge preview, the statistics and the
/// calendar's `.ics` need one: without it they answer 503) and the usage of five months, the
/// last with estimates.
fn usage(fake: &FakeBackend) -> Result<(), Box<dyn Error>> {
    let now = fake.now().unwrap_or(UnixSecs::new(1_792_000_000));
    let mut a = Agenda::new();
    let zone = a.intern_zone("UTC").map_err(|e| format!("{e:?}"))?;
    let home = a
        .add_project("Household", "", now)
        .map_err(|e| format!("{e:?}"))?;
    let day = |text: &str| CivilDate::parse(text).ok_or("a date");
    for (n, (title, due, done)) in [
        ("Pay the rent", Some("2026-10-19"), false),
        ("Call Anna", Some("2026-10-21"), true),
        ("<b>Not bold</b> & <script>alert(1)</script>", None, false),
    ]
    .into_iter()
    .enumerate()
    {
        let text = a.add_text(title).map_err(|e| format!("{e:?}"))?;
        let made = UnixSecs::new(now.get() - (n as i64 + 1) * 40 * 86_400);
        let due = match due {
            Some(date) => Some(When {
                date: day(date)?,
                clock: None,
                zone,
            }),
            None => None,
        };
        let id = a
            .add_task(|id| {
                let mut body = TaskBody::new(text, home);
                body.due = due;
                Task::new(id, body, Source::Page, made)
            })
            .map_err(|e| format!("{e:?}"))?;
        if done {
            if let Some(task) = a.task_mut(id) {
                task.done = true;
                task.done_at = Some(now);
            }
        }
    }
    let title = a
        .add_text("Dinner at Anna's")
        .map_err(|e| format!("{e:?}"))?;
    let place = a.add_text("Main Street 1").map_err(|e| format!("{e:?}"))?;
    let start = When {
        date: day("2026-10-23")?,
        clock: Clock::parse("19:00"),
        zone,
    };
    a.add_event(|id| {
        let mut event = Event::new(id, title, Source::Page, now);
        event.start = Some(start);
        event.place = place;
        event
    })
    .map_err(|e| format!("{e:?}"))?;
    fake.set_api_agenda(Some(a), Some(now));

    let mut months = Months::new();
    let month = |year, number| Month::new(year, number).ok_or("a month");
    months.add_to(month(2026, 7)?, &Usage::transcribed(1_800));
    months.add_to(month(2026, 8)?, &Usage::transcribed(5_400));
    months.add_to(month(2026, 9)?, &Usage::tokens(120_000, 18_000));
    months.add_to(month(2026, 10)?, &Usage::transcribed(7_260));
    months.add_to(month(2026, 10)?, &Usage::tokens(310_000, 41_000));
    months.add_to(month(2026, 10)?, &Usage::tokens_est(52_000, 6_000));
    fake.set_usage(months);
    Ok(())
}

fn configure(fake: &FakeBackend, switch: &str) -> Result<(), Box<dyn Error>> {
    let cafe = Ssid::parse("Cafe")?;
    match switch {
        "--setup" => {
            fake.set_networks(Networks::new());
            fake.set_hotspot(hotspot(), true);
        }
        "--hotspot" => fake.set_hotspot(hotspot(), false),
        "--no-network" => fake.set_networks(Networks::new()),
        other if other.starts_with("--networks=") => {
            let count: usize = other["--networks=".len()..].parse()?;
            let mut networks = Networks::new();
            for name in [
                "HomeNet",
                "Work",
                "Phone hotspot",
                "Parents' flat",
                "Café ☕",
            ]
            .into_iter()
            .take(count)
            {
                networks.save(NetworkInput::parse(name, "devpass123")?)?;
            }
            fake.set_networks(networks);
        }
        "--no-zone" => fake.set_zone(None),
        "--no-clock" => fake.set_clock_state(None),
        "--no-card" => fake.set_card(false),
        "--no-battery" => fake.set_battery(BatteryReading::none()),
        "--joining" => fake.set_join_progress(JoinProgress::Joining { ssid: cafe }),
        "--joined" => fake.set_join_progress(JoinProgress::Joined {
            addr: Ipv4Addr::new(192, 168, 1, 50),
            host: "nota".to_string(),
        }),
        "--join-failed" => fake.set_join_progress(JoinProgress::Failed {
            ssid: cafe,
            error: JoinError::WrongPassword,
        }),
        "--transcripts" => {
            fake.set_transcribe_on(true);
            fake.set_key(Some("sk-dev-key-0000"));
            transcripts(fake);
        }
        "--states" => states(fake),
        "--vocab" => vocab(fake)?,
        "--organised" => organised(fake),
        "--calendar" => calendar(fake),
        "--outlet" => outlet(fake, None),
        "--outlet-problem" => outlet(fake, Some(OutletProblem::Token)),
        "--password" => password(fake)?,
        "--first-run" => {}
        "--usage" => usage(fake)?,
        "--tx-off" => fake.set_transcribe_on(false),
        "--no-key" => fake.set_key(None),
        "--key-rejected" => fake.set_tx_problem(Some(Problem::KeyRejected)),
        "--no-credit" => fake.set_tx_problem(Some(Problem::NoCredit)),
        other => return Err(format!("unknown switch {other}\n{USAGE}").into()),
    }
    Ok(())
}

fn run(addr: &str, rest: &[String]) -> Result<(), Box<dyn Error>> {
    let (count, switches) = match rest.first().map(|n| n.parse::<u32>()) {
        Some(Ok(count)) => (count, &rest[1..]),
        _ => (100, rest),
    };
    let fake = FakeBackend::new(count);
    fake.set_card_encrypted(false);
    for switch in switches {
        configure(&fake, switch)?;
    }
    let listener = TcpListener::bind(addr)?;
    let local = listener.local_addr()?;
    let ready = !switches
        .iter()
        .any(|s| s == "--first-run" || s == "--password");
    let mut service =
        Service::new(Arc::new(fake), Arc::new(Activity::new())).with_name("localhost");
    if ready {
        service = service.with_open_gate();
    }
    let _server = start(listener, service, std_spawn)?;
    if local.ip().is_unspecified() {
        println!(
            "Serving {count} fake recordings on http://localhost:{0}/ and on port {0} of this computer's address. CTRL+C stops.",
            local.port()
        );
    } else {
        println!("Serving {count} fake recordings on http://{local}/. CTRL+C stops.");
    }
    loop {
        thread::park();
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(addr) = args.first() else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    match run(addr, &args[1..]) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("dev_server: {e}");
            ExitCode::FAILURE
        }
    }
}
