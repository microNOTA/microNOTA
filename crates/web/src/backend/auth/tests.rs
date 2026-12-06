// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

use std::sync::Mutex;
use std::thread;
use std::time::Duration;

use super::*;
use nota_core::auth::{PasswordError, TokenError};
use nota_core::time::Millis;

const PASSWORD: &str = "correct horse battery";

/// A settings write that records what it was given and answers as told.
struct Sink {
    seen: Mutex<Vec<SettingsChange>>,
    answer: Mutex<WebReply>,
    pause: Duration,
}

impl Sink {
    fn new() -> Sink {
        Sink {
            seen: Mutex::new(Vec::new()),
            answer: Mutex::new(WebReply::Saved),
            pause: Duration::ZERO,
        }
    }

    fn failing(&self) {
        *self.answer.lock().unwrap() = WebReply::Failed;
    }

    fn put(&self, change: SettingsChange) -> WebReply {
        let answer = *self.answer.lock().unwrap();
        thread::sleep(self.pause);
        if answer == WebReply::Saved {
            self.seen.lock().unwrap().push(change);
        }
        answer
    }

    fn written(&self) -> Vec<SettingsChange> {
        self.seen.lock().unwrap().clone()
    }
}

fn counter() -> impl FnMut() -> u64 {
    let mut n = 0u64;
    move || {
        n += 1;
        n.wrapping_mul(0x9e37_79b9_7f4a_7c15)
    }
}

fn set_password(
    cell: &AuthCell,
    sink: &Sink,
    random: &mut dyn FnMut() -> u64,
) -> Result<(), AuthError> {
    cell.set_password(
        PASSWORD,
        2,
        &mut Writes {
            persist: &|c| sink.put(c),
            random,
        },
    )
}

fn add(
    cell: &AuthCell,
    sink: &Sink,
    name: &str,
    random: &mut dyn FnMut() -> u64,
) -> Result<String, AuthError> {
    cell.add_token(
        name,
        1_000,
        &mut Writes {
            persist: &|c| sink.put(c),
            random,
        },
    )
}

fn revoke(cell: &AuthCell, sink: &Sink, name: &str) -> Result<(), AuthError> {
    let mut random = counter();
    cell.revoke_token(
        name,
        &Writes {
            persist: &|c| sink.put(c),
            random: &mut random,
        },
    )
}

fn with_password() -> (AuthCell, Sink) {
    let (cell, sink) = (AuthCell::new(), Sink::new());
    set_password(&cell, &sink, &mut counter()).unwrap();
    (cell, sink)
}

fn last_tokens(sink: &Sink) -> Tokens {
    match sink.written().pop() {
        Some(SettingsChange::ApiTokens(tokens)) => tokens,
        other => panic!("the last write was not the tokens: {other:?}"),
    }
}

#[test]
fn a_new_cell_has_no_password_and_no_token() {
    let cell = AuthCell::new();
    assert!(!cell.password_set());
    assert!(!cell.check_password(PASSWORD));
    assert!(!cell.check_password(""));
    assert!(cell.tokens().is_empty());
    assert!(!cell.check_token("nota_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", 5));
    assert_eq!(cell.take_unsaved(), None);
}

#[test]
fn a_password_is_hashed_stored_and_then_checked() {
    let (cell, sink) = with_password();
    assert!(cell.password_set());
    assert!(cell.check_password(PASSWORD));
    assert!(!cell.check_password("correct horse battery!"));
    assert!(!cell.check_password(""));
    let [SettingsChange::SetPassword(hash)] = &sink.written()[..] else {
        panic!("one SetPassword write expected, got {:?}", sink.written());
    };
    assert_eq!(hash.iter(), 2);
    let stored = hash.encode();
    assert!(
        !stored
            .windows(PASSWORD.len())
            .any(|w| w == PASSWORD.as_bytes()),
        "the stored bytes hold no password"
    );
    assert!(!format!("{:?}", sink.written()).contains(PASSWORD));
}

#[test]
fn a_short_password_is_refused_before_anything_is_written() {
    let (cell, sink) = (AuthCell::new(), Sink::new());
    let mut random = counter();
    let short = cell.set_password(
        "1234567",
        2,
        &mut Writes {
            persist: &|c| sink.put(c),
            random: &mut random,
        },
    );
    assert_eq!(short, Err(AuthError::Password(PasswordError::TooShort)));
    assert!(sink.written().is_empty());
    assert!(!cell.password_set());
}

