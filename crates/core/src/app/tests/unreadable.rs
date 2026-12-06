// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A card the device does not mount: the refusal counts as missing, "Card not readable" opens on Home and
//! offers the two choices of its case, nothing is written until a confirmed format, "Use plain for now" and the mark it leaves on Home, and why a
//! format did not finish.

use super::*;
use crate::cardcrypt::{CardEvent, CardFailure, CardFormat, CardJob, Unreadable};
use crate::list::Select;
use crate::nav::{DialogKind, Label, Labels};
use crate::view::{CardNotReadableView, MemoCount, ToastKind};

/// Home over a card that is refused: `encrypted` says whether encryption is on.
fn refused(case: Unreadable, encrypted: bool) -> Rig {
    let mut rig = Rig::new(boot());
    rig.app.set_card_encrypted(encrypted);
    rig.start(0);
    rig.store(500, StoreEvent::CardRefused(case));
    rig
}

fn not_readable(rig: &Rig) -> CardNotReadableView {
    match rig.view() {
        ViewModel::CardNotReadable(view) => view,
        other => panic!("\"Card not readable\" is expected, got {other:?}"),
    }
}

fn jobs(fx: &[Effect]) -> Vec<CardJob> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Store(StoreCmd::Card(job)) => Some(job.clone()),
            _ => None,
        })
        .collect()
}

fn every_job(rig: &Rig) -> Vec<CardJob> {
    jobs(&rig.effects)
}

/// The home view's mark and count (under a toast, if one is up).
fn home(rig: &Rig) -> (bool, MemoCount) {
    let view = match rig.view() {
        ViewModel::Toast { under, .. } => *under,
        view => view,
    };
    match view {
        ViewModel::Home(view) => (view.plain_card, view.memos),
        other => panic!("Home is expected, got {other:?}"),
    }
}

/// The question's YES, past its guard.
fn yes(rig: &mut Rig) -> Vec<Effect> {
    let t = rig.app.entered.get().max(rig.now.get()) + crate::params::P_DIALOG_GUARD.get() + 200;
    rig.short(Button::A, t)
}

fn labels(rig: &Rig) -> Labels {
    rig.app.labels()
}

#[test]
fn a_plain_card_with_encryption_on_counts_as_missing_and_opens_the_screen_with_both_choices() {
    let rig = refused(Unreadable::Plain, true);
    assert_eq!(rig.app.screen(), Screen::CardNotReadable);
    let view = not_readable(&rig);
    assert_eq!((view.case, view.encrypted), (Unreadable::Plain, true));
    assert!(view.plain_offered());
    assert_eq!(
        labels(&rig),
        Labels::new(
            [Some(Label::Format), Some(Label::Back)],
            [Some(Label::Plain), None]
        )
    );
    assert!(every_job(&rig).is_empty(), "nothing was asked of the card");
    assert_eq!(rig.app.card_unreadable(), Some(Unreadable::Plain));
}

#[test]
fn another_devices_card_offers_only_the_format_and_leaving_it() {
    for case in [Unreadable::AnotherDevice, Unreadable::Unknown] {
        let mut rig = refused(case, true);
        assert!(!not_readable(&rig).plain_offered(), "{case:?}");
        assert_eq!(
            labels(&rig),
            Labels::new([Some(Label::Format), Some(Label::Back)], [None, None]),
            "{case:?}"
        );
        // a card that cannot be mounted plain has no plain choice: the press does nothing
        let fx = rig.short(Button::B, 2_000);
        assert!(jobs(&fx).is_empty(), "{case:?}");
        assert_eq!(rig.app.screen(), Screen::CardNotReadable);
    }
}

#[test]
fn with_encryption_off_an_encrypted_or_unknown_card_offers_the_plain_format() {
    for case in [Unreadable::AnotherDevice, Unreadable::Unknown] {
        let mut rig = refused(case, false);
        assert_eq!(rig.app.screen(), Screen::CardNotReadable, "{case:?}");
        assert!(!not_readable(&rig).encrypted);
        assert!(!not_readable(&rig).plain_offered());
        rig.short(Button::A, 2_000);
        assert!(matches!(
            rig.app.screen(),
            Screen::Dialog {
                kind: DialogKind::CardPlain,
                ..
            }
        ));
        let fx = yes(&mut rig);
        assert_eq!(jobs(&fx), [CardJob::TurnOff], "{case:?}");
        assert!(matches!(rig.view(), ViewModel::CardBusy(_)));
    }
}

