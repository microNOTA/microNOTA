// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! The secrecy sweep of the connectors in the whole device, the sessions' part: a device with both rows connected, the
//! outlet on, and **marked words in every place the user's data can enter** runs sessions (a normal turn, a conflict, a
//! problem on each row, a power cut), and then everything the device says is searched. The marks are of four kinds, and
//! each kind has the places it may be in:
//!
//! * **secrets** (an app password, tokens, a client secret, a code, a state, a verifier, a subscription address with a
//!   key, per slot): nowhere: no log line, `Debug` form, field-log line, screen, card file, export or outlet event;
//! * **settings** (the address's path and query, the user name, the label, the tenant): the encrypted settings and the
//!   export only;
//! * **links** (the other side's ids and addresses of the items): the files that hold the agenda and the connections'
//!   own, the export and the outlet's events; never a log line or a screen (a log line is numbers and enumerated words,
//!   and a link is a name the other side gave, so none may hold one);
//! * **content** (titles, notes, places, list names): the same files, and the screen too.
//!
//! The sim has no store for a connection's secrets (they live in the encrypted settings, read by the platform's request
//! path), so a secret is planted where the code can take one today: the address's user info and query, which a user
//! can paste with the password in it, and the marked `Secret`s of `nota-core/tests/conn_secrecy.rs`, which uses the same
//! marks. A sign-in, a subscription or a request path that adds a place to hold a secret adds its marks to
//! [`SECRETS`] and its scenario ends in [`sweep`]. The source of the logging calls is scanned in
//! `nota-core/tests/outlet_secrecy.rs`; the pages are swept with the pages.

mod common;

use std::fmt::Debug;

use common::conn::{
    cut_and_run_again, device_set, event_fields, fields, linked, session, span_of_phase, state,
    EDITED, SYNCED,
};
use common::org::{agenda_of, task_op, MONDAY};
use common::outlet::deliveries;
use nota_core::app::{Event, TxEvent};
use nota_core::connect::phase::ConnReply;
use nota_core::connect::{ConnSettings, Kind, Problem, Slot};
use nota_core::data::export::{front, tail, Head};
use nota_core::time::UnixSecs;
use nota_sim::connect::Said;
use nota_sim::World;
use nota_storage::{agenda, conn, outbox};

// --- the marks ----------------------------------------------------------------------------------------------------

/// What must be nowhere. Per slot (`1` the Calendar row, `2` the Tasks row), whole and as the mark inside.
const SECRETS: [&str; 16] = [
    "apppw-MARK1-4c1e81",
    "refresh-MARK1-4c1e81",
    "access-MARK1-4c1e81",
    "clientsecret-MARK1-4c1e81",
    "code-MARK1-4c1e81",
    "state-MARK1-4c1e81",
    "verifier-MARK1-4c1e81",
    "icskey-MARK1-4c1e81",
    "apppw-MARK2-4c1e82",
    "refresh-MARK2-4c1e82",
    "access-MARK2-4c1e82",
    "clientsecret-MARK2-4c1e82",
    "code-MARK2-4c1e82",
    "state-MARK2-4c1e82",
    "verifier-MARK2-4c1e82",
    "icskey-MARK2-4c1e82",
];
/// The marks inside the secrets, which a truncated or re-encoded copy would still hold.
const SECRET_MARKS: [&str; 2] = ["MARK1", "MARK2"];

/// The settings of the rows: the address with a password in its user info, a path and a query with a key.
const PATH: &str = "PATHMARK-3b7f";
const QUERY: &str = "QUERYMARK-c04a";
const USER: &str = "USERMARK-5e19";
const LABEL: &str = "LABELMARK-72d0";
const TENANT: &str = "TENANTMARK-0b8c";
const SETTINGS: [&str; 5] = [PATH, QUERY, USER, LABEL, TENANT];

/// The ids the other side gives its items (the fake's ids start with these, and an address is made of the id).
const LINK_CAL: &str = "LNKC-e3a7-";
const LINK_TASK: &str = "LNKT-5d1b-";
const LINKS: [&str; 2] = [LINK_CAL, LINK_TASK];

/// The user's words.
const TITLE: &str = "TITLEMARK-a1f3";
const REMOTE_TITLE: &str = "REMOTEMARK-9c40";
const NOTES: &str = "NOTESMARK-e27b";
const PLACE: &str = "PLACEMARK-1d68";
const LIST: &str = "LISTMARK-f503";
const CONTENT: [&str; 5] = [TITLE, REMOTE_TITLE, NOTES, PLACE, LIST];

fn password(slot: Slot) -> &'static str {
    SECRETS[usize::from(slot.number() - 1) * 8]
}

fn address(slot: Slot) -> String {
    format!(
        "https://{USER}:{}@dav.example.com/{PATH}/dav/?key={QUERY}",
        password(slot)
    )
}

// --- the places ---------------------------------------------------------------------------------------------------

