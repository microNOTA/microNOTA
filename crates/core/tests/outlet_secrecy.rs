// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! The secrecy sweep of the outlet, the part that needs no device, beside `key_secrecy.rs` (the same rule for the
//! API key, which this file repeats for the outlet's token):
//!
//! * no `Debug` form of the settings, the form, the stored entries, the events, effects and requests
//!   that can carry the token, the URL or event or command content shows any of it;
//! * the log line (`LogLine`) is numbers and words, whatever the class;
//! * no logging call in the source of the outlet's code has an argument that names the URL, the
//!   token, a body or content (a scan of the source, with a justified allow-list).
//!
//! The sessions, the pages and the card are swept in `nota-sim/tests/outlet_secrecy.rs` and in
//! `nota_web` (`routes/outlet/secrecy_tests.rs`), with the same markers.
//!
//! The sweep also covers the password, tokens, API and MCP; `ALLOWED` lists,
//! with reasons, the logging calls that name a banned word.

use std::fmt::Debug;
use std::fs;
use std::path::{Path, PathBuf};

use nota_core::auth::{
    make_token, token_hash, Auth, Lockout, PasswordHash, Sessions, Tokens, COOKIE_BYTES,
};
use nota_core::outlet::answer::{Answer, Class, LogLine, Problem};
use nota_core::outlet::phase::{AudioRequest, Body, Reply, Request, Sent};
use nota_core::outlet::settings::{
    validate_token, OutletForm, OutletSettings, OutletUrl, StoredOutlet,
};
use nota_core::outlet::wire::{Event, PullAnswer};
use nota_core::settings::SettingsChange;
use nota_core::time::Millis;
use nota_core::web::{Ticket, WebEvent};
use nota_core::{Effect, Event as AppEvent, RecordingId};

const TOKEN: &str = "tok-MARKTOKEN-7f3a91c2";
const URL: &str = "https://n8n.example.com/hook-MARKPATH-5d2e/in?key=MARKQUERY-88b1&x=1";
const TRANSCRIPT: &str = "TRANSMARK-ab12 remember the dentist";
const TITLE: &str = "TITLEMARK-cd34";
const COMMAND: &str = "CMDMARK-ef56";

/// What no `Debug` form may show (the secrets and the content), as pieces: the token whole and in
/// parts, the URL's path and query.
const PIECES: [&str; 9] = [
    TOKEN,
    "MARKTOKEN",
    "MARKPATH",
    "MARKQUERY",
    "/in?key",
    "TRANSMARK",
    "TITLEMARK",
    "CMDMARK",
    "7f3a91c2",
];

fn assert_hidden(what: &str, value: &impl Debug) {
    for text in [format!("{value:?}"), format!("{value:#?}")] {
        for piece in PIECES {
            assert!(!text.contains(piece), "{what} shows {piece:?}: {text}");
        }
    }
}

fn form() -> OutletForm {
    OutletForm {
        on: true,
        url: Some(OutletUrl::parse(URL).expect("a URL")),
        ..OutletForm::DEFAULT
    }
}

fn token() -> nota_core::settings::Secret<String> {
    validate_token(TOKEN).expect("a token")
}

/// An example of the published format with its content replaced by the marked words.
fn example(name: &str, content: &str, mark: &str) -> String {
    let path = repo().join("docs/outlet/examples").join(name);
    let text = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    assert!(text.contains(content), "{name} holds {content:?}");
    text.replace(content, mark)
}

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
fn nothing_that_carries_the_token_or_the_url_prints_them() {
    let set_token = SettingsChange::SetOutletToken(token());
    let save = SettingsChange::Outlet(form());
    let web = |change: SettingsChange| WebEvent::Settings {
        ticket: Ticket::new(7),
        change,
    };
    assert_hidden("the token change", &set_token);
    assert_hidden("the form change", &save);
    for change in [set_token.clone(), save.clone()] {
        assert_hidden("the web event", &web(change.clone()));
        assert_hidden("the event", &AppEvent::Web(web(change.clone())));
        assert_hidden("the effect", &Effect::PersistSettings(change.clone()));
        assert_hidden(
            "a list of them",
            &vec![
                AppEvent::Web(web(change.clone())),
                AppEvent::Web(web(change)),
            ],
        );
    }
    assert!(
        format!("{set_token:?}").contains("***"),
        "the token is hidden, not missing"
    );
    assert_hidden("the token", &token());
    assert_hidden("the form", &form());
    assert_hidden("the url", &OutletUrl::parse(URL).unwrap());
    assert_hidden(
        "the settings",
        &OutletSettings {
            form: form(),
            token_set: true,
        },
    );
    assert_hidden("the stored entries", &StoredOutlet::of(&form()));
    assert_hidden(
        "the stored entries as read",
        &StoredOutlet::of(&form()).read(true),
    );
}

