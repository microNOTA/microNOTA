// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The vocabulary list in the application: an edit is stored
//! first and applied after the write, a refused word is answered at once, two quick edits build on
//! each other, and the data file carries the list.

use super::*;
use crate::ports::SettingsError;
use crate::settings::{Invalid, SettingsChange};
use crate::vocab::{VocabEdit, VocabRefused, Vocabulary};
use crate::web::{Ticket, WebEvent, WebReply};

fn add(word: &str) -> VocabEdit {
    VocabEdit::Add(word.to_string())
}

fn ask(rig: &mut Rig, t: u64, n: u32, edit: VocabEdit) -> Vec<Effect> {
    let ticket = Ticket::new(n);
    rig.send(t, Event::Web(WebEvent::Vocab { ticket, edit }))
}

fn persisted(fx: &[Effect]) -> Vec<Vocabulary> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::PersistSettings(SettingsChange::Vocab(v)) => Some(v.clone()),
            _ => None,
        })
        .collect()
}

fn replies(fx: &[Effect]) -> Vec<(u32, WebReply)> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::WebReply(t, r) => Some((t.get(), *r)),
            _ => None,
        })
        .collect()
}

#[test]
fn an_add_is_stored_first_and_applied_after_the_write() {
    let mut rig = Rig::new(boot());
    let fx = ask(&mut rig, 1_000, 1, add("  Anneliese "));
    assert_eq!(persisted(&fx), [Vocabulary::from_stored("Anneliese")]);
    assert!(replies(&fx).is_empty(), "answered when the write is done");
    assert!(rig.app.vocab().is_empty());
    let fx = rig.send(1_010, Event::SettingsWritten(Ok(())));
    assert_eq!(replies(&fx), [(1, WebReply::Saved)]);
    assert_eq!(rig.app.vocab().words(), ["Anneliese"]);
    assert_eq!(rig.app.export_settings().vocab, *rig.app.vocab());
}

#[test]
fn a_failed_write_changes_nothing() {
    let mut rig = Rig::new(boot());
    ask(&mut rig, 1_000, 1, add("Anneliese"));
    let fx = rig.send(1_010, Event::SettingsWritten(Err(SettingsError::Storage)));
    assert_eq!(replies(&fx), [(1, WebReply::Failed)]);
    assert!(rig.app.vocab().is_empty());
}

#[test]
fn a_refused_word_is_answered_at_once_and_nothing_is_stored() {
    let mut rig = Rig::new(boot());
    rig.app.set_vocab(Vocabulary::from_stored("Nota"));
    let cases = [
        ("nota", VocabRefused::Duplicate),
        ("  ", VocabRefused::Empty),
        ("a\nb", VocabRefused::Unprintable),
        (&"x".repeat(33), VocabRefused::TooLong),
    ];
    for (n, (word, why)) in cases.into_iter().enumerate() {
        let n = n as u32;
        let fx = ask(&mut rig, 1_000 + u64::from(n), n, add(word));
        assert!(persisted(&fx).is_empty(), "{why:?}");
        assert_eq!(replies(&fx), [(n, WebReply::Invalid(Invalid::Vocab(why)))]);
    }
    assert_eq!(rig.app.vocab().words(), ["Nota"]);
}

#[test]
fn a_full_list_refuses_one_more() {
    let mut rig = Rig::new(boot());
    let full: String = (0..crate::params::P_VOCAB_MAX)
        .map(|n| format!("w{n}\n"))
        .collect();
    rig.app.set_vocab(Vocabulary::from_stored(&full));
    let fx = ask(&mut rig, 1_000, 1, add("one more"));
    assert_eq!(
        replies(&fx),
        [(1, WebReply::Invalid(Invalid::Vocab(VocabRefused::TooMany)))]
    );
}

#[test]
fn a_remove_of_a_word_that_is_gone_is_answered_already_gone() {
    let mut rig = Rig::new(boot());
    rig.app.set_vocab(Vocabulary::from_stored("a\nb"));
    let fx = ask(&mut rig, 1_000, 1, VocabEdit::Remove("zzz".into()));
    assert_eq!(replies(&fx), [(1, WebReply::AlreadyGone)]);
    assert!(persisted(&fx).is_empty());
    let fx = ask(&mut rig, 1_010, 2, VocabEdit::Remove("A".into()));
    assert_eq!(persisted(&fx), [Vocabulary::from_stored("b")]);
    rig.send(1_020, Event::SettingsWritten(Ok(())));
    assert_eq!(rig.app.vocab().words(), ["b"]);
}

#[test]
fn two_edits_before_the_first_write_build_on_each_other() {
    let mut rig = Rig::new(boot());
    ask(&mut rig, 1_000, 1, add("one"));
    let fx = ask(&mut rig, 1_001, 2, add("two"));
    assert_eq!(persisted(&fx), [Vocabulary::from_stored("one\ntwo")]);
    let fx = ask(&mut rig, 1_002, 3, add("ONE"));
    assert_eq!(
        replies(&fx),
        [(
            3,
            WebReply::Invalid(Invalid::Vocab(VocabRefused::Duplicate))
        )],
        "a word that is queued counts"
    );
    rig.send(1_010, Event::SettingsWritten(Ok(())));
    rig.send(1_011, Event::SettingsWritten(Ok(())));
    assert_eq!(rig.app.vocab().words(), ["one", "two"]);
}

#[test]
fn the_debug_of_the_event_and_the_change_name_no_word() {
    let event = WebEvent::Vocab {
        ticket: Ticket::new(1),
        edit: add("Secret Name"),
    };
    let change = SettingsChange::Vocab(Vocabulary::from_stored("Secret Name"));
    let shown = format!("{event:?} {change:?}");
    assert!(!shown.contains("Secret"), "{shown}");
}