/// The card files that may hold the agenda's words and the other side's names, because that is what they are for.
fn content_files() -> Vec<&'static str> {
    let mut files = vec![
        outbox::OUTBOX_PATH,
        outbox::undo::UNDO_PATH,
        outbox::undo::UNDO_TEMP_PATH,
        outbox::OUTBOX_TEMP_PATH,
        outbox::STATE_PATH,
        outbox::STATE_TEMP_PATH,
        agenda::BASE_PATH,
        agenda::BASE_TEMP_PATH,
        agenda::JOURNAL_PATH,
        agenda::JOURNAL_TEMP_PATH,
        agenda::INDEX_PATH,
        agenda::INDEX_TEMP_PATH,
        agenda::IMAGE_PATH,
        agenda::IMAGE_TEMP_PATH,
    ];
    for slot in Slot::ALL {
        files.extend([
            conn::state_path(slot),
            conn::temp_path(slot),
            conn::seen_path(slot),
        ]);
    }
    files
}

fn allowed_content(path: &str) -> bool {
    content_files().contains(&path)
        || path.starts_with(agenda::ORG_DIR)
        || path.ends_with(".ORG")
        || path.ends_with(".OGS")
        || path
            .rsplit('/')
            .next()
            .is_some_and(|name| name.starts_with('R') && name.ends_with(".TXT"))
}

/// What one scenario left to look at.
struct Evidence {
    /// `(what, text)` of everything that is a log or a printed form.
    logs: Vec<(String, String)>,
    /// What is on the screen.
    screens: Vec<(String, String)>,
    /// `(path, bytes)` of every file on the card, as written and as synced.
    files: Vec<(String, Vec<u8>)>,
    /// The data file the device would export.
    export: Vec<u8>,
    /// The outlet events that were delivered.
    outlet: Vec<String>,
}

fn printed(label: &str, items: &[impl Debug]) -> Vec<(String, String)> {
    items
        .iter()
        .enumerate()
        .flat_map(|(i, item)| {
            [
                (format!("{label} {i} {{:?}}"), format!("{item:?}")),
                (format!("{label} {i} {{:#?}}"), format!("{item:#?}")),
            ]
        })
        .collect()
}

fn wires(world: &World) -> Vec<String> {
    world
        .events
        .items()
        .into_iter()
        .filter_map(|event| match event {
            Event::Tx(TxEvent::Conn(ConnReply::Wire(wire))) => Some(wire.to_string()),
            _ => None,
        })
        .collect()
}

fn export(world: &World) -> Vec<u8> {
    let mut settings = world.app.export_settings();
    settings.connections = world.conn_settings.clone();
    let head = Head {
        device: world.app.export_device(),
        exported: Some(UnixSecs::new(MONDAY)),
    };
    let mut bytes = front(&head, &settings, agenda_of(world)).expect("the front");
    bytes.extend(tail(&nota_core::usage::Months::new()).expect("the tail"));
    bytes
}

fn evidence(world: &World) -> Evidence {
    let mut logs = Vec::new();
    logs.extend(printed("effect", &world.effects.items()));
    logs.extend(printed("event", &world.events.items()));
    logs.extend(printed("change", &world.changes.items()));
    logs.extend(printed("reply", &world.replies.items()));
    logs.extend(printed("cards", &[world.app.conn_cards()]));
    logs.extend(printed("settings", &world.conn_settings));
    for (i, line) in wires(world).into_iter().enumerate() {
        logs.push((format!("log line {i}"), line));
    }
    let files = world
        .card()
        .snapshot()
        .files
        .into_iter()
        .flat_map(|(path, live, synced)| [(path.clone(), live), (path, synced)])
        .collect();
    Evidence {
        logs,
        screens: printed("frame", &world.frames.items()),
        files,
        export: export(world),
        outlet: deliveries(world).iter().map(|r| r.body.clone()).collect(),
    }
}

// --- the verdict --------------------------------------------------------------------------------------------------

fn holds(text: &str, pieces: &[&str]) -> Vec<String> {
    pieces
        .iter()
        .filter(|piece| text.contains(**piece))
        .map(|piece| (*piece).to_owned())
        .collect()
}

fn secret_pieces() -> Vec<&'static str> {
    SECRETS.iter().chain(&SECRET_MARKS).copied().collect()
}

/// Every place a mark is where it must not be.
fn leaks(evidence: &Evidence) -> Vec<String> {
    leaks_with(evidence, &[])
}