#[test]
fn nothing_that_carries_a_body_prints_it() {
    let bytes = format!("{URL} {TOKEN} {TRANSCRIPT} {TITLE} {COMMAND}").into_bytes();
    let body = Body::new(bytes);
    let memo = RecordingId::new(3).unwrap_or(RecordingId::FIRST);
    let request = Request {
        body: body.clone(),
        events: 4,
        pull: true,
    };
    let audio = AudioRequest {
        id: memo,
        meta: body.clone(),
    };
    assert_hidden("the body", &body);
    assert!(
        format!("{body:?}").contains(" B)"),
        "the body names its size"
    );
    assert_hidden("the request", &request);
    assert_hidden("the audio request", &audio);

    let answer =
        PullAnswer::read(example("pull_answer.every-op.json", "Call Anna", COMMAND).as_bytes())
            .expect("a readable answer")
            .expect("commands");
    assert_hidden("the pull answer", &answer);
    let delivered = Answer::Delivered(Some(answer.commands));
    assert_hidden("the answer", &delivered);
    let reply = Reply {
        sent: Sent::Pull,
        answer: delivered,
        status: Some(200),
    };
    assert_hidden("the reply", &reply);
    assert_hidden(
        "the tx event",
        &nota_core::app::TxEvent::Outlet(reply.clone()),
    );
    assert_hidden(
        "a tx command",
        &nota_core::transcribe::session::TxCmd::Deliver(request),
    );
    assert_hidden(
        "a tx audio command",
        &nota_core::transcribe::session::TxCmd::Audio(audio),
    );
    assert_hidden(
        "an app event",
        &AppEvent::Tx(nota_core::app::TxEvent::Outlet(reply)),
    );
}

#[test]
fn nothing_that_carries_event_content_prints_it() {
    let task: Event = serde_json::from_str(&example(
        "event.task-changed.json",
        "Send the invoice",
        TITLE,
    ))
    .expect("an event");
    let memo: Event = serde_json::from_str(&example(
        "event.memo-transcribed.json",
        "Call the plumber about the leak on Thursday, and remind me to send the invoice on Friday.",
        TRANSCRIPT,
    ))
    .expect("an event");
    assert_hidden("a task event", &task);
    assert_hidden("a memo event", &memo);
    // the control: the content is really in them
    for (event, mark) in [(&task, TITLE), (&memo, TRANSCRIPT)] {
        let json = serde_json::to_string(event).expect("JSON");
        assert!(json.contains(mark), "{mark} is in the event: {json}");
    }
}

/// The log line is numbers and words. Every class and every problem makes a line of at
/// most the platform's limit, in ASCII, whose only words are the fixed ones.
#[test]
fn the_log_line_is_numbers_and_fixed_words_for_every_class() {
    let classes: Vec<Class> = [Class::Delivered, Class::TryAgain]
        .into_iter()
        .chain(Problem::ALL.map(Class::Problem))
        .collect();
    let memo = RecordingId::new(123).unwrap_or(RecordingId::FIRST);
    let took = Millis::from_secs(14);
    let mut lines = vec![LogLine::Pull { commands: u32::MAX }];
    for class in classes {
        lines.push(LogLine::Deliver {
            events: u32::MAX,
            bytes: u64::MAX,
            status: u16::MAX,
            class,
            took,
        });
        lines.push(LogLine::Audio {
            memo,
            bytes: u64::MAX,
            status: u16::MAX,
            class,
            took,
        });
        lines.push(LogLine::Test {
            status: u16::MAX,
            class,
        });
    }
    let words = [
        "Out",
        "deliver",
        "pull",
        "audio",
        "test",
        "delivered",
        "try-again",
        "token",
        "not-found",
        "certificate",
        "too-large",
        "unreadable",
    ];
    for line in lines {
        let text = line.to_string();
        assert!(text.is_ascii() && text.len() <= 120, "{text}");
        for field in text.split(' ') {
            let value = field.split_once('=').map_or(field, |(key, value)| {
                assert!(
                    words.contains(&key)
                        || ["k", "n", "b", "st", "cls", "t", "id", "cmds"].contains(&key),
                    "{text}"
                );
                value
            });
            let numeric = value
                .chars()
                .all(|c| c.is_ascii_digit() || matches!(c, '.' | 's' | 'K' | 'M' | 'G'));
            assert!(numeric || words.contains(&value), "{value:?} in {text}");
        }
    }
}

