// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The texts of the Outlet group on the page: the form, the status words, the token, the clear and
//! the question of a changed address. Part of [`super`] (re-exported there): the literal test of
//! `pages/mod.rs` reads the files of `pages/` and leaves this directory to the string table.

use std::fmt::Display;

use nota_core::format::fmt_date_time;
use nota_core::outlet::answer::{Class, Problem};
use nota_core::outlet::sendtest::TestDone;
use nota_core::outlet::state::{Line, Note, Status};
use nota_core::outlet::undo::{Head, Item, What};
use nota_core::outlet::wire::EventKind;
use nota_core::time::LocalTime;

/// The message codes of the redirects (the notices are in `pages/mod.rs`).
pub const MSG_OUTLET_SAVED: &str = "outlet-saved";
pub const MSG_OUTLET_TOKEN_SAVED: &str = "outlet-token-saved";
pub const MSG_OUTLET_TOKEN_REMOVED: &str = "outlet-token-removed";
pub const MSG_OUTLET_CLEARED: &str = "outlet-cleared";
pub const MSG_OUTLET_EXISTING: &str = "outlet-existing";
pub const MSG_OUTLET_UNDONE: &str = "outlet-undone";
pub const MSG_OUTLET_UNDO_GONE: &str = "outlet-undo-gone";
pub const NOTICE_OUTLET_SAVED: &str = "The outlet settings were saved.";
pub const NOTICE_OUTLET_TOKEN_SAVED: &str = "The outlet token was saved.";
pub const NOTICE_OUTLET_TOKEN_REMOVED: &str = "The outlet token was removed.";
pub const NOTICE_OUTLET_CLEARED: &str = "The outbox was emptied.";
pub const NOTICE_OUTLET_EXISTING: &str = "Your existing data is going into the outbox. The count under Status shows how far it is; it is delivered like any other event, in the next session.";

pub const NOTICE_OUTLET_UNDONE: &str = "The change was undone.";
pub const NOTICE_OUTLET_UNDO_GONE: &str =
    "That change was undone already, or its item is gone, or the device no longer has it.";

/// The form's field names: the page writes them and the route reads them.
pub const F_OUT_ON: &str = "on";
pub const F_OUT_URL: &str = "url";
pub const F_OUT_TRANSCRIPTS: &str = "transcripts";
pub const F_OUT_AUDIO: &str = "audio";
pub const F_OUT_PULL: &str = "pull";
pub const F_OUT_TOKEN: &str = "token";
/// `empty=1`: the answer "yes" to the question of a changed address.
pub const F_OUT_EMPTY: &str = "empty";
/// **Send existing data**: the lines the question named, and the audio box.
pub const F_OUT_LINES: &str = "lines";
pub const F_OUT_CHANGE: &str = "change";
pub const F_OUT_ANYWAY: &str = "anyway";

/// The group.
pub const OUTLET_TITLE: &str = "Outlet";
pub const OUTLET_NOTE: &str = "Tells your own n8n, or any address that takes a webhook, what happens on the device. It sends only while OUTLET is on, only to the address below, and only in the sessions that already happen (after a recording, at a wake, in web mode): the radio is never switched on for it alone.";
pub const OUT_STATUS_TERM: &str = "Status";
pub const OUT_LABEL_ON: &str = "OUTLET on";
pub const OUT_LABEL_URL: &str = "URL";
pub const OUT_HINT_URL: &str = "An address that starts with https and has a public certificate, at most 512 characters. The path of a webhook is a secret: it is never logged and never shown on the device.";
pub const OUT_KINDS: &str = "Events";
pub const OUT_LABEL_TRANSCRIPTS: &str = "Include transcripts in the events";
pub const OUT_LABEL_AUDIO: &str = "Send the audio of new recordings";
pub const OUT_LABEL_PULL: &str = "Pull changes from n8n (asks for commands in each session)";
pub const OUT_AUDIO_WARNING: &str = "Audio is large: about 2 MB for each minute, up to 57 MB for a recording of 30 minutes, the longest that is sent. A reverse proxy in front of n8n often limits a request to 1 MiB (nginx's default): the receiver then answers 413 and the status says the request was too large. Raise the limit there first.";
pub const OUT_SAVE: &str = "Save outlet";