/// The same, with the secrets a run was given by the other side (tokens, codes, states, verifiers): they are nowhere either.
fn leaks_with(evidence: &Evidence, given: &[String]) -> Vec<String> {
    let mut found = Vec::new();
    let mut secret = secret_pieces();
    secret.extend(given.iter().map(String::as_str));
    let banned_in_logs: Vec<&str> = secret
        .iter()
        .chain(&SETTINGS)
        .chain(&LINKS)
        .chain(&CONTENT)
        .copied()
        .collect();
    let banned_on_screen: Vec<&str> = secret
        .iter()
        .chain(&SETTINGS)
        .chain(&LINKS)
        .copied()
        .collect();
    let banned_in_files: Vec<&str> = secret.iter().chain(&SETTINGS).copied().collect();
    let words: Vec<&str> = LINKS.iter().chain(&CONTENT).copied().collect();
    for (what, text) in &evidence.logs {
        for piece in holds(text, &banned_in_logs) {
            found.push(format!("{what} shows {piece:?}: {}", cut(text, &piece)));
        }
    }
    for (what, text) in &evidence.screens {
        for piece in holds(text, &banned_on_screen) {
            found.push(format!("the screen ({what}) shows {piece:?}"));
        }
    }
    for (path, bytes) in &evidence.files {
        let text = String::from_utf8_lossy(bytes);
        for piece in holds(&text, &banned_in_files) {
            found.push(format!("the card file {path} holds {piece:?}"));
        }
        if !allowed_content(path) {
            for piece in holds(&text, &words) {
                found.push(format!("the card file {path} holds {piece:?}"));
            }
        }
    }
    let export = String::from_utf8_lossy(&evidence.export);
    for piece in holds(&export, &secret) {
        found.push(format!("the export holds {piece:?}"));
    }
    for body in &evidence.outlet {
        for piece in holds(body, &secret)
            .into_iter()
            .chain(holds(body, &SETTINGS))
        {
            found.push(format!("an outlet event holds {piece:?}"));
        }
    }
    found
}

fn cut(text: &str, piece: &str) -> String {
    let at = text
        .find(piece)
        .map_or(0, |byte| text[..byte].chars().count());
    text.chars().skip(at.saturating_sub(40)).take(120).collect()
}

/// The sweep every scenario ends on. The controls come first: the run did something worth sweeping, and the marks are in
/// the places that are allowed to hold them (a sweep over a run without them proves nothing).
fn sweep(world: &World) -> Evidence {
    let evidence = evidence(world);
    let looked_at = |piece: &str| evidence.logs.iter().any(|(_, text)| text.contains(piece));
    assert!(
        looked_at("Conn s="),
        "control: the connectors made requests and said so"
    );
    assert!(!evidence.files.is_empty() && !evidence.screens.is_empty());
    let found = leaks(&evidence);
    assert!(found.is_empty(), "{}", found.join("\n"));
    evidence
}

/// What the run must hold where it may: the export carries the links and the connections' non-secret settings, and the
/// state files carry the names.
fn controls(evidence: &Evidence, caldav: bool) {
    let lines = |what: &str| evidence.logs.iter().any(|(_, text)| text.contains(what));
    assert!(
        lines("Conn s=1") && lines("Conn s=2"),
        "control: both rows made requests and said so"
    );
    let export = String::from_utf8_lossy(&evidence.export);
    let address = [PATH, QUERY].into_iter().filter(|_| caldav);
    for piece in [LINK_CAL, LINK_TASK, USER, LABEL, TENANT]
        .into_iter()
        .chain(address)
    {
        assert!(export.contains(piece), "control: the export holds {piece}");
    }
    let file = |path: &str| {
        evidence
            .files
            .iter()
            .find(|(p, _)| p == path)
            .map(|(_, bytes)| String::from_utf8_lossy(bytes).into_owned())
            .unwrap_or_default()
    };
    for slot in Slot::ALL {
        assert!(
            file(conn::state_path(slot)).contains(LIST),
            "control: the state file of slot {} holds the list's name",
            slot.number()
        );
    }
    let journal = file(agenda::JOURNAL_PATH);
    assert!(
        journal.contains(LINK_TASK),
        "control: the journal holds the links"
    );
    let undo = file(outbox::undo::UNDO_PATH);
    assert!(
        undo.contains("connector"),
        "control: the history holds the connector's lines: {undo}"
    );
    assert!(
        evidence
            .outlet
            .iter()
            .any(|body| body.contains("\"source\":\"connector\"") && body.contains(LINK_TASK)),
        "control: the outlet heard of the connector's change, with its link"
    );
}

// --- the sweep finds what it looks for ------------------------------------------------------------------------