// --- the password, the API tokens and the session ----------------------------

const PASSWORD: &str = "MARKPW-3b9e correct horse";
const SALT: [u8; 16] = [5; 16];

/// What no `Debug` form of the password, the tokens or the session shows: the password and its
/// mark, the token, and the hashes in hex (either case) and as the first bytes of a `Debug` list.
fn auth_pieces() -> Vec<String> {
    let token = make_token([7; 20]);
    let stored = hash().encode();
    let mut pieces = vec![
        PASSWORD.to_owned(),
        "MARKPW".to_owned(),
        token.clone(),
        token["nota_".len()..].to_owned(),
        COOKIE.to_owned(),
    ];
    let digest = token_hash(&token);
    for bytes in [&digest[..], &stored[..], &stored[5..21], &stored[21..]] {
        let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        pieces.push(hex.to_uppercase());
        pieces.push(hex);
        let list: Vec<String> = bytes.iter().take(6).map(u8::to_string).collect();
        pieces.push(list.join(", "));
    }
    pieces
}

const COOKIE: &str = "0a1b2c3d4e5f60718293a4b5c6d7e8f9";

fn hash() -> PasswordHash {
    PasswordHash::new(PASSWORD, SALT, 3).expect("a password")
}

fn tokens() -> Tokens {
    let mut tokens = Tokens::new();
    tokens
        .add("laptop", token_hash(&make_token([7; 20])), 1_000)
        .expect("a token");
    tokens
}

fn assert_auth_hidden(what: &str, value: &impl Debug) {
    for text in [format!("{value:?}"), format!("{value:#?}")] {
        for piece in auth_pieces() {
            assert!(!text.contains(&piece), "{what} shows {piece:?}: {text}");
        }
    }
}