/// The token.
pub const OUT_TOKEN_TITLE: &str = "Token";
pub const OUT_TOKEN_IS_SET: &str =
    "A token is set. It is never shown here; enter a new one to replace it.";
pub const OUT_TOKEN_NOT_SET: &str =
    "No token is set. Nothing can be sent, and the test cannot run, without one.";
pub const OUT_TOKEN_LABEL: &str = "Token";
pub const OUT_TOKEN_HINT: &str = "Sent as Authorization: Bearer with every request. Stored encrypted on the device and not readable from this page.";
pub const OUT_TOKEN_SAVE: &str = "Save token";
pub const OUT_TOKEN_REPLACE: &str = "Replace token";
pub const OUT_TOKEN_REMOVE: &str = "Remove token";

/// Clear.
pub const OUT_CLEAR: &str = "Clear the outbox";
pub const OUT_CLEAR_TITLE: &str = "Empty the outbox?";
pub const OUT_CLEAR_YES: &str = "Empty the outbox";
pub const OUT_CLEAR_NOTE: &str = "What is already delivered stays delivered. The problem, if there is one, and the record of the last delivery stay as they are.";

/// The question of a changed address.
pub const OUT_URL_TITLE: &str = "The address changed";
pub const OUT_URL_NOTE: &str = "What happened before is not sent to a new address. To save it, the outbox has to be emptied; to keep the old address and what waits for it, cancel.";
pub const OUT_URL_YES: &str = "Empty the outbox and save";

/// `Not saved: the URL must start with https://.` (the reason is core's own message).
pub fn outlet_not_saved(reason: impl Display) -> String {
    format!("Not saved: {reason}.")
}

/// `OUTLET off`, `On, nothing waiting`, `On, 3 items waiting`: the first line of the status.
pub fn out_line(line: Line) -> String {
    match line {
        Line::Off => "Off".to_string(),
        Line::Idle => "On, nothing waiting".to_string(),
        Line::Waiting(1) => "On, 1 item waiting".to_string(),
        Line::Waiting(n) => format!("On, {n} items waiting"),
    }
}

/// What a stopped delivery is, in the sentence of the second line.
fn problem_head(problem: Problem) -> &'static str {
    match problem {
        Problem::Token => "The receiver refused the token.",
        Problem::NotFound => "The receiver does not know this address.",
        Problem::Certificate => "The receiver's certificate does not verify.",
        Problem::TooLarge => {
            "The receiver refused the size of a request (413); a reverse proxy often limits it to 1 MiB."
        }
        Problem::Unreadable => {
            "The receiver rejected the request or answered with something the device cannot read."
        }
    }
}

const STOPPED: &str =
    "Deliveries are stopped until the URL or the token changes, or a test passes.";

fn class_word(class: Class) -> &'static str {
    match class {
        Class::Delivered => "delivered",
        Class::TryAgain => "not delivered, will try again",
        Class::Problem(_) => "refused",
    }
}

/// The second line of the status; `None` when there is nothing to say. `local` is the last
/// delivery's time in the device's zone.
pub fn out_note(note: Note, local: Option<&LocalTime>) -> Option<String> {
    match note {
        Note::None => None,
        Note::Problem(problem) => Some(format!("{} {STOPPED}", problem_head(problem))),
        Note::Gap(None) => {
            Some("Some events were dropped because the outbox was full.".to_string())
        }
        Note::Gap(Some(n)) => Some(format!(
            "{n} events were dropped because the outbox was full."
        )),
        Note::Last { class, .. } => Some(match local {
            Some(at) => format!(
                "Last delivery {}: {}.",
                fmt_date_time(at),
                class_word(class)
            ),
            None => format!("Last delivery: {}.", class_word(class)),
        }),
    }
}

/// Whether the second line is a refusal the page shows as an alert.
pub fn out_alarming(status: &Status) -> bool {
    matches!(status.note, Note::Problem(_))
}

/// The checkbox of a kind: `k_memo_recorded` (the wire name with `_` for the dot).
pub fn out_kind_field(kind: EventKind) -> &'static str {
    match kind {
        EventKind::MemoRecorded => "k_memo_recorded",
        EventKind::MemoTranscribed => "k_memo_transcribed",
        EventKind::MemoOrganised => "k_memo_organised",
        EventKind::MemoDeleted => "k_memo_deleted",
        EventKind::TaskChanged => "k_task_changed",
        EventKind::EventChanged => "k_event_changed",
        EventKind::QuestionSettled => "k_question_settled",
    }
}