#[test]
fn format_encrypted_asks_first_and_only_a_yes_starts_the_job_on_the_stored_key() {
    let mut rig = refused(Unreadable::Plain, true);
    let fx = rig.short(Button::A, 2_000);
    assert!(jobs(&fx).is_empty(), "the question comes first");
    assert!(matches!(
        rig.view(),
        ViewModel::CardDialog(ref view) if view.kind == CardFormat::Encrypted
    ));
    // NO leaves the card as it is, on the screen it came from
    rig.short(Button::B, 3_000);
    assert_eq!(rig.app.screen(), Screen::CardNotReadable);
    assert!(every_job(&rig).is_empty());
    // A long is NO as well
    rig.short(Button::A, 4_000);
    rig.long(Button::A, 5_000);
    assert_eq!(rig.app.screen(), Screen::CardNotReadable);
    assert!(every_job(&rig).is_empty());

    rig.short(Button::A, 7_000);
    let fx = yes(&mut rig);
    assert_eq!(jobs(&fx), [CardJob::FormatEncrypted]);
    match rig.view() {
        ViewModel::CardBusy(view) => assert_eq!(view.kind, CardFormat::Encrypted),
        other => panic!("the formatting card is expected, got {other:?}"),
    }
}

#[test]
fn a_yes_inside_the_guard_formats_nothing() {
    let mut rig = refused(Unreadable::Plain, true);
    rig.short(Button::A, 2_000);
    let entered = rig.app.entered.get();
    let fx = rig.short(Button::A, entered + 10);
    assert!(jobs(&fx).is_empty());
    assert!(matches!(rig.app.screen(), Screen::Dialog { .. }));
}

#[test]
fn the_dialog_times_out_to_the_screen_without_a_job() {
    let mut rig = refused(Unreadable::Plain, true);
    rig.short(Button::A, 2_000);
    rig.advance_to(2_000 + crate::params::P_DELETE_TIMEOUT.get() + 500);
    assert_eq!(rig.app.screen(), Screen::CardNotReadable);
    assert!(every_job(&rig).is_empty());
}

#[test]
fn the_end_of_a_format_says_ready_and_reloads_the_card() {
    let mut rig = refused(Unreadable::Plain, true);
    rig.short(Button::A, 2_000);
    yes(&mut rig);
    let t = rig.now.get() + 1_000;
    rig.store(t, StoreEvent::Card(CardEvent::Done(CardFormat::Encrypted)));
    assert!(rig.app.card_encrypted());
    assert!(rig.effects.contains(&Effect::Store(StoreCmd::LoadList {
        select: Select::First
    })));
    match rig.view() {
        ViewModel::Toast { toast, .. } => {
            assert_eq!(toast.kind, ToastKind::CardReady(CardFormat::Encrypted));
        }
        other => panic!("the ready toast is expected, got {other:?}"),
    }
    // the load finds the new, empty card: no mark, no screen
    rig.store(t + 100, StoreEvent::ListLoaded { ids: Vec::new() });
    assert_ne!(rig.app.screen(), Screen::CardNotReadable);
    assert_eq!(rig.app.card_unreadable(), None);
}

#[test]
fn use_plain_stores_the_choice_mounts_the_card_and_leaves_the_mark_on_home() {
    let mut rig = refused(Unreadable::Plain, true);
    let fx = rig.short(Button::B, 2_000);
    assert_eq!(jobs(&fx), [CardJob::UsePlain]);
    assert_eq!(
        rig.app.screen(),
        Screen::CardNotReadable,
        "until the store thread answers"
    );
    // a second press while it is under way asks nothing more
    let fx = rig.short(Button::B, 3_000);
    assert!(jobs(&fx).is_empty());
    rig.store(3_500, StoreEvent::Card(CardEvent::PlainChosen));
    assert_eq!(rig.app.screen(), Screen::Home);
    assert!(rig.effects.contains(&Effect::Store(StoreCmd::LoadList {
        select: Select::First
    })));
    rig.load(4_000, 3);
    assert_eq!(home(&rig), (true, MemoCount::Count(3)));
    assert_eq!(rig.app.card_unreadable(), None);
}

#[test]
fn the_mark_is_for_a_plain_card_while_encryption_is_on_only() {
    let mut rig = Rig::new(boot());
    rig.app.set_card_encrypted(true);
    rig.app.set_card_plain_chosen(true);
    rig.start(0);
    rig.load(1_000, 3);
    assert!(home(&rig).0, "the choice was stored at an earlier wake");

    let mut off = Rig::new(boot());
    off.app.set_card_plain_chosen(true);
    off.start(0);
    off.load(1_000, 3);
    assert!(
        !home(&off).0,
        "encryption is off: a plain card is the normal one"
    );

    let mut missing = Rig::new(boot());
    missing.app.set_card_encrypted(true);
    missing.app.set_card_plain_chosen(true);
    missing.start(0);
    missing.store(500, StoreEvent::NoCard);
    assert!(!home(&missing).0, "no card, no mark");
}

#[test]
fn a_format_that_ends_clears_the_mark() {
    let mut rig = Rig::new(boot());
    rig.app.set_card_encrypted(true);
    rig.app.set_card_plain_chosen(true);
    rig.start(0);
    rig.load(1_000, 3);
    assert!(home(&rig).0);
    // the owner formats from the page (turning it off): the choice is over whatever the format brings
    rig.store(2_000, StoreEvent::Card(CardEvent::Done(CardFormat::Plain)));
    rig.store(2_100, StoreEvent::ListLoaded { ids: Vec::new() });
    assert!(!home(&rig).0);
}