#[test]
fn nothing_that_carries_the_password_a_token_or_a_session_prints_them() {
    let set = SettingsChange::SetPassword(hash());
    let save = SettingsChange::ApiTokens(tokens());
    let web = |change: SettingsChange| WebEvent::Settings {
        ticket: Ticket::new(7),
        change,
    };
    assert_auth_hidden("the hash", &hash());
    assert_auth_hidden("the tokens", &tokens());
    assert_auth_hidden("a token", &tokens().list().to_vec());
    let mut sessions = Sessions::new();
    let cookie = sessions.open([0x0a; COOKIE_BYTES], Millis::new(5));
    assert_auth_hidden("the sessions", &sessions);
    assert!(
        !format!("{sessions:?}").contains(&cookie),
        "the cookie ({cookie}) is not printed"
    );
    assert_auth_hidden("the lockout", &Lockout::default());
    assert_auth_hidden("the state", &Auth::new(Some(hash()), tokens()));
    assert_auth_hidden("the state with nothing", &Auth::default());
    for change in [set, save, SettingsChange::RemovePassword] {
        assert_auth_hidden("the change", &change);
        assert_auth_hidden("the web event", &web(change.clone()));
        assert_auth_hidden("the event", &AppEvent::Web(web(change.clone())));
        assert_auth_hidden("the effect", &Effect::PersistSettings(change.clone()));
    }
    assert!(
        format!("{:?}", SettingsChange::SetPassword(hash())).contains("hidden"),
        "control: the hash is hidden, not missing"
    );
    // the control: the detector finds a piece that is printed
    let printed = format!("{} {}", PASSWORD, hex(&token_hash(&make_token([7; 20]))));
    assert!(auth_pieces()
        .iter()
        .any(|piece| printed.contains(piece.as_str())));
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

// --- the source of the logging calls ------------------------------------------------------------

/// The files whose logging calls are scanned: every place the outlet's code runs on the board or
/// builds what goes out, and the files of its pages. A file that does not exist fails the test, so a
/// moved file is not silently dropped from the scan.
const SCANNED: [&str; 18] = [
    "crates/platform/src/outlet.rs",
    "crates/platform/src/connect.rs",
    "crates/platform/src/settings/conn.rs",
    "crates/platform/src/https.rs",
    "crates/platform/src/settings.rs",
    "firmware/src/tx.rs",
    "firmware/src/tx/conn.rs",
    "firmware/src/store.rs",
    "firmware/src/executor.rs",
    "firmware/src/web.rs",
    "crates/web/src/backend/outlet.rs",
    "crates/core/src/app/outlet.rs",
    "crates/core/src/app/command.rs",
    "crates/core/src/app/existing.rs",
    "crates/core/src/transcribe/session/outlet.rs",
    "crates/core/src/app/conn_phase.rs",
    "crates/core/src/app/connect.rs",
    "crates/storage/src/conn.rs",
];
/// The connectors' files whose `format!` and `write!` are scanned as well: the request's log line is made there.
const BUILDING_FILES: [&str; 1] = ["connect/wire.rs"];
/// The directories scanned whole (their test files excluded).
const SCANNED_DIRS: [&str; 7] = [
    "crates/core/src/outlet",
    "crates/storage/src/outbox",
    // The password, tokens and sessions, and the whole web crate (the gate, the login,
    // the API and MCP: it has no logging macro, so a new one is read before it is listed)
    "crates/core/src/auth",
    "crates/web/src",
    // the connectors' code in the core and on the card (the platform's request path and keys are listed
    // in `SCANNED`; the `tx` thread's join the list when it exists, see `the_scan_reaches_the_connectors`)
    "crates/core/src/connect",
    "crates/core/src/app/conn_phase",
    "crates/core/src/transcribe/session",
];

/// The macros that print. `format!`, `write!` and `writeln!` are scanned too, in the files of the
/// outlet's own modules: a string built there can reach a log.
const LOGGING: [&str; 11] = [
    "error",
    "warn",
    "info",
    "debug",
    "trace",
    "println",
    "eprintln",
    "dbg",
    "assert",
    "assert_eq",
    "debug_assert",
];
const BUILDING: [&str; 4] = ["format", "write", "writeln", "panic"];

/// The words of an argument (an identifier, or a `{name}` inside a format string) that name the
/// URL, the token, a body or content. A name is split at `_`: `outlet_url` is `url`.
const BANNED: [&str; 34] = [
    "url",
    "uri",
    "token",
    "secret",
    "expose",
    "authorization",
    "bearer",
    "body",
    "target",
    "text",
    "title",
    "json",
    "query",
    "headers",
    "transcript",
    "content",
    "envelope",
    "payload",
    "entry",
    // The page password, the API tokens and the session
    "password",
    "pwh",
    "apitok",
    "cookie",
    "session",
    "hash",
    "salt",
    "passphrase",
    "nota_s",
    // the connectors: a link (the other side's id and address of an item), its version, a read's cursor, the sign-in's
    // codes (no log line holds any of them, only numbers and enumerated words)
    "href",
    "etag",
    "link",
    "cursor",
    "verifier",
    "refresh",
];

/// A call of a logging or building macro in the source.
#[derive(Debug)]
struct Call {
    file: String,
    line: usize,
    name: String,
    /// The banned words among its arguments.
    banned: Vec<String>,
    text: String,
}

/// The source without comments (blanked, so the line numbers hold); strings stay.
fn without_comments(src: &str) -> String {
    let b: Vec<char> = src.chars().collect();
    let mut out = String::with_capacity(src.len());
    let mut i = 0;
    while i < b.len() {
        match (b[i], b.get(i + 1)) {
            ('/', Some('/')) => {
                while i < b.len() && b[i] != '\n' {
                    out.push(' ');
                    i += 1;
                }
            }
            ('/', Some('*')) => {
                let mut depth = 0;
                while i < b.len() {
                    if b[i] == '/' && b.get(i + 1) == Some(&'*') {
                        depth += 1;
                        out.push_str("  ");
                        i += 2;
                    } else if b[i] == '*' && b.get(i + 1) == Some(&'/') {
                        depth -= 1;
                        out.push_str("  ");
                        i += 2;
                        if depth == 0 {
                            break;
                        }
                    } else {
                        out.push(if b[i] == '\n' { '\n' } else { ' ' });
                        i += 1;
                    }
                }
            }
            ('"', _) => {
                let end = string_end(&b, i);
                out.extend(&b[i..end]);
                i = end;
            }
            ('\'', _) => {
                // a character literal ('x', '\n', '"') or a lifetime
                let close = if b.get(i + 1) == Some(&'\\') {
                    i + 3
                } else {
                    i + 2
                };
                if b.get(close) == Some(&'\'') {
                    out.extend(&b[i..=close]);
                    i = close + 1;
                } else {
                    out.push('\'');
                    i += 1;
                }
            }
            (c, _) => {
                out.push(c);
                i += 1;
            }
        }
    }
    out
}

/// The index after the string that starts at `start` (an ordinary string; a raw one is read as
/// ordinary, which is enough for this source).
fn string_end(b: &[char], start: usize) -> usize {
    let mut i = start + 1;
    while i < b.len() {
        match b[i] {
            '\\' => i += 2,
            '"' => return i + 1,
            _ => i += 1,
        }
    }
    b.len()
}

/// The words of `args`: identifiers outside strings, `{names}` inside them. Each comes with whether
/// it is only asked its size (`.len()`, `.is_empty()`, `.count()`), which tells nothing.
fn words(args: &str) -> Vec<(String, bool)> {
    let b: Vec<char> = args.chars().collect();
    let mut found = Vec::new();
    let mut i = 0;
    let ident = |c: char| c.is_alphanumeric() || c == '_';
    while i < b.len() {
        if b[i] == '"' {
            let end = string_end(&b, i);
            let inner: String = b[i + 1..end.saturating_sub(1).max(i + 1)].iter().collect();
            let mut rest = inner.as_str();
            while let Some(open) = rest.find('{') {
                rest = &rest[open + 1..];
                if let Some(stripped) = rest.strip_prefix('{') {
                    rest = stripped;
                    continue;
                }
                let name: String = rest
                    .chars()
                    .take_while(|c| ident(*c) || *c == '.')
                    .collect();
                for part in name.split('.') {
                    found.push((part.to_owned(), false));
                }
            }
            i = end;
        } else if ident(b[i]) && !b[i].is_ascii_digit() {
            let start = i;
            while i < b.len() && ident(b[i]) {
                i += 1;
            }
            let word: String = b[start..i].iter().collect();
            // `a.b.len()`: only the size of a thing is asked
            let chain: String = b[i..]
                .iter()
                .take_while(|c| ident(**c) || **c == '.')
                .collect();
            let size = ["len", "is_empty", "count"].iter().any(|accessor| {
                chain.ends_with(&format!(".{accessor}")) && b.get(i + chain.len()) == Some(&'(')
            });
            found.push((word, size));
        } else {
            i += 1;
        }
    }
    found
}

fn banned_words(args: &str) -> Vec<String> {
    words(args)
        .into_iter()
        .filter(|(word, size)| {
            !size
                && word
                    .to_lowercase()
                    .split('_')
                    .any(|part| BANNED.contains(&part))
        })
        .map(|(word, _)| word)
        .collect()
}

fn calls(file: &str, source: &str, names: &[&str]) -> Vec<Call> {
    let production = source.split("#[cfg(test)]").next().unwrap_or(source);
    let code = without_comments(production);
    let b: Vec<char> = code.chars().collect();
    let mut found = Vec::new();
    for (at, c) in b.iter().enumerate() {
        if *c != '!' {
            continue;
        }
        let name: String = b[..at]
            .iter()
            .rev()
            .take_while(|c| c.is_alphanumeric() || **c == '_')
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        let mut open = at + 1;
        while b.get(open).is_some_and(|c| c.is_whitespace()) {
            open += 1;
        }
        if !names.contains(&name.as_str()) || !matches!(b.get(open), Some('(' | '[' | '{')) {
            continue;
        }
        let mut depth = 0;
        let mut i = open;
        while i < b.len() {
            match b[i] {
                '"' => {
                    i = string_end(&b, i);
                    continue;
                }
                '(' | '[' | '{' => depth += 1,
                ')' | ']' | '}' => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                _ => {}
            }
            i += 1;
        }
        let args: String = b[open + 1..i.min(b.len())].iter().collect();
        found.push(Call {
            file: file.to_owned(),
            line: b[..at].iter().filter(|c| **c == '\n').count() + 1,
            banned: banned_words(&args),
            text: args.split_whitespace().collect::<Vec<_>>().join(" "),
            name,
        });
    }
    found
}

fn rust_files(dir: &Path, found: &mut Vec<PathBuf>) {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .map(|e| e.expect("an entry").path())
        .collect();
    entries.sort();
    for path in entries {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if path.is_dir() {
            if name != "tests" {
                rust_files(&path, found);
            }
        } else if name.ends_with(".rs") && name != "tests.rs" && !name.ends_with("_tests.rs") {
            found.push(path);
        }
    }
}

/// Every logging call, and every call that builds a string in the outlet's modules, of the scanned
/// files whose arguments name a banned word.
fn all_calls() -> Vec<Call> {
    let root = repo();
    let mut files: Vec<PathBuf> = SCANNED.iter().map(|f| root.join(f)).collect();
    for dir in SCANNED_DIRS {
        rust_files(&root.join(dir), &mut files);
    }
    let mut found = Vec::new();
    for path in files {
        let source = fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("a scanned file moved: {}: {e}", path.display()));
        let name = path
            .strip_prefix(&root)
            .unwrap_or(&path)
            .to_string_lossy()
            .into_owned();
        let building = name.contains("/outlet/")
            || name.contains("/outbox/")
            || BUILDING_FILES.iter().any(|f| name.ends_with(f));
        let names: Vec<&str> = if building {
            LOGGING.iter().chain(&BUILDING).copied().collect()
        } else {
            LOGGING.to_vec()
        };
        found.extend(calls(&name, &source, &names));
    }
    found
}