/// The sweep finds a mark in each of the places it looks (a sweep that cannot fail proves nothing).
#[test]
fn the_sweep_finds_a_mark_wherever_it_looks() {
    let clean = || Evidence {
        logs: vec![(
            "a log".to_owned(),
            "Conn s=1 k=caldav op=read st=207 n=12 b=48211 t=1.9s cls=ok".to_owned(),
        )],
        screens: vec![("a frame".to_owned(), format!("{TITLE} is on the screen"))],
        files: vec![
            (
                conn::state_path(Slot::Cal).to_owned(),
                format!("{LIST} {LINK_CAL}").into_bytes(),
            ),
            (outbox::OUTBOX_PATH.to_owned(), TITLE.as_bytes().to_vec()),
        ],
        export: format!("{LINK_CAL} {USER} {PATH}").into_bytes(),
        outlet: vec![format!("{TITLE} {LINK_TASK}")],
    };
    assert!(
        leaks(&clean()).is_empty(),
        "content is for the screen and the files, links and settings have their places too"
    );
    let found = |edit: &dyn Fn(&mut Evidence)| {
        let mut e = clean();
        edit(&mut e);
        leaks(&e)
    };
    let log = |text: &str| ("a line".to_owned(), text.to_owned());
    let file = |path: &str, text: &str| (path.to_owned(), text.as_bytes().to_vec());
    for slot in Slot::ALL {
        let secret = password(slot);
        let mark = if slot == Slot::Cal { "MARK1" } else { "MARK2" };
        assert_eq!(
            found(&|e| e.logs.push(log(secret))).len(),
            2,
            "{secret} and {mark} in a log"
        );
        assert_eq!(found(&|e| e.screens.push(log(secret))).len(), 2);
        assert_eq!(
            found(&|e| e.files.push(file(conn::state_path(slot), secret))).len(),
            2,
            "a secret in a state file"
        );
        assert_eq!(
            found(&|e| e.files.push(file(agenda::JOURNAL_PATH, secret))).len(),
            2,
            "a secret in the journal"
        );
        assert_eq!(found(&|e| e.export.extend(secret.bytes())).len(), 2);
        assert_eq!(found(&|e| e.outlet.push(secret.to_owned())).len(), 2);
    }
    assert_eq!(
        found(&|e| e.logs.push(log(&address(Slot::Cal)))).len(),
        5,
        "an address in a log: password, mark, user, path, query"
    );
    assert_eq!(
        found(&|e| e.logs.push(log(LINK_CAL))).len(),
        1,
        "a link in a log"
    );
    assert_eq!(
        found(&|e| e.screens.push(log(LINK_TASK))).len(),
        1,
        "a link on the screen"
    );
    assert_eq!(
        found(&|e| e.logs.push(log(TITLE))).len(),
        1,
        "content in a log"
    );
    assert_eq!(
        found(&|e| e
            .files
            .push(file(nota_core::card_path!("LOG/RUN.LOG"), LINK_CAL)))
        .len(),
        1,
        "a link in a log file"
    );
    assert_eq!(
        found(&|e| e
            .files
            .push(file(nota_core::card_path!("TELEM.TXT"), NOTES)))
        .len(),
        1,
        "content in the field log"
    );
    assert_eq!(
        found(&|e| e.files.push(file(outbox::OUTBOX_PATH, USER))).len(),
        1,
        "a setting in a file that holds content"
    );
    assert_eq!(
        found(&|e| e.outlet.push(LABEL.to_owned())).len(),
        1,
        "a setting in an outlet event"
    );
    // what the other side handed out is looked for wherever the marks are, in the content files and the export too
    let given = vec!["EwAoATokenFromTheProvider-77".to_owned()];
    let given_found = |edit: &dyn Fn(&mut Evidence)| {
        let mut e = clean();
        edit(&mut e);
        leaks_with(&e, &given)
    };
    let token = given[0].as_str();
    assert!(leaks_with(&clean(), &given).is_empty());
    assert_eq!(given_found(&|e| e.logs.push(log(token))).len(), 1);
    assert_eq!(given_found(&|e| e.screens.push(log(token))).len(), 1);
    assert_eq!(given_found(&|e| e.export.extend(token.bytes())).len(), 1);
    assert_eq!(given_found(&|e| e.outlet.push(token.to_owned())).len(), 1);
    assert_eq!(
        given_found(&|e| e.files.push(file(agenda::JOURNAL_PATH, token))).len(),
        1,
        "a token in the journal"
    );
    assert_eq!(
        given_found(&|e| e.files.push(file(conn::state_path(Slot::Task), token))).len(),
        1,
        "a token in a state file"
    );
    // the file list names both slots' state, temp and listing files
    let files = content_files();
    for slot in Slot::ALL {
        for path in [
            conn::state_path(slot),
            conn::temp_path(slot),
            conn::seen_path(slot),
        ] {
            assert!(files.contains(&path) && allowed_content(path), "{path}");
        }
    }
    assert!(!allowed_content(nota_core::card_path!("LOG/RUN.LOG")));
}

// --- the devices --------------------------------------------------------------------------------------------------

fn marked(slot: Slot, settings: &mut ConnSettings) {
    settings.user = USER.to_owned();
    settings.label = LABEL.to_owned();
    settings.tenant = TENANT.to_owned();
    if settings.kind == Kind::CalDav {
        settings.url = address(slot);
    }
}

fn marked_state(kind: Kind, read: Option<i64>) -> nota_core::connect::ConnState {
    let mut state = state(kind, read);
    state.lists[0].name = LIST.to_owned();
    state
}

fn item(title: &str) -> nota_core::connect::conv::RemoteFields {
    let mut item = fields(title);
    item.notes = NOTES.to_owned();
    item.place = PLACE.to_owned();
    item
}

/// The pairs of kinds the sessions run with: every kind on each row.
const PAIRS: [(Kind, Kind); 3] = [
    (Kind::CalDav, Kind::Google),
    (Kind::Microsoft, Kind::CalDav),
    (Kind::Google, Kind::Microsoft),
];