/// The label of a kind: the name the receiver sees, then when it happens.
pub fn out_kind_label(kind: EventKind) -> &'static str {
    match kind {
        EventKind::MemoRecorded => "memo.recorded: a memo was recorded",
        EventKind::MemoTranscribed => "memo.transcribed: a memo was transcribed",
        EventKind::MemoOrganised => "memo.organised: a memo was organised",
        EventKind::MemoDeleted => "memo.deleted: a memo was deleted",
        EventKind::TaskChanged => "task.changed: a task was made, changed, done or deleted",
        EventKind::EventChanged => "event.changed: an event was made, changed or deleted",
        EventKind::QuestionSettled => "question.settled: a question was answered or dropped",
    }
}

/// `The outbox holds 3 items. They are never sent.`
pub fn out_clear_question(waiting: u32) -> String {
    match waiting {
        0 => "The outbox is empty.".to_string(),
        1 => "1 item waits in the outbox. It will never be sent.".to_string(),
        n => format!("{n} items wait in the outbox. They will never be sent."),
    }
}

/// `3 items wait for the old address.`
pub fn out_url_question(waiting: u32) -> String {
    match waiting {
        1 => "1 item waits for the old address.".to_string(),
        n => format!("{n} items wait for the old address."),
    }
}

/// **Send test**: the button, the line that says why there is none, the progress
/// page and the result.
pub const OUT_TEST_TITLE: &str = "Send test";
pub const OUT_TEST_BUTTON: &str = "Send test";
pub const OUT_TEST_HINT: &str = "Sends one request of type test to the address above, now, and shows what the receiver answered. A test that passes lifts a problem that stopped the deliveries. It is not an event and is never kept.";
pub const OUT_TEST_NEEDS_HOME: &str = "A test needs the home network: the hotspot of the device has no internet. Start web mode on your home Wi-Fi and open this page there.";
pub const OUT_TEST_NEEDS_SETUP: &str = "Save the URL and a token first, then a test can be sent.";
pub const OUT_TEST_SENDING: &str =
    "Sending the test. The device answers in a few seconds; this page reloads itself.";
pub const OUT_TEST_SENDING_SHORT: &str = "A test is being sent";
pub const OUT_TEST_BACK: &str = "Back to the settings";
pub const OUT_TEST_LAST: &str = "Last test";

/// The result of a test in a sentence: the class, the status when there was one, and what the
/// user can do next.
pub fn out_test_result(done: TestDone) -> String {
    let with = |status: Option<u16>| status.map_or(String::new(), |n| format!(" (HTTP {n})"));
    match done {
        TestDone::Answered {
            class: Class::Delivered,
            status,
        } => format!(
            "The receiver accepted the test{}. A problem that stopped the deliveries is cleared.",
            with(status)
        ),
        TestDone::Answered {
            class: Class::TryAgain,
            status: Some(n),
        } => format!("The receiver did not accept the test (HTTP {n}). Try again later."),
        TestDone::Answered {
            class: Class::TryAgain,
            status: None,
        } => "The test did not reach the receiver: no answer in time or no connection. Check the address and try again.".to_string(),
        TestDone::Answered {
            class: Class::Problem(problem),
            status,
        } => format!(
            "{}{}.",
            problem_head(problem).trim_end_matches('.'),
            with(status)
        ),
        TestDone::NotSent => "The test was not sent: the session could not start or ended first (no connection, a low battery). Try again.".to_string(),
    }
}

/// **Send existing data**: the button of the group, the question with its
/// counts and the separate box for the recordings' audio.
pub const OUT_EXISTING_TITLE: &str = "Send existing data";
pub const OUT_EXISTING_BUTTON: &str = "Send existing data";
pub const OUT_EXISTING_HINT: &str = "Puts what the device already holds into the outbox: one event for each memo and for each open task and event, so that n8n can start from the whole of it.";
pub const OUT_EXISTING_YES: &str = "Put it in the outbox";
pub const OUT_EXISTING_NOTE: &str = "The events are delivered like any other, in the next session, in the order they were put in. If the outbox would hold more than it can, the oldest lines are dropped and the next delivery says how many. Sending it twice sends it twice.";
pub const OUT_EXISTING_NOTHING: &str =
    "There is nothing to send: no memo, no open task and no event of a kind that is switched on.";