#[test]
fn the_scanner_reads_calls_the_way_the_rule_needs() {
    let src = r##"
        fn f(url: &str, token: &Secret) {
            log::warn!("tx: no outlet URL or token to read");
            log::info!("sent {} to {url}", 3);
            // log::info!("{token}") is a comment
            log::error!("x: {}", target.url.len());
            log::debug!("n={}", body.len());
            log::debug!("bad: {:?}", request.body);
            let _ = format!("{{token}} and {outlet_url:?}");
            println!("{}", "(" );
        }
        #[cfg(test)]
        mod tests { fn t() { log::info!("{token}"); } }
    "##;
    let all: Vec<&str> = LOGGING.iter().chain(&BUILDING).copied().collect();
    let found = calls("x.rs", src, &all);
    let named: Vec<(&str, &[String])> = found
        .iter()
        .map(|c| (c.name.as_str(), c.banned.as_slice()))
        .collect();
    assert_eq!(
        named,
        [
            ("warn", &[][..]),
            ("info", &["url".to_owned()][..]),
            ("error", &[][..]),
            ("debug", &[][..]),
            ("debug", &["body".to_owned()][..]),
            ("format", &["outlet_url".to_owned()][..]),
            ("println", &[][..]),
        ],
        "{found:#?}"
    );
}

