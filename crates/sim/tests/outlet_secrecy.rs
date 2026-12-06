// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! The secrecy sweep of the outlet in the whole device: sessions and page events run with a **marked
//! token** and a **URL with a marked path and query**, and with marked event and command content.
//! Then everything the device says is searched:
//!
//! * every `Debug` form of what the sim recorded (the effects, events, changes, page answers and the
//!   views; the `trace` build and the panic hook print those) and the log line the platform makes of
//!   every request (`LogLine`, built the way `nota_platform::outlet` builds it) hold neither the
//!   token, nor the URL's path or query, nor any content;
//! * the screen holds neither the token nor the URL;
//! * no card file holds the token or the URL, and content is only in the files that are listed here
//!   as the places where it lives (the outbox, the journal and its derived files, transcripts, the
//!   organising states).
//!
//! The same markers are looked for in the pages in `nota_web` (`routes/outlet/secrecy_tests.rs`) and
//! in the source of the log calls in `nota-core/tests/outlet_secrecy.rs`. Cases are added to these
//! files: a new secret is a new entry of [`SECRETS`], new content a new entry of [`CONTENT`], a new
//! scenario a new function that ends in [`sweep`].

mod common;

use std::fmt::Debug;

use common::org::{event_op, memo_op, seed, task_op};
use common::outlet::{form, outlet_device_with, started, web_on_home};
use common::{id, record, recording_bytes};
use nota_core::auth::{make_token, token_hash, PasswordHash, Tokens};
use nota_core::outlet::answer::LogLine;
use nota_core::outlet::settings::{OutletForm, OutletUrl};
use nota_core::outlet::wire::CommandBatch;
use nota_core::params::{P_OUT_MAX, P_TX_JOIN_COOLDOWN};
use nota_core::settings::{Secret, SettingsChange};
use nota_core::web::{Ticket, WebEvent};
use nota_core::Millis;
use nota_sim::model::draft;
use nota_sim::{card_with, ms, Failure, OutletOutcome, OutletSaid, Reply, Said, Slot, World};
use nota_storage::{agenda, outbox, transcript, MemVfs};
use serde_json::json;

/// The token, and the URL whose path and query carry their own marks.
const TOKEN: &str = "tok-MARKTOKEN-7f3a91c2";
const URL: &str = "https://n8n.example.com/hook-MARKPATH-5d2e/in?key=MARKQUERY-88b1&x=1";

/// What must be in no log line, no `Debug` form, no page and no card file at all.
const SECRETS: [&str; 5] = [
    TOKEN,
    "MARKTOKEN",
    "MARKPATH",
    "MARKQUERY",
    "/in?key", // the URL's tail in any encoding that keeps the separators
];

/// The page password the device holds, a token and their hashes: the password, its mark, the token
/// and its body, the hashes in hex (either case) and as the first bytes of a `Debug` list. They are
/// in no log, `Debug` form, frame or card file.
const PASSWORD: &str = "MARKPW-3b9e correct horse";
const SALT: [u8; 16] = [5; 16];

fn password_hash() -> PasswordHash {
    PasswordHash::new(PASSWORD, SALT, 3).expect("a password")
}

fn api_token() -> String {
    make_token([7; 20])
}

fn api_tokens() -> Tokens {
    let mut tokens = Tokens::new();
    tokens
        .add("laptop", token_hash(&api_token()), 1_000)
        .expect("a token");
    tokens
}

fn auth_secrets() -> Vec<String> {
    let token = api_token();
    let stored = password_hash().encode();
    let mut found = vec![
        PASSWORD.to_owned(),
        "MARKPW".to_owned(),
        token[5..].to_owned(),
        token.clone(),
    ];
    let digest = token_hash(&token);
    for bytes in [&digest[..], &stored[..], &stored[5..21], &stored[21..]] {
        let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        found.push(hex.to_uppercase());
        found.push(hex);
        let list: Vec<String> = bytes.iter().take(6).map(u8::to_string).collect();
        found.push(list.join(", "));
    }
    found
}