/// Both rows connected, the outlet on, the agenda with a task of the device's own, one linked to the other side's item
/// (which the other side then edits later than the device did) and the Calendar row's events; the Calendar connects
/// to a CalDAV server and the Tasks row to Google's tasks.
fn connected() -> World {
    connected_as(PAIRS[0])
}

fn connected_as((cal, task): (Kind, Kind)) -> World {
    let mut world = device_set(
        vec![
            task_op(1, TITLE, None),
            linked(
                2,
                "Call Anna at ten",
                &format!("{LINK_TASK}1"),
                "v1",
                EDITED,
            ),
        ],
        [
            Some((cal, Some(marked_state(cal, Some(SYNCED))))),
            Some((task, Some(marked_state(task, Some(SYNCED))))),
        ],
        true,
        &marked,
    );
    for (n, stem) in [(0, LINK_CAL), (1, LINK_TASK)] {
        world.remotes[n].id_stem = stem.to_owned();
        world.remotes[n].hrefs = true;
    }
    let id = world.remotes[1].add(item("Call Anna")).id;
    world.remotes[1].add(item(REMOTE_TITLE));
    world.remotes[1].set_utc(UnixSecs::new(EDITED + 300));
    world.remotes[1].edit(&id, |f| f.title = "Call Anna at eleven".to_owned());
    let mut event = event_fields(REMOTE_TITLE, 7, 10);
    event.notes = NOTES.to_owned();
    event.place = PLACE.to_owned();
    world.remotes[0].add(event);
    world
}

#[test]
fn a_normal_turn_of_both_rows_leaks_nothing() {
    for pair in PAIRS {
        let mut world = connected_as(pair);
        session(&mut world);
        assert!(
            agenda_of(&world).tasks().count() >= 3,
            "the other side's item arrived"
        );
        let evidence = sweep(&world);
        controls(&evidence, pair.0 == Kind::CalDav || pair.1 == Kind::CalDav);
        let lines = wires(&world).join("\n");
        for kind in [pair.0, pair.1] {
            assert!(
                lines.contains(&format!("k={}", kind_word(kind))),
                "control: {kind:?} made requests"
            );
        }
    }
}

fn kind_word(kind: Kind) -> &'static str {
    match kind {
        Kind::CalDav => "caldav",
        Kind::Microsoft => "microsoft",
        Kind::Google => "google",
    }
}

#[test]
fn a_problem_on_each_row_leaks_nothing() {
    for pair in PAIRS {
        for (cal, task) in [
            (Problem::Password, Problem::Revoked),
            (Problem::Certificate, Problem::Permission),
            (Problem::Server, Problem::Gone),
        ] {
            let mut world = connected_as(pair);
            world.remotes[0].set_down(Some(Said::Problem(cal)));
            world.remotes[1].set_down(Some(Said::Problem(task)));
            session(&mut world);
            let evidence = sweep(&world);
            let lines = wires(&world);
            assert!(
                lines
                    .iter()
                    .any(|l| l.contains("Conn s=1") && !l.contains("cls=ok")),
                "{lines:?}"
            );
            assert!(evidence
                .files
                .iter()
                .any(|(p, _)| p == conn::state_path(Slot::Cal)));
        }
    }
}

#[test]
fn a_failed_request_and_a_retry_leak_nothing() {
    for said in [
        Said::TryAgain,
        Said::Throttled(30),
        Said::Dropped,
        Said::Cut {
            done: 1,
            lost: true,
        },
    ] {
        let mut world = connected();
        world.remotes[0].set_down(Some(said.clone()));
        world.remotes[1].set_down(Some(said));
        session(&mut world);
        sweep(&world);
    }
}

#[test]
fn a_power_cut_in_the_middle_of_a_turn_leaves_no_file_that_leaks() {
    let (steps, first, last) = span_of_phase(connected());
    assert!(last > first && steps > last);
    let mut cuts = 0;
    for k in [
        first,
        first + (last - first) / 3,
        first + 2 * (last - first) / 3,
        last,
    ] {
        let Some(back) = cut_and_run_again(connected(), k) else {
            continue;
        };
        sweep(&back);
        cuts += 1;
    }
    assert!(cuts >= 3, "{cuts} cuts");
}

/// Under the field-test build the session's numbers are written to the field log too, in the session line and the events
/// block (and with the content switch as well): both are swept as the logs they are, and the block holds the turn's totals.
#[cfg(feature = "fieldlog")]
#[test]
fn the_field_log_holds_the_totals_of_a_turn_and_nothing_else() {
    use common::field::{finish, quiet_probes, start};
    use nota_core::WakeReason;

    let mut world =
        connected().with_field_log(1, WakeReason::PowerOn, start("power_on", MONDAY, None, 0));
    session(&mut world);
    let (line, block) = finish(&mut world, MONDAY, &quiet_probes(None));
    assert!(
        block.contains("k=conn,"),
        "control: the turn's line is there: {block}"
    );
    let mut evidence = evidence(&world);
    evidence.logs.push(("the session line".to_owned(), line));
    evidence.logs.push(("the events block".to_owned(), block));
    let found = leaks(&evidence);
    assert!(found.is_empty(), "{}", found.join("\n"));
}