/// The calls that name a banned word and are not a leak, each with the reason. A new call that
/// names one fails the test until it is read and listed here (or changed).
const ALLOWED: [(&str, &str, &str, &str); 6] = [
    (
        "crates/platform/src/outlet.rs",
        "debug_assert",
        "text.is_ascii()",
        "`text` is the `LogLine` just made, checked to be ASCII and short before it is logged",
    ),
    (
        "crates/core/src/outlet/audio.rs",
        "format",
        "token(file_name)",
        "`token` is the HTTP grammar's quoting of the audio part's file name (a memo's `R0000001.WAV`), not a secret",
    ),
    (
        "crates/core/src/outlet/line.rs",
        "format",
        "entry.kind.name()",
        "`entry` is the outbox line being sealed: its kind word and time are written into the line, not logged",
    ),
    (
        "crates/core/src/outlet/line.rs",
        "format",
        "entry.size",
        "the same line's size field",
    ),
    (
        "crates/core/src/auth/token.rs",
        "assert",
        "K_API_TOKEN_BITS % 40",
        "a compile-time check of a constant (base32 without padding), never a token",
    ),
    (
        "crates/core/src/auth/token.rs",
        "assert",
        "APITOK_MAX_LEN <= 240",
        "a compile-time check of the stored blob's length constant",
    ),
];