pub const OUT_EXISTING_RUNNING: &str =
    "Existing data is already going into the outbox. Wait until it is done.";
pub const OUT_EXISTING_NOT_READY: &str = "The device is not ready: its data is still loading, its clock is not set or the card is missing. Try again in a moment.";
pub const OUT_EXISTING_AUDIO_TITLE: &str = "Audio";
pub const OUT_EXISTING_AUDIO_OFF: &str = "The audio of the recordings can be sent too once the box Send the audio of new recordings above is ticked and saved: audio is never sent while that switch is off.";
pub const OUT_EXISTING_BACK: &str = "Back to the settings";

/// `5 memos (2 organised, 1 transcribed, 2 recorded), 3 open tasks and 4 events.`
pub fn out_existing_counts(counts: &nota_core::outlet::existing::Counts) -> String {
    let plural = |n: u32, one: &str, many: &str| match n {
        1 => format!("1 {one}"),
        n => format!("{n} {many}"),
    };
    let memos = if counts.memos() == 0 {
        "no memos".to_string()
    } else {
        format!(
            "{} ({} as memo.organised, {} as memo.transcribed, {} as memo.recorded)",
            plural(counts.memos(), "memo", "memos"),
            counts.organised,
            counts.transcribed,
            counts.recorded
        )
    };
    format!(
        "{memos}, {} as task.changed and {} as event.changed.",
        plural(counts.tasks, "open task", "open tasks"),
        plural(counts.events, "event", "events")
    )
}

/// `This puts 12 lines into the outbox: …`
pub fn out_existing_question(counts: &nota_core::outlet::existing::Counts) -> String {
    format!(
        "This puts {} into the outbox: {}",
        match counts.lines() {
            1 => "1 line".to_string(),
            n => format!("{n} lines"),
        },
        out_existing_counts(counts)
    )
}

/// The separate box: `Also send the audio of 12 recordings, 340 MB in all.`
pub fn out_existing_audio(count: u32, bytes: u64, too_long: u32) -> String {
    let recordings = match count {
        1 => "1 recording".to_string(),
        n => format!("{n} recordings"),
    };
    let mut words = format!(
        "Also send the audio of {recordings}, {} in all.",
        super::size(bytes)
    );
    if too_long > 0 {
        words.push_str(&format!(
            " {too_long} longer than 30 minutes {} not sent.",
            if too_long == 1 { "is" } else { "are" }
        ));
    }
    words
}

/// **Changes from n8n**: what n8n's commands created or changed, with an Undo
/// each, and the question when the item was edited since.
pub const OUT_CHANGES_TITLE: &str = "Changes from n8n";
pub const OUT_CHANGES_HINT: &str = "What n8n's commands created or changed on this device, newest first. Undo puts the item back as it was before the change; an item that n8n created is deleted. A task or event that n8n deleted cannot be brought back here.";
pub const OUT_CHANGES_NONE: &str = "No changes from n8n yet.";
pub const OUT_UNDO: &str = "Undo";
pub const OUT_UNDONE: &str = "Undone";
pub const OUT_UNDO_TITLE: &str = "Undo a change from n8n";
pub const OUT_UNDO_CHANGED_SINCE: &str = "The item was edited after this change. Undo it anyway?";
pub const OUT_UNDO_ANYWAY: &str = "Undo anyway";

/// `Created task: Call Anna`, `Marked done: Call Anna`, `Changed event: Lunch`.
pub fn out_change(head: &Head) -> String {
    let kind = match head.item {
        Item::Task(_) => "task",
        Item::Event(_) => "event",
    };
    let title = head.title.as_str();
    match head.what {
        What::Created => format!("Created {kind}: {title}"),
        What::Changed => format!("Changed {kind}: {title}"),
        What::Done => format!("Marked done: {title}"),
        What::Reopened => format!("Reopened: {title}"),
        What::Deleted => format!("Deleted {kind}: {title}"),
    }
}