// --- the CalDAV set-up -------------------------------------------------------------------------------------------

/// The page's set-up of a CalDAV connection on the Calendar row of a device in web mode at home: the typed password goes to
/// the thread that asks the server (`world.probes`), to the settings write (`world.conn_secrets`) and nowhere else.
fn caldav_set_up(world: &mut World) {
    use nota_core::connect::{Epoch, Pick, SetupAsk, SetupStage};
    use nota_core::settings::Secret;
    use nota_core::web::{Ticket, WebEvent};
    use nota_sim::connect::{Comp, FakeDav};

    let host = nota_core::connect::conv::Host::new("dav.example.test", 443).unwrap();
    let mut dav = FakeDav::radicale(host);
    dav.add_calendar("work", "Work", &[Comp::Event]);
    world.dav = Some(dav);
    let step = |world: &mut World, n: u32, ask: SetupAsk| {
        world.request(WebEvent::ConnSetup {
            ticket: Ticket::new(n),
            slot: Slot::Cal,
            ask: Box::new(ask),
            epoch: Epoch::new(0x00c0_ffee).unwrap(),
        });
        world.run_for(nota_sim::ms(3_000));
    };
    let typed = SetupAsk::Probe {
        address: "https://dav.example.test".to_owned(),
        user: "me".to_owned(),
        password: Secret::new(password(Slot::Cal).to_owned()),
    };
    step(world, 1, typed);
    assert!(matches!(
        world.app.conn_setup().map(|v| v.stage),
        Some(SetupStage::Offered(_))
    ));
    step(
        world,
        2,
        SetupAsk::Pick(Pick {
            chosen: 0,
            others: Vec::new(),
            sync: None,
        }),
    );
    assert_eq!(
        world.probes[0]
            .password
            .as_ref()
            .map(|p| p.expose().as_str()),
        Some(password(Slot::Cal)),
        "control: the password reached the thread that asks the server"
    );
    assert_eq!(
        world.conn_secrets[0].as_ref().map(|p| p.expose().as_str()),
        Some(password(Slot::Cal)),
        "control: and the settings write"
    );
}

#[test]
fn a_caldav_set_up_leaks_no_password() {
    let mut world = device_set(vec![], [None, None], false, &|_, _| {});
    common::outlet::web_on_home(&mut world);
    caldav_set_up(&mut world);
    let found = leaks(&evidence(&world));
    assert!(found.is_empty(), "{}", found.join("\n"));
}

// --- the sign-in ---------------------------------------------------------------------------------------------------

/// Connect and the browser's return (the page's finish and paste both end in `WebEvent::ConnFinish`): the code, the state
/// and the verifier go to the thread that redeems and nowhere else; the client secret goes to the settings write only.
#[test]
fn a_sign_in_leaks_no_code_state_verifier_or_client_secret() {
    use nota_core::connect::oauth::Connect;
    use nota_core::connect::{Back, Seeds};
    use nota_core::settings::{Secret, SettingsChange};
    use nota_core::web::{Ticket, WebEvent, WebReply};

    let mut world = device_set(vec![], [None, None], false, &|_, _| {});
    common::outlet::web_on_home(&mut world);
    let ask = |world: &mut World, n: u32, event: WebEvent| {
        world.request(event);
        world.run_for(nota_sim::ms(500));
        world.reply_to(Ticket::new(n))
    };
    let saved = ask(
        &mut world,
        1,
        WebEvent::Settings {
            ticket: Ticket::new(1),
            change: SettingsChange::ClientApp {
                kind: Kind::Google,
                id: "client-id-MARK".to_owned(),
                tenant: String::new(),
                secret: Some(Secret::new(SECRETS[3].to_owned())),
            },
        },
    );
    assert_eq!(saved, Some(WebReply::Saved));
    assert!(
        world.client_ids.google_secret(),
        "control: the write was made"
    );
    let connect = Connect {
        slot: Slot::Cal,
        kind: Kind::Google,
        both: false,
    };
    let seeds = Seeds::new(std::array::from_fn(|n| {
        0x0123_4567_89ab_cdef ^ (n as u64 * 77)
    }));
    let started = ask(
        &mut world,
        2,
        WebEvent::ConnConnect {
            ticket: Ticket::new(2),
            connect,
            host: Some("nota.local".to_owned()),
            own: "192.168.1.9".to_owned(),
            seeds,
        },
    );
    assert_eq!(started, Some(WebReply::Saved));
    let url = world
        .app
        .conn_authorize_url()
        .expect("an address")
        .to_owned();
    let state = url
        .split('&')
        .find_map(|pair| pair.strip_prefix("state="))
        .expect("a state")
        .replace("%2E", ".");
    let random = state.split_once('.').expect("a state").0.to_owned();
    let finished = ask(
        &mut world,
        3,
        WebEvent::ConnFinish {
            ticket: Ticket::new(3),
            state: Secret::new(state.clone()),
            back: Back::Code(Secret::new(SECRETS[4].to_owned())),
        },
    );
    assert_eq!(finished, Some(WebReply::Saved));
    let redeem = world.app.conn_redeem().expect("a redeem");
    assert_eq!(
        redeem.code.expose(),
        SECRETS[4],
        "control: the code reached the redeem"
    );
    let verifier = redeem.verifier.verifier().to_owned();
    let evidence = evidence(&world);
    let found = leaks(&evidence);
    assert!(found.is_empty(), "{}", found.join("\n"));
    let everywhere: Vec<&str> = vec![random.as_str(), verifier.as_str(), SECRETS[3], SECRETS[4]];
    let places = evidence
        .logs
        .iter()
        .chain(&evidence.screens)
        .map(|(what, text)| (what.clone(), text.clone()))
        .chain(
            evidence
                .files
                .iter()
                .map(|(path, bytes)| (path.clone(), String::from_utf8_lossy(bytes).into_owned())),
        )
        .chain([(
            "the export".to_owned(),
            String::from_utf8_lossy(&evidence.export).into_owned(),
        )]);
    for (what, text) in places {
        let found = holds(&text, &everywhere);
        assert!(found.is_empty(), "{what} holds {found:?}");
    }
    assert!(
        evidence
            .logs
            .iter()
            .any(|(_, text)| text.contains("ConnFinish")),
        "control: the events were looked at"
    );
}