#[test]
fn no_logging_call_of_the_outlet_names_the_url_the_token_or_content() {
    let all = all_calls();
    // the control: the scan reaches the calls it is there for
    for (file, text) in [
        ("firmware/src/tx.rs", "tx: outlet request cancelled"),
        ("firmware/src/store.rs", "outbox not loaded"),
        ("crates/platform/src/https.rs", "https: {phase_name} failed"),
        ("crates/platform/src/outlet.rs", "text.is_ascii()"),
        ("crates/core/src/outlet/answer.rs", "Out k=deliver"),
        ("crates/core/src/outlet/http.rs", "microNOTA/{version}"),
    ] {
        assert!(
            all.iter().any(|c| c.file == file && c.text.contains(text)),
            "the scan finds {text:?} in {file}"
        );
    }
    let hits: Vec<&Call> = all.iter().filter(|c| !c.banned.is_empty()).collect();
    let unlisted: Vec<String> = hits
        .iter()
        .filter(|c| {
            !ALLOWED.iter().any(|(file, name, text, _)| {
                c.file.ends_with(file) && c.name == *name && c.text.contains(text)
            })
        })
        .map(|c| {
            format!(
                "{}:{} {}!({}) names {:?}",
                c.file, c.line, c.name, c.text, c.banned
            )
        })
        .collect();
    assert!(unlisted.is_empty(), "\n{}", unlisted.join("\n"));
}

/// The scan of the web crate reaches the files of the gate, the login, the API, MCP and the
/// password group (a moved file must not silently leave it), and none of them logs anything.
#[test]
fn the_scan_reaches_the_gate_the_api_and_mcp() {
    let root = repo();
    let mut files = Vec::new();
    rust_files(&root.join("crates/web/src"), &mut files);
    for wanted in [
        "gate.rs",
        "routes/api.rs",
        "routes/api/memos.rs",
        "routes/mcp.rs",
        "routes/password.rs",
        "pages/login.rs",
        "backend/auth.rs",
    ] {
        assert!(
            files.iter().any(|f| f.ends_with(wanted)),
            "{wanted} is scanned"
        );
    }
    let sources: Vec<String> = files
        .iter()
        .map(|f| fs::read_to_string(f).expect("a source"))
        .collect();
    assert!(
        sources
            .iter()
            .all(|s| !s.contains("log::") && !s.contains("eprintln!") && !s.contains("println!")),
        "the web crate prints nothing: a logging call there is reviewed first"
    );
}

/// The scan reaches the connectors' code (a moved directory must not silently leave it), including the one place their
/// log line is made, and finds no logging call there that names a banned word.
#[test]
fn the_scan_reaches_the_connectors() {
    let root = repo();
    for dir in ["crates/core/src/connect", "crates/core/src/app/conn_phase"] {
        let mut files = Vec::new();
        rust_files(&root.join(dir), &mut files);
        assert!(!files.is_empty(), "{dir} is scanned");
    }
    let all = all_calls();
    assert!(
        all.iter()
            .any(|c| c.file.ends_with("connect/wire.rs") && c.text.contains("Conn s={}")),
        "the connectors' log line is scanned as a built string"
    );
    let named: Vec<&Call> = all
        .iter()
        .filter(|c| {
            (c.file.contains("/connect/")
                || c.file.contains("conn_phase")
                || c.file.contains("storage/src/conn")
                || c.file.contains("platform/src/connect")
                || c.file.contains("settings/conn"))
                && !c.banned.is_empty()
        })
        .collect();
    assert!(named.is_empty(), "{named:#?}");
}

/// The two structs that hold the URL and the token in the clear on the board are not `Debug`, so no
/// `{:?}` of anything that contains one can compile.
#[test]
fn the_structs_that_hold_the_url_and_the_token_in_the_clear_have_no_debug() {
    for (file, header) in [
        ("crates/platform/src/outlet.rs", "pub struct Target<'a>"),
        ("firmware/src/tx.rs", "pub struct OutletTarget"),
    ] {
        let source = fs::read_to_string(repo().join(file)).expect("a source file");
        let lines: Vec<&str> = source.lines().collect();
        let at = lines
            .iter()
            .position(|l| l.starts_with(header))
            .unwrap_or_else(|| panic!("{header} moved out of {file}"));
        let above: Vec<&&str> = lines[..at]
            .iter()
            .rev()
            .take_while(|l| l.starts_with("#[") || l.starts_with("///"))
            .collect();
        assert!(
            above.iter().all(|l| !l.contains("Debug")),
            "{header} in {file} derives Debug"
        );
        assert!(
            !source.contains(&format!(
                "Debug for {}",
                header.trim_start_matches("pub struct ")
            )),
            "{header} in {file} implements Debug"
        );
    }
}