#[test]
fn a_failed_write_changes_nothing() {
    let (cell, sink) = with_password();
    sink.failing();
    let mut random = counter();
    let other = cell.set_password(
        "another password",
        2,
        &mut Writes {
            persist: &|c| sink.put(c),
            random: &mut random,
        },
    );
    assert_eq!(other, Err(AuthError::Failed));
    assert!(
        cell.check_password(PASSWORD),
        "the old password still holds"
    );
    assert!(!cell.check_password("another password"));
    assert_eq!(
        add(&cell, &sink, "laptop", &mut counter()),
        Err(AuthError::Failed)
    );
    assert!(cell.tokens().is_empty());
    assert_eq!(
        cell.remove_password(&Writes {
            persist: &|c| sink.put(c),
            random: &mut counter(),
        }),
        Err(AuthError::Failed)
    );
    assert!(cell.password_set());
}

#[test]
fn every_password_gets_its_own_salt() {
    let (a, sink_a) = (AuthCell::new(), Sink::new());
    let (b, sink_b) = (AuthCell::new(), Sink::new());
    let mut random = counter();
    set_password(&a, &sink_a, &mut random).unwrap();
    set_password(&b, &sink_b, &mut random).unwrap();
    let bytes = |sink: &Sink| match sink.written().pop() {
        Some(SettingsChange::SetPassword(hash)) => hash.encode(),
        other => panic!("{other:?}"),
    };
    let (x, y) = (bytes(&sink_a), bytes(&sink_b));
    assert_ne!(x[5..21], y[5..21], "the salts differ");
    assert_ne!(x[21..], y[21..], "so do the hashes of the same password");
}

#[test]
fn a_token_is_made_only_while_a_password_is_set() {
    let (cell, sink) = (AuthCell::new(), Sink::new());
    assert_eq!(
        add(&cell, &sink, "laptop", &mut counter()),
        Err(AuthError::NoPassword)
    );
    assert!(sink.written().is_empty());
}

#[test]
fn a_token_is_shown_once_and_only_its_hash_is_stored() {
    let (cell, sink) = with_password();
    let text = add(&cell, &sink, " laptop ", &mut counter()).unwrap();
    assert!(text.starts_with("nota_") && text.len() == 5 + 32);
    assert!(cell.check_token(&text, 2_000));
    let list = cell.tokens();
    assert_eq!(list.len(), 1);
    assert_eq!((list[0].name(), list[0].made()), ("laptop", 1_000));
    let stored = last_tokens(&sink);
    assert_eq!(stored.len(), 1);
    let blob = stored.encode();
    assert!(!blob.windows(text.len()).any(|w| w == text.as_bytes()));
    assert!(!format!("{:?}", sink.written()).contains(&text));
}

#[test]
fn at_most_three_tokens_and_names_are_unique() {
    let (cell, sink) = with_password();
    let mut random = counter();
    for name in ["a", "b", "c"] {
        add(&cell, &sink, name, &mut random).unwrap();
    }
    assert_eq!(
        add(&cell, &sink, "d", &mut random),
        Err(AuthError::Token(TokenError::Full))
    );
    revoke(&cell, &sink, "b").unwrap();
    assert_eq!(
        add(&cell, &sink, "a", &mut random),
        Err(AuthError::Token(TokenError::NameTaken))
    );
    add(&cell, &sink, "d", &mut random).unwrap();
    let names: Vec<_> = cell.tokens().iter().map(|t| t.name().to_owned()).collect();
    assert_eq!(names, ["a", "c", "d"]);
}

#[test]
fn a_revoked_token_is_refused_at_once() {
    let (cell, sink) = with_password();
    let mut random = counter();
    let a = add(&cell, &sink, "a", &mut random).unwrap();
    let b = add(&cell, &sink, "b", &mut random).unwrap();
    revoke(&cell, &sink, "a").unwrap();
    assert!(!cell.check_token(&a, 1));
    assert!(cell.check_token(&b, 1));
    assert_eq!(last_tokens(&sink).len(), 1);
    assert_eq!(revoke(&cell, &sink, "a"), Err(AuthError::NoSuchToken));
}

#[test]
fn removing_the_password_revokes_the_tokens_with_one_write() {
    let (cell, sink) = with_password();
    let text = add(&cell, &sink, "laptop", &mut counter()).unwrap();
    let before = sink.written().len();
    cell.remove_password(&Writes {
        persist: &|c| sink.put(c),
        random: &mut counter(),
    })
    .unwrap();
    assert_eq!(sink.written().len(), before + 1);
    assert_eq!(sink.written().pop(), Some(SettingsChange::RemovePassword));
    assert!(!cell.password_set());
    assert!(!cell.check_password(PASSWORD));
    assert!(cell.tokens().is_empty());
    assert!(!cell.check_token(&text, 1));
    assert_eq!(cell.take_unsaved(), None);
}