/// Every secret, the outlet's and the page's.
fn secrets() -> Vec<String> {
    SECRETS
        .iter()
        .map(|s| (*s).to_owned())
        .chain(auth_secrets())
        .collect()
}

/// What the user's data is made of: event content (a title, a transcript) and command content.
/// It is in the outbox, the journal and their kin, never in a log line or a `Debug` form.
const TRANSCRIPT: &str = "TRANSMARK-ab12 remember the dentist";
const TITLE: &str = "TITLEMARK-cd34";
const SEEDED: &str = "SEEDMARK-90aa";
const COMMAND: &str = "CMDMARK-ef56";
const CONTENT: [&str; 4] = ["TRANSMARK", "TITLEMARK", "SEEDMARK", "CMDMARK"];

/// The card files that may hold content, because that is what they are for (the rule is about logs): the outbox and its state, the master copy's
/// journal, snapshot, image and derived index (and their temporary files), the organising states and answers of the memos (`.ORG`, `.OGS`) and the
/// transcripts (`.TXT`) and `UNDO.JSL` (item rows: the before-rows of a command's changes). `STATS.JSN` (counts only) joins the list when the file
/// exists.
const CONTENT_FILES: [&str; 14] = [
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

fn allowed_content(path: &str) -> bool {
    CONTENT_FILES.contains(&path)
        || path.starts_with(agenda::ORG_DIR)
        || path.ends_with(".ORG")
        || path.ends_with(".OGS")
        // a memo's transcript (`R0000001.TXT`), not the field log's `TELEM.TXT`
        || path
            .rsplit('/')
            .next()
            .is_some_and(|name| name.starts_with('R') && name.ends_with(".TXT"))
}

// --- the evidence -----------------------------------------------------------------------------

/// What one scenario left to look at.
struct Evidence {
    /// `(what, text)` of everything that is a log or a printed form: no secret, no content.
    logs: Vec<(String, String)>,
    /// What is on the screen: no secret (content is what the screen is for).
    screens: Vec<(String, String)>,
    /// `(path, bytes)` of every file on the card, as written and as synced.
    files: Vec<(String, Vec<u8>)>,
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

/// The line the platform logs for the request the fake saw (`nota_platform::outlet::line`).
fn log_line(seen: &nota_sim::OutletSeen) -> LogLine {
    let status = match &seen.outcome {
        OutletOutcome::Http(http) => http.status,
        OutletOutcome::Failed(_) => 0,
    };
    let class = match seen.slot {
        Slot::Audio(_) => seen.outcome.classified_audio().class(),
        _ => seen.outcome.classified().class(),
    };
    let took = Millis::from_secs(1);
    match seen.slot {
        Slot::Delivery => LogLine::Deliver {
            events: u32::try_from(seen.event_ids().len()).unwrap_or(u32::MAX),
            bytes: seen.bytes,
            status,
            class,
            took,
        },
        Slot::Pull => LogLine::Pull { commands: 0 },
        Slot::Test => LogLine::Test { status, class },
        Slot::Audio(memo) => LogLine::Audio {
            memo,
            bytes: seen.bytes,
            status,
            class,
            took,
        },
    }
}

fn evidence(world: &World) -> Evidence {
    let mut logs = Vec::new();
    logs.extend(printed("effect", &world.effects.items()));
    logs.extend(printed("event", &world.events.items()));
    logs.extend(printed("change", &world.changes.items()));
    logs.extend(printed("reply", &world.replies.items()));
    let views = (
        world.app.outlet_status(),
        world.app.outlet_test(),
        world.app.outlet_existing(),
        world.app.outlet_waiting(),
    );
    logs.extend(printed("view", &[views]));
    for (i, seen) in world.outlet.requests().iter().enumerate() {
        logs.push((format!("log line {i}"), log_line(seen).to_string()));
    }
    let screens = printed("frame", &world.frames.items());
    let files = world
        .card()
        .snapshot()
        .files
        .into_iter()
        .flat_map(|(path, live, synced)| [(path.clone(), live), (path, synced)])
        .collect();
    Evidence {
        logs,
        screens,
        files,
    }
}

/// Every place a secret or content is where it must not be.
fn leaks(evidence: &Evidence) -> Vec<String> {
    let mut found = Vec::new();
    let secrets = secrets();
    for (what, text) in &evidence.logs {
        for piece in secrets.iter().map(String::as_str).chain(CONTENT) {
            if text.contains(piece) {
                found.push(format!("{what} shows {piece:?}: {}", cut(text, piece)));
            }
        }
    }
    for (what, text) in &evidence.screens {
        for piece in secrets.iter().map(String::as_str) {
            if text.contains(piece) {
                found.push(format!("the screen ({what}) shows {piece:?}"));
            }
        }
    }
    for (path, bytes) in &evidence.files {
        let text = String::from_utf8_lossy(bytes);
        for piece in secrets.iter().map(String::as_str) {
            if text.contains(piece) {
                found.push(format!("the card file {path} holds {piece:?}"));
            }
        }
        if !allowed_content(path) {
            for piece in CONTENT {
                if text.contains(piece) {
                    found.push(format!("the card file {path} holds {piece:?}"));
                }
            }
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

/// The sweep every scenario ends on.
fn sweep(world: &World) {
    let evidence = evidence(world);
    let looked_at = |piece: &str| evidence.logs.iter().any(|(_, text)| text.contains(piece));
    assert!(
        looked_at("Outlet("),
        "control: the outlet's orders and events were printed"
    );
    assert!(!evidence.files.is_empty() && !evidence.screens.is_empty());
    let found = leaks(&evidence);
    assert!(found.is_empty(), "{}", found.join("\n"));
}

/// The sweep finds what it looks for, in each of the places it looks (a sweep that cannot fail
/// proves nothing).
#[test]
fn the_sweep_finds_a_secret_or_content_wherever_it_looks() {
    let clean = || Evidence {
        logs: vec![(
            "a log".to_owned(),
            "Out k=test st=200 cls=delivered".to_owned(),
        )],
        screens: vec![("a frame".to_owned(), format!("{TITLE} is on the screen"))],
        files: vec![
            (outbox::OUTBOX_PATH.to_owned(), TITLE.as_bytes().to_vec()),
            (
                nota_core::card_path!("LOG/X.LOG").to_owned(),
                b"nothing".to_vec(),
            ),
        ],
    };
    assert!(
        leaks(&clean()).is_empty(),
        "content is for the screen and the outbox"
    );
    // the number of pieces of `SECRETS` or `CONTENT` found in what was added
    let found = |edit: &dyn Fn(&mut Evidence)| {
        let mut e = clean();
        edit(&mut e);
        leaks(&e).len()
    };
    let url_pieces = 3; // MARKPATH, MARKQUERY and "/in?key"
    let log = |text: &str| (("a line".to_owned()), text.to_owned());
    assert_eq!(
        found(&|e| e.logs.push(log(&format!("Out to {URL}")))),
        url_pieces
    );
    assert_eq!(
        found(&|e| e.logs.push(log(TOKEN))),
        2,
        "TOKEN and MARKTOKEN"
    );
    assert_eq!(found(&|e| e.logs.push(log(COMMAND))), 1, "content in a log");
    assert_eq!(found(&|e| e.screens.push(log(URL))), url_pieces);
    assert_eq!(found(&|e| e.screens.push(log(TOKEN))), 2);
    let file = |path: &str, text: &str| (path.to_owned(), text.as_bytes().to_vec());
    assert_eq!(
        found(&|e| e
            .files
            .push(file(nota_core::card_path!("LOG/RUN.LOG"), URL))),
        url_pieces
    );
    assert_eq!(
        found(&|e| e.files.push(file(outbox::OUTBOX_PATH, URL))),
        url_pieces,
        "the URL is in no file, the outbox's included"
    );
    assert_eq!(found(&|e| e.files.push(file(outbox::STATE_PATH, TOKEN))), 2);
    assert_eq!(
        found(&|e| e
            .files
            .push(file(nota_core::card_path!("LOG/RUN.LOG"), SEEDED))),
        1,
        "content in a file that is not on the list"
    );
}

// --- the devices ----------------------------------------------------------------------------

fn marked_form() -> OutletForm {
    OutletForm {
        url: Some(OutletUrl::parse(URL).expect("a URL")),
        ..form()
    }
}

/// A started device with the marked URL and token; `transcribe` and `organise` as asked.
fn device(card: MemVfs, transcribe: bool, organise: bool, outlet: &OutletForm) -> World {
    let world = outlet_device_with(card, transcribe, organise, outlet);
    world.settings.clone().with_outlet_token(TOKEN);
    started(world)
}

fn seeded_card(recordings: &[(u32, u64)]) -> MemVfs {
    let mut card = card_with(recordings);
    seed(
        &mut card,
        [
            task_op(1, SEEDED, None),
            event_op(1, "Standup", "2026-11-03", "09:00", 30),
        ],
    );
    card
}

/// Memo `n` is said, understood and organised, with the marked words.
fn script_memo(world: &mut World, n: u32) {
    world
        .service
        .script(id(n), [Reply::Text(TRANSCRIPT.to_owned())]);
    world.model.script(
        id(n),
        1,
        [Said::Round1(nota_core::organise::schema::Round1 {
            tasks: vec![draft::task(TITLE)],
            ..draft::round1(TITLE)
        })],
    );
}

fn batch(items: serde_json::Value) -> CommandBatch {
    serde_json::from_value(json!({ "batch": "b-1", "items": items })).expect("a batch")
}

// --- the scenarios ----------------------------------------------------------------------------

#[test]
fn a_delivery_after_transcribing_and_organising_leaks_nothing() {
    let mut world = device(seeded_card(&[]), true, true, &marked_form());
    script_memo(&mut world, 1);
    record(&mut world, 5);
    world.run_for(ms(120_000));
    let sent: Vec<String> = world
        .outlet
        .requests()
        .iter()
        .map(|r| r.body.clone())
        .collect();
    assert!(!sent.is_empty(), "the session delivered");
    assert!(
        sent.iter()
            .any(|body| body.contains(TRANSCRIPT) && body.contains(TITLE)),
        "control: the content went to the n8n, where it belongs"
    );
    let lines = evidence(&world).logs;
    assert!(lines
        .iter()
        .any(|(what, text)| what.starts_with("log line") && text.starts_with("Out k=deliver")));
    sweep(&world);
}

#[test]
fn a_pull_with_commands_leaks_nothing() {
    let mut on = marked_form();
    on.pull = true;
    let mut world = device(seeded_card(&[]), false, false, &on);
    world.outlet.script(
        Slot::Delivery,
        [batch(json!([
            { "op": "create", "item": "task", "ref": "vk:9", "fields": { "title": COMMAND } },
            { "op": "done", "item": "task", "target": { "ref": "vk:404" } },
            { "op": "frobnicate", "item": "task" },
        ]))],
    );
    record(&mut world, 3);
    world.run_for(ms(120_000));
    world.run_for(P_TX_JOIN_COOLDOWN);
    record(&mut world, 3);
    world.run_for(ms(120_000));
    let bodies: String = world
        .outlet
        .requests()
        .iter()
        .map(|r| r.body.as_str())
        .collect();
    assert!(
        bodies.contains("command.result"),
        "control: the results were reported"
    );
    assert!(
        common::org::task_named(&world, COMMAND).is_some(),
        "control: the command made its task"
    );
    sweep(&world);
}

#[test]
fn a_refused_token_and_a_send_test_leak_nothing() {
    let mut world = device(seeded_card(&[]), false, false, &marked_form());
    world
        .outlet
        .script(Slot::Delivery, [OutletSaid::Status(401)]);
    record(&mut world, 3);
    world.run_for(ms(60_000));
    web_on_home(&mut world);
    world
        .outlet
        .script(Slot::Test, [OutletSaid::Status(403), OutletSaid::Ok]);
    for n in [1, 2] {
        world.request(WebEvent::OutletTest {
            ticket: Ticket::new(n),
        });
        world.run_for(ms(15_000));
        assert!(world.reply_to(Ticket::new(n)).is_some());
    }
    assert_eq!(world.outlet.requests_of(Slot::Test).len(), 2);
    sweep(&world);
}

#[test]
fn a_dropped_answer_and_a_lost_connection_leak_nothing() {
    let mut world = device(seeded_card(&[]), false, false, &marked_form());
    world.outlet.script(
        Slot::Delivery,
        [OutletSaid::Dropped, OutletSaid::Fail(Failure::Tls)],
    );
    record(&mut world, 3);
    world.run_for(ms(300_000));
    assert!(
        world.outlet.requests().len() >= 3,
        "control: it tried again"
    );
    sweep(&world);
}

#[test]
fn an_audio_upload_leaks_nothing() {
    let on = OutletForm {
        audio: true,
        ..marked_form()
    };
    let mut world = device(seeded_card(&[]), false, false, &on);
    world
        .outlet
        .script(Slot::Audio(id(1)), [OutletSaid::Status(500)]);
    record(&mut world, 5);
    world.run_for(ms(300_000));
    assert!(!world.outlet.audio().is_empty(), "control: the audio went");
    sweep(&world);
}

#[test]
fn send_existing_data_and_a_gap_leak_nothing() {
    let over = P_OUT_MAX.events + 20;
    let recordings: Vec<(u32, u64)> = (1..=over).map(|n| (n, 2)).collect();
    let mut card = seeded_card(&recordings);
    seed(&mut card, [memo_op(over, &[(2, TITLE)], &[])]);
    transcript::write_transcript(&mut card, id(over), TRANSCRIPT).expect("a transcript");
    let mut world = device(card, false, false, &marked_form());
    web_on_home(&mut world);
    let view = world.app.outlet_existing();
    world.request(WebEvent::OutletExisting {
        ticket: Ticket::new(1),
        lines: view.counts.lines(),
        audio: false,
    });
    world.run_for(ms(120_000));
    assert!(world.reply_to(Ticket::new(1)).is_some());
    assert!(
        matches!(
            world.app.outlet_status().note,
            nota_core::outlet::state::Note::Gap(_)
        ),
        "control: the cap dropped the oldest lines into a gap"
    );
    sweep(&world);
}

#[test]
fn the_pages_saves_leak_nothing() {
    let mut world = device(
        seeded_card(&[(1, recording_bytes(3))]),
        false,
        false,
        &marked_form(),
    );
    let other = OutletForm {
        url: Some(
            OutletUrl::parse("https://n8n.example.net/other-MARKPATH-1/z?key=MARKQUERY-2").unwrap(),
        ),
        ..marked_form()
    };
    let steps = [
        WebEvent::Settings {
            ticket: Ticket::new(1),
            change: SettingsChange::Outlet(other),
        },
        WebEvent::Settings {
            ticket: Ticket::new(2),
            change: SettingsChange::SetOutletToken(Secret::new(TOKEN.to_owned())),
        },
        WebEvent::Settings {
            ticket: Ticket::new(3),
            change: SettingsChange::Outlet(marked_form()),
        },
        WebEvent::OutletClear {
            ticket: Ticket::new(4),
        },
        WebEvent::Settings {
            ticket: Ticket::new(5),
            change: SettingsChange::RemoveOutletToken,
        },
        WebEvent::Settings {
            ticket: Ticket::new(6),
            change: SettingsChange::SetOutletToken(Secret::new(TOKEN.to_owned())),
        },
    ];
    for event in steps {
        world.request(event);
        world.run_for(ms(2_000));
    }
    assert_eq!(world.replies.items().len(), 6);
    let printed_token = evidence(&world)
        .logs
        .iter()
        .any(|(_, text)| text.contains("***"));
    assert!(printed_token, "control: the token was printed, hidden");
    sweep(&world);
}

// --- the page password and the API tokens --------------------------------------

fn saved(world: &mut World, n: u32, change: SettingsChange) {
    world.request(WebEvent::Settings {
        ticket: Ticket::new(n),
        change,
    });
    world.run_for(ms(2_000));
    assert_eq!(
        world.reply_to(Ticket::new(n)),
        Some(nota_core::web::WebReply::Saved),
        "control: change {n} was saved"
    );
}

#[test]
fn the_pages_password_and_token_saves_leak_nothing() {
    let mut world = device(
        seeded_card(&[(1, recording_bytes(3))]),
        false,
        false,
        &marked_form(),
    );
    let other = PasswordHash::new("MARKNEW-71d4 other phrase", [6; 16], 3).expect("a password");
    saved(&mut world, 1, SettingsChange::SetPassword(password_hash()));
    saved(&mut world, 2, SettingsChange::ApiTokens(api_tokens()));
    saved(&mut world, 3, SettingsChange::SetPassword(other));
    saved(&mut world, 4, SettingsChange::ApiTokens(Tokens::new()));
    saved(&mut world, 5, SettingsChange::RemovePassword);
    saved(&mut world, 6, SettingsChange::SetPassword(password_hash()));
    saved(&mut world, 7, SettingsChange::ApiTokens(api_tokens()));
    let lines = evidence(&world).logs;
    for printed in ["PasswordHash(<hidden>)", "Tokens("] {
        assert!(
            lines.iter().any(|(_, text)| text.contains(printed)),
            "control: {printed} was printed, hidden"
        );
    }
    sweep(&world);
}

#[test]
fn a_device_that_boots_with_a_password_and_tokens_leaks_nothing() {
    let world = outlet_device_with(
        seeded_card(&[(1, recording_bytes(3))]),
        false,
        false,
        &marked_form(),
    );
    world
        .settings
        .clone()
        .with_outlet_token(TOKEN)
        .with_password_hash(&password_hash())
        .with_api_tokens(&api_tokens());
    let mut world = started(world);
    web_on_home(&mut world);
    world.run_for(ms(10_000));
    record(&mut world, 3);
    world.run_for(ms(60_000));
    assert!(
        world.settings.stored_pwh().is_some() && world.settings.stored_apitok().is_some(),
        "control: the device holds both keys"
    );
    sweep(&world);
}

/// The detector finds the page's secrets in each place it looks.
#[test]
fn the_sweep_finds_the_password_the_token_and_their_hashes_wherever_it_looks() {
    let evidence_with = |log: &str, screen: &str, file: &[u8]| Evidence {
        logs: vec![("a log".to_owned(), log.to_owned())],
        screens: vec![("a frame".to_owned(), screen.to_owned())],
        files: vec![(
            nota_core::card_path!("LOG/RUN.LOG").to_owned(),
            file.to_vec(),
        )],
    };
    assert!(leaks(&evidence_with("fine", "fine", b"fine")).is_empty());
    let stored = password_hash().encode();
    let hex: String = stored[21..].iter().map(|b| format!("{b:02x}")).collect();
    let digest_list: Vec<String> = token_hash(&api_token())
        .iter()
        .take(6)
        .map(u8::to_string)
        .collect();
    for secret in [
        PASSWORD.to_owned(),
        api_token(),
        hex.clone(),
        hex.to_uppercase(),
        digest_list.join(", "),
    ] {
        assert!(
            !leaks(&evidence_with(&secret, "", b"")).is_empty(),
            "a log: {secret}"
        );
        assert!(
            !leaks(&evidence_with("", &secret, b"")).is_empty(),
            "a frame: {secret}"
        );
        assert!(
            !leaks(&evidence_with("", "", secret.as_bytes())).is_empty(),
            "a file: {secret}"
        );
    }
}