#[test]
fn back_leaves_the_card_unread_and_the_poll_does_not_open_the_screen_again() {
    let mut rig = refused(Unreadable::Plain, true);
    rig.long(Button::A, 2_000);
    assert_eq!(rig.app.screen(), Screen::Home);
    assert_eq!(home(&rig), (false, MemoCount::NoCard));
    // the poll mounts again and is refused again: nothing new for the owner
    rig.store(9_000, StoreEvent::CardRefused(Unreadable::Plain));
    rig.store(14_000, StoreEvent::CardRefused(Unreadable::Plain));
    assert_eq!(rig.app.screen(), Screen::Home);
    assert!(every_job(&rig).is_empty());
}

#[test]
fn another_card_opens_the_screen_again() {
    let mut rig = refused(Unreadable::Plain, true);
    rig.long(Button::A, 2_000);
    // a different kind of card in the slot
    rig.store(9_000, StoreEvent::CardRefused(Unreadable::AnotherDevice));
    assert_eq!(rig.app.screen(), Screen::CardNotReadable);
    assert_eq!(not_readable(&rig).case, Unreadable::AnotherDevice);

    // the card is taken out, and a plain one put in
    let mut rig = refused(Unreadable::Plain, true);
    rig.long(Button::A, 2_000);
    rig.store(9_000, StoreEvent::NoCard);
    assert_eq!(rig.app.card_unreadable(), None);
    rig.store(9_500, StoreEvent::CardRefused(Unreadable::Plain));
    assert_eq!(rig.app.screen(), Screen::CardNotReadable);
}

#[test]
fn a_readable_card_clears_the_case() {
    let mut rig = refused(Unreadable::Plain, true);
    rig.long(Button::A, 2_000);
    rig.load(5_000, 2);
    assert_eq!(rig.app.card_unreadable(), None);
    assert_eq!(home(&rig).1, MemoCount::Count(2));
}

#[test]
fn the_screen_waits_for_home_and_for_a_quiet_moment() {
    // a refusal that arrives while Home is on opens the screen at once
    let mut rig = Rig::with_list(2, 1_000);
    rig.app.set_card_encrypted(true);
    rig.store(2_000, StoreEvent::CardRefused(Unreadable::Plain));
    assert_eq!(rig.app.screen(), Screen::CardNotReadable);

    // a refusal while the settings are open does not take the screen: it comes when Home does
    let mut rig = Rig::with_list(2, 1_000);
    rig.app.set_card_encrypted(true);
    rig.chord_long(2_000);
    assert!(rig.app.screen().is_settings());
    rig.store(5_000, StoreEvent::CardRefused(Unreadable::Plain));
    assert!(rig.app.screen().is_settings());
    rig.long(Button::A, 6_000);
    assert_eq!(rig.app.screen(), Screen::CardNotReadable);
}

#[test]
fn each_failure_has_its_own_words() {
    for why in [
        CardFailure::Gone,
        CardFailure::TooSmall,
        CardFailure::TooLarge,
        CardFailure::Failed,
    ] {
        let mut rig = refused(Unreadable::Plain, true);
        rig.short(Button::A, 2_000);
        yes(&mut rig);
        let t = rig.now.get() + 500;
        rig.store(t, StoreEvent::Card(CardEvent::Failed { why, on: true }));
        match rig.view() {
            ViewModel::Toast { toast, .. } => assert_eq!(toast.kind, ToastKind::CardFailed(why)),
            other => panic!("the failure toast is expected, got {other:?}"),
        }
        assert!(
            rig.app.card_encrypted(),
            "{why:?}: the flag is as the settings hold it"
        );
    }
}

#[test]
fn a_plain_choice_that_fails_tells_why_and_changes_nothing() {
    let mut rig = refused(Unreadable::Plain, true);
    rig.short(Button::B, 2_000);
    rig.store(
        2_500,
        StoreEvent::Card(CardEvent::Failed {
            why: CardFailure::Failed,
            on: true,
        }),
    );
    assert_eq!(rig.app.screen(), Screen::CardNotReadable);
    match rig.view() {
        ViewModel::Toast { toast, .. } => {
            assert_eq!(toast.kind, ToastKind::CardFailed(CardFailure::Failed));
        }
        other => panic!("the failure toast is expected, got {other:?}"),
    }
    assert!(!rig.app.card_choosing_plain());
    assert_eq!(rig.app.card_unreadable(), Some(Unreadable::Plain));
}

#[test]
fn the_screen_sleeps_like_any_card_of_the_settings() {
    let mut rig = refused(Unreadable::Plain, true);
    rig.advance_to(500 + 400_000);
    assert!(
        rig.effects
            .iter()
            .any(|e| matches!(e, Effect::EnterDeepSleep(_))),
        "the device sleeps on an unread card"
    );
}