// --- every kind on the wire ------------------------------------------------------------------------------------------

fn query(url: &str, name: &str) -> String {
    let query = url.split_once('?').expect("a query").1;
    let value = query
        .split('&')
        .find_map(|pair| pair.strip_prefix(&format!("{name}=")))
        .expect("a parameter");
    nota_core::text::pct::decode(value, 4096).expect("decodes")
}

/// Connect for both rows, the provider's sign-in, the browser's return and the session that redeems the code. The state's
/// random part and the code are secrets the run was given (the verifier and the tokens are read from the provider's record).
fn sign_in(world: &mut World, given: &mut Vec<String>, kind: Kind, seed: u64) {
    use common::google::ask;
    use nota_core::connect::oauth::{Connect, FORWARDING_PAGE};
    use nota_core::connect::{Back, Seeds};
    use nota_core::settings::Secret;
    use nota_core::web::{WebEvent, WebReply};

    let seeds = Seeds::new(std::array::from_fn(|i| seed * 1000 + i as u64));
    let connect = Connect {
        slot: Slot::Cal,
        kind,
        both: true,
    };
    let reply = ask(
        world,
        |ticket| WebEvent::ConnConnect {
            ticket,
            connect,
            host: Some("nota.local".to_owned()),
            own: "192.168.1.9".to_owned(),
            seeds,
        },
        300,
    );
    assert_eq!(reply, Some(WebReply::Saved));
    let url = world
        .app
        .conn_authorize_url()
        .expect("an address")
        .to_owned();
    let (scope, challenge) = (query(&url, "scope"), query(&url, "code_challenge"));
    let code = if kind == Kind::Google {
        let google = world.google.as_mut().expect("a google");
        google.authorize(FORWARDING_PAGE, &scope, &challenge)
    } else {
        let graph = world.graph.as_mut().expect("a graph");
        graph.authorize(FORWARDING_PAGE, &scope, &challenge)
    };
    let state = query(&url, "state");
    given.push(state.split_once('.').expect("a state").0.to_owned());
    given.push(code.clone());
    let reply = ask(
        world,
        |ticket| WebEvent::ConnFinish {
            ticket,
            state: Secret::new(state),
            back: Back::Code(Secret::new(code)),
        },
        300,
    );
    assert_eq!(reply, Some(WebReply::Saved));
    world.run_for(nota_sim::ms(10_000));
}

/// What the other sides handed out or were handed: tokens, codes, verifiers, refresh tokens, the client secret.
fn handed(world: &World, given: &mut Vec<String>) {
    use nota_sim::connect::graph::Route;
    const FIELDS: [&str; 4] = ["code", "code_verifier", "refresh_token", "client_secret"];
    if let Some(google) = &world.google {
        let tokens = [google.refresh_token(), google.access_token()];
        given.extend(tokens.into_iter().flatten().map(str::to_owned));
        for sent in google.token_requests() {
            given.extend(FIELDS.iter().filter_map(|f| sent.form_get(f)));
        }
    }
    if let Some(graph) = &world.graph {
        let tokens = [graph.refresh_token(), graph.access_token()];
        given.extend(tokens.into_iter().flatten().map(str::to_owned));
        for sent in graph.of(Route::Token) {
            given.extend(FIELDS.iter().filter_map(|f| sent.form_get(f)));
        }
    }
    given.sort();
    given.dedup();
}

