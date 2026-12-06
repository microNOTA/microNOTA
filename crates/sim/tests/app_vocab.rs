// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! The vocabulary list end to end in virtual time: an add from the page is answered after the flash holds it, the
//! list is kept across a sleep (a reboot reads it back), a refused word writes nothing, an equal list is one write, a
//! damaged entry reads as less, the data file carries the list (the import's restore is in `app_import.rs`).

mod common;

use common::device;
use nota_core::app::Effect;
use nota_core::params::{K_VOCAB_BYTES, P_VOCAB_MAX};
use nota_core::settings::Invalid;
use nota_core::vocab::{VocabEdit, VocabRefused};
use nota_core::web::{Ticket, WebEvent, WebReply};
use nota_sim::{ms, World};
use nota_storage::Persistence;

fn edit(world: &mut World, n: u32, edit: VocabEdit) -> Option<WebReply> {
    world.request(WebEvent::Vocab {
        ticket: Ticket::new(n),
        edit,
    });
    world.run_for(ms(100));
    world.reply_to(Ticket::new(n))
}

fn add(word: &str) -> VocabEdit {
    VocabEdit::Add(word.to_string())
}

fn refused(why: VocabRefused) -> Option<WebReply> {
    Some(WebReply::Invalid(Invalid::Vocab(why)))
}

#[test]
fn a_device_that_never_stored_a_list_runs_with_an_empty_one() {
    let world = device(true, true);
    assert_eq!(world.settings.stored_vocab_text(), None);
    assert!(world.app.vocab().is_empty());
    assert!(world.app.export_settings().vocab.is_empty());
}

#[test]
fn an_add_is_written_applied_exported_and_read_back_after_a_reboot() {
    let mut world = device(true, true);
    assert_eq!(edit(&mut world, 1, add("Anneliese")), Some(WebReply::Saved));
    assert_eq!(edit(&mut world, 2, add("Müller")), Some(WebReply::Saved));
    assert_eq!(world.app.vocab().words(), ["Anneliese", "Müller"]);
    assert_eq!(world.app.export_settings().vocab, *world.app.vocab());
    assert_eq!(
        world.settings.stored_vocab_text().as_deref(),
        Some("Anneliese\nMüller")
    );

    let mut again = world.reboot(Persistence::Synced);
    again.start();
    again.run_for(ms(1_000));
    assert_eq!(again.app.vocab().words(), ["Anneliese", "Müller"]);
}

#[test]
fn the_last_remove_removes_the_entry() {
    let mut world = device(true, true);
    edit(&mut world, 1, add("Anneliese"));
    let reply = edit(&mut world, 2, VocabEdit::Remove("ANNELIESE".into()));
    assert_eq!(reply, Some(WebReply::Saved));
    assert!(world.app.vocab().is_empty());
    assert_eq!(world.settings.stored_vocab_text(), None);
}

#[test]
fn a_refused_word_is_answered_and_writes_nothing() {
    let mut world = device(true, true);
    edit(&mut world, 1, add("Nota"));
    let writes = world.settings.settings_writes();
    assert_eq!(
        edit(&mut world, 2, add("nota")),
        refused(VocabRefused::Duplicate)
    );
    assert_eq!(edit(&mut world, 3, add("  ")), refused(VocabRefused::Empty));
    assert_eq!(
        edit(&mut world, 4, add("a\nb")),
        refused(VocabRefused::Unprintable)
    );
    assert_eq!(
        edit(&mut world, 5, add(&"x".repeat(33))),
        refused(VocabRefused::TooLong)
    );
    assert_eq!(
        edit(&mut world, 6, VocabEdit::Remove("zzz".into())),
        Some(WebReply::AlreadyGone)
    );
    assert_eq!(world.settings.settings_writes(), writes);
    assert_eq!(world.app.vocab().words(), ["Nota"]);
}

#[test]
fn a_full_list_refuses_one_more_and_what_is_stored_fits_its_bytes() {
    let mut world = device(true, true);
    for n in 0..P_VOCAB_MAX as u32 {
        let word = format!("{}{n:02}", "ä".repeat(10));
        assert_eq!(
            edit(&mut world, n, add(&word)),
            Some(WebReply::Saved),
            "{n}"
        );
    }
    assert_eq!(
        edit(&mut world, 99, add("one more")),
        refused(VocabRefused::TooMany)
    );
    assert!(world.settings.stored_vocab_text().unwrap().len() <= K_VOCAB_BYTES);
}

#[test]
fn a_write_that_fails_is_answered_failed_and_the_list_stays() {
    let mut world = device(true, true);
    edit(&mut world, 1, add("Nota"));
    world.settings.set_failing(true);
    assert_eq!(edit(&mut world, 2, add("Graz")), Some(WebReply::Failed));
    assert_eq!(world.app.vocab().words(), ["Nota"]);
}

#[test]
fn a_damaged_entry_reads_as_less() {
    let world = device(true, true);
    world
        .settings
        .clone()
        .with_vocab_text("Nota\n\nNOTA\n \u{0}x\nGraz\n");
    let mut again = world.reboot(Persistence::Synced);
    again.start();
    again.run_for(ms(1_000));
    assert_eq!(again.app.vocab().words(), ["Nota", "Graz"]);
}

#[test]
fn nothing_the_executor_is_asked_names_a_word() {
    let mut world = device(true, true);
    edit(&mut world, 1, add("Secretname"));
    for effect in world.asked() {
        if let Effect::PersistSettings(change) = effect {
            assert!(!format!("{change:?}").contains("Secretname"));
        }
    }
}