#[test]
fn a_use_is_kept_in_ram_and_handed_over_once() {
    let (cell, sink) = with_password();
    let text = add(&cell, &sink, "laptop", &mut counter()).unwrap();
    let writes = sink.written().len();
    for second in [10, 11, 12] {
        assert!(cell.check_token(&text, second));
    }
    assert_eq!(sink.written().len(), writes, "a use writes nothing");
    let unsaved = cell.take_unsaved().expect("the use is not stored yet");
    assert_eq!(unsaved.list()[0].used(), 12);
    assert_eq!(cell.take_unsaved(), None);
    assert_eq!(cell.tokens()[0].used(), 12);
}

#[test]
fn a_write_after_a_use_carries_the_used_time() {
    let (cell, sink) = with_password();
    let mut random = counter();
    let a = add(&cell, &sink, "a", &mut random).unwrap();
    assert!(cell.check_token(&a, 500));
    add(&cell, &sink, "b", &mut random).unwrap();
    let stored = last_tokens(&sink);
    assert_eq!(
        stored.list()[0].used(),
        500,
        "the new write holds the old use"
    );
    assert_eq!(cell.take_unsaved(), None);
}

#[test]
fn loading_replaces_what_was_in_ram() {
    let (cell, sink) = with_password();
    add(&cell, &sink, "a", &mut counter()).unwrap();
    let hash = match sink.written().remove(0) {
        SettingsChange::SetPassword(hash) => hash,
        other => panic!("{other:?}"),
    };
    let other = AuthCell::new();
    other.load(Some(hash), last_tokens(&sink));
    assert!(other.check_password(PASSWORD));
    assert_eq!(other.tokens().len(), 1);
    other.load(None, Tokens::new());
    assert!(!other.password_set());
    assert!(other.tokens().is_empty());
}

#[test]
fn two_workers_adding_at_once_do_not_lose_a_token() {
    let (cell, mut sink) = with_password();
    sink.pause = Duration::from_millis(20);
    thread::scope(|scope| {
        for name in ["one", "two"] {
            let (cell, sink) = (&cell, &sink);
            scope.spawn(move || {
                add(cell, sink, name, &mut counter()).unwrap();
            });
        }
    });
    assert_eq!(cell.tokens().len(), 2);
    assert_eq!(
        last_tokens(&sink).len(),
        2,
        "the second write was planned from the first one's result"
    );
}

#[test]
fn nothing_secret_is_in_the_cells_debug_text() {
    let (cell, sink) = with_password();
    let text = add(&cell, &sink, "laptop", &mut counter()).unwrap();
    let shown = format!("{cell:?}");
    assert!(shown.contains("<hidden>"));
    assert!(!shown.contains(&text) && !shown.contains(PASSWORD) && !shown.contains("laptop"));
}

#[test]
fn a_password_change_or_removal_ends_every_session_and_a_failed_write_keeps_them() {
    let (cell, sink) = with_password();
    let mut random = counter();
    let cookie = cell.open_session(&mut random, Millis::new(5));
    assert_eq!(cookie.len(), 32);
    assert!(cell.session_open(&cookie));
    assert!(!cell.session_open(&"00".repeat(16)));

    sink.failing();
    assert!(set_password(&cell, &sink, &mut counter()).is_err());
    let writes = Writes {
        persist: &|c| sink.put(c),
        random: &mut counter(),
    };
    assert!(cell.remove_password(&writes).is_err());
    assert!(
        cell.session_open(&cookie),
        "nothing changed, nobody is logged out"
    );

    *sink.answer.lock().unwrap() = WebReply::Saved;
    set_password(&cell, &sink, &mut counter()).unwrap();
    assert!(!cell.session_open(&cookie));
    let again = cell.open_session(&mut random, Millis::new(6));
    cell.remove_password(&writes).unwrap();
    assert!(!cell.session_open(&again));
    let last = cell.open_session(&mut random, Millis::new(7));
    cell.close_session(&last);
    assert!(!cell.session_open(&last));
}

#[test]
fn a_load_ends_the_sessions_and_an_unreadable_password_is_its_own_state() {
    let (cell, _sink) = with_password();
    let cookie = cell.open_session(&mut counter(), Millis::new(0));
    assert!(!cell.unreadable());
    cell.load_unreadable();
    assert!(cell.unreadable());
    assert!(!cell.password_set());
    assert!(!cell.session_open(&cookie));
    assert!(cell.tokens().is_empty());
    cell.load(None, Tokens::new());
    assert!(!cell.unreadable());
}