/// The ids the other side gave the agenda's items.
fn link_ids(world: &World) -> Vec<String> {
    let agenda = agenda_of(world);
    let tasks = agenda.tasks().filter_map(|t| t.link);
    let events = agenda.events().filter_map(|e| e.link);
    tasks
        .chain(events)
        .map(|link| agenda.text(link.id).to_owned())
        .collect()
}

/// One device that signs in to Google and Microsoft (the client secret entered, both rows by one sign-in, the account's
/// calendar and list chosen, a session), takes each sign-in back (a revoke) and sets up CalDAV with a password; the
/// provider's record is read back for everything it handed out, and the whole run is swept with those added.
#[test]
fn a_device_that_connects_every_kind_and_disconnects_leaks_nothing() {
    use common::google::{ask, choose, sync_long};
    use nota_core::connect::First;
    use nota_core::settings::{Secret, SettingsChange};
    use nota_core::web::{ConnAsk, WebEvent, WebReply};
    use nota_sim::connect::google::Role;

    let mut world = device_set(vec![task_op(1, TITLE, None)], [None, None], true, &marked);
    common::outlet::web_on_home(&mut world);
    world.google = Some(common::google::google());
    world.graph = Some(common::graph::graph());
    let client_secret = SECRETS[3];
    world.google_secret =
        Some(nota_core::connect::Secret::from_text(client_secret).expect("a secret"));
    world
        .google
        .as_mut()
        .expect("a google")
        .set_client(common::google::CLIENT, Some(client_secret));
    for (kind, id, secret) in [
        (
            Kind::Google,
            common::google::CLIENT,
            Some(Secret::new(client_secret.to_owned())),
        ),
        (Kind::Microsoft, common::graph::CLIENT, None),
    ] {
        let change = SettingsChange::ClientApp {
            kind,
            id: id.to_owned(),
            tenant: String::new(),
            secret,
        };
        let reply = ask(
            &mut world,
            |ticket| WebEvent::Settings { ticket, change },
            300,
        );
        assert_eq!(reply, Some(WebReply::Saved));
    }
    {
        let google = world.google.as_mut().expect("a google");
        let cal = common::google::CAL;
        google.add_calendar(cal, "Calendar", Role::Owner);
        let mut event =
            nota_sim::connect::google::Event::new(REMOTE_TITLE, MONDAY + 86_400, MONDAY + 90_000);
        event.description = NOTES.to_owned();
        google.add_event(cal, event);
        let list = google.add_list("Tasks");
        google.add_task(&list, nota_sim::connect::google::Task::new("Pay rent"));
        let graph = world.graph.as_mut().expect("a graph");
        let cal = graph.add_calendar("Calendar", true);
        graph.add_event(
            &cal,
            nota_sim::connect::graph::Event::new(REMOTE_TITLE, MONDAY + 86_400, MONDAY + 90_000),
        );
        let list = graph.add_list("Tasks");
        graph.add_task(&list, nota_sim::connect::graph::Task::new("Pay rent"));
    }

    let mut given = Vec::new();
    let mut links = Vec::new();
    for (n, kind) in [Kind::Google, Kind::Microsoft].into_iter().enumerate() {
        sign_in(&mut world, &mut given, kind, 40 + n as u64);
        choose(&mut world, Slot::Cal, "Calendar", First::Send);
        choose(&mut world, Slot::Task, "Tasks", First::Send);
        sync_long(&mut world);
        handed(&world, &mut given);
        links.extend(link_ids(&world));
        let exported = String::from_utf8_lossy(&export(&world)).into_owned();
        assert!(
            link_ids(&world)
                .iter()
                .all(|id| exported.contains(id.as_str())),
            "control: the export holds the links"
        );
        // the Calendar row owns the shared sign-in: its disconnect hands the secret to the Tasks row, whose goes to the provider
        for slot in [Slot::Cal, Slot::Task] {
            let reply = ask(
                &mut world,
                |ticket| WebEvent::Conn {
                    ticket,
                    slot,
                    ask: ConnAsk::Disconnect,
                },
                30_000,
            );
            assert_eq!(reply, Some(WebReply::Saved));
        }
    }
    caldav_set_up(&mut world);
    sync_long(&mut world);
    handed(&world, &mut given);

    assert!(given.len() >= 14, "{} secrets given", given.len());
    assert!(
        given.iter().all(|secret| secret.len() >= 12),
        "a short secret would match anything: {given:?}"
    );
    assert!(
        links.len() >= 4 && links.iter().all(|id| id.len() >= 8),
        "control: both providers' items were linked: {links:?}"
    );
    let google = world.google.as_ref().expect("a google");
    assert_eq!(
        google.of(nota_sim::connect::google::Route::Revoke).len(),
        1,
        "control: Google's sign-in was taken back, once"
    );
    let evidence = evidence(&world);
    let lines = wires(&world).join("\n");
    for kind in ["google", "microsoft", "caldav"] {
        assert!(lines.contains(&format!("k={kind}")), "control: {kind}");
    }
    let found = leaks_with(&evidence, &given);
    assert!(found.is_empty(), "{}", found.join("\n"));
}
