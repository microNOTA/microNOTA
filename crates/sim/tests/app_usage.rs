// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! Usage counted end to end in virtual time: the real `App`, store and `.TXS`, `.ORG` and journal
//! files on an in-memory card, the transcription service and the language model scripted. The month
//! counters (`StoreCmd::Stats`, `STATS.JSN`): what the application hands the store is also summed
//! here, and the card's file must equal that sum.

mod common;

use common::org::{agenda_of, memo_op, org_device, record_and_organise, seed, woken_later, MONDAY};
use common::{id, state_of};
use nota_core::agenda::journal::{EstRow, MemoRow};
use nota_core::transcribe::state::MemoState;
use nota_core::usage::{body_chars, estimate_tokens, Month, Months};
use nota_sim::model::default_round1;
use nota_sim::{ms, Said, World};
use nota_storage::{agenda, transcript, MemVfs};

/// What `StatsStore::Add` handed over so far, summed per month.
fn months(world: &World) -> Months {
    let mut months = Months::new();
    for counted in &world.counted {
        months.add_to(counted.month, &counted.usage);
    }
    months
}

fn october() -> Month {
    Month::new(2025, 10).expect("a month")
}

fn memo_row(world: &World, n: u32) -> MemoRow {
    let agenda = agenda_of(world);
    MemoRow::of(agenda, agenda.memo(id(n)).expect("the memo is organised"))
}

fn txs_audio(world: &World, n: u32) -> Option<nota_core::usage::Audio> {
    transcript::read_stored(&mut world.card().clone(), id(n))
        .expect("the card")
        .expect("a state line")
        .audio()
}

fn organised(model_reports: bool, service_reports: bool) -> World {
    let mut world = org_device(MemVfs::new(), MONDAY, true, true);
    world.model.reports_usage = model_reports;
    world.service.reports_usage = service_reports;
    record_and_organise(&mut world, 1, "Call the dentist tomorrow");
    assert_eq!(state_of(&world, 1), MemoState::Done);
    assert!(
        agenda_of(&world).memo(id(1)).is_some(),
        "the memo is organised"
    );
    world
}

#[test]
fn an_answer_without_usage_is_estimated_and_the_month_is_marked() {
    let world = organised(false, true);
    let request = &world.model.requests()[0];
    let sent = estimate_tokens(body_chars(request.body.as_bytes()));
    let answer = serde_json::to_string(&default_round1(id(1))).unwrap();
    let received = estimate_tokens(body_chars(answer.as_bytes()));

    let row = memo_row(&world, 1).usage.expect("the commit has a usage");
    assert_eq!(
        (row.tokens_in, row.tokens_out),
        (sent as u32, received as u32)
    );
    assert_eq!(
        row.est,
        [EstRow::In, EstRow::Out],
        "estimated by P_COST_CHARS"
    );
    // the seconds are the service's own and say so
    let audio = txs_audio(&world, 1).expect("the done line has the seconds");
    assert!(!audio.estimated && audio.secs > 0);
    assert_eq!(row.tx_s, Some(audio.secs));

    // the month holds the estimate apart from the reported seconds, and says so
    let month = months(&world).month(october());
    assert_eq!((month.tok_in_est, month.tok_out_est), (sent, received));
    assert_eq!((month.tok_in, month.tok_out), (0, 0));
    assert_eq!(month.tx_s, u64::from(audio.secs));
    assert!(month.has_estimate() && month.org_estimated() && !month.tx_estimated());
    // and the memo's own sum is what the month got: nothing is counted twice or lost
    assert_eq!(row.to_memo_usage().to_usage(), month);
}

#[test]
fn an_answer_with_usage_is_reported_and_the_month_holds_no_estimate() {
    let world = organised(true, true);
    let row = memo_row(&world, 1).usage.expect("a usage");
    assert!(row.est.is_empty());
    let month = months(&world).total();
    assert!(!month.has_estimate(), "{month:?}");
    assert_eq!(
        (month.tok_in, month.tok_out),
        (u64::from(row.tokens_in), u64::from(row.tokens_out))
    );
    assert!(month.tok_in > 0 && month.tok_out > 0);
}

#[test]
fn a_transcription_without_usage_is_estimated_from_the_length_of_the_file() {
    let world = organised(true, false);
    let audio = txs_audio(&world, 1).expect("the seconds");
    assert!(audio.estimated, "no usage block: the file's length");
    // a recording of 5 s is about five seconds, never more than a second over
    assert!((5..=7).contains(&audio.secs), "{audio:?}");
    let line = transcript::read_stored(&mut world.card().clone(), id(1))
        .unwrap()
        .unwrap()
        .print();
    assert!(
        line.starts_with("2|D|") && line.ends_with(&format!("|{}e", audio.secs)),
        "{line}"
    );
    let row = memo_row(&world, 1).usage.unwrap();
    assert_eq!(
        (row.tx_s, row.est.contains(&EstRow::Tx)),
        (Some(audio.secs), true)
    );
    let month = months(&world).month(october());
    assert!(month.tx_estimated() && month.tx_s_est == u64::from(audio.secs) && month.tx_s == 0);
}

#[test]
fn every_request_of_a_memo_counts_the_failed_ones_too() {
    let mut world = org_device(MemVfs::new(), MONDAY, true, true);
    // a 2xx that is not an answer (a refusal in the envelope) is billed and tried again at the next
    // wake (no wait holds the session)
    world.model.script(id(1), 1, [Said::Broken]);
    record_and_organise(&mut world, 1, "Call the dentist tomorrow");
    assert_eq!(world.model.requests().len(), 1);
    let tokens = |world: &World| -> u32 {
        world
            .model
            .requests()
            .iter()
            .map(|r| estimate_tokens(body_chars(r.body.as_bytes())) as u32)
            .sum()
    };
    let first = tokens(&world);
    let mut next = woken_later(&world, MONDAY);
    next.model
        .script(id(1), 1, [Said::Round1(default_round1(id(1)))]);
    next.run_for(ms(120_000));
    assert_eq!(next.model.requests().len(), 1);
    let row = memo_row(&next, 1).usage.unwrap();
    let second = tokens(&next);
    assert_eq!(
        row.tokens_in, second,
        "the memo's row holds its own session"
    );
    assert_eq!(
        months(&world).total().tok_in + months(&next).total().tok_in,
        u64::from(first + second),
        "the month counts both requests, the failed one too, each when it was answered"
    );
}

#[test]
fn a_request_the_service_refused_costs_nothing() {
    let mut world = org_device(MemVfs::new(), MONDAY, true, true);
    world.model.script(id(1), 1, [Said::Status(500)]);
    record_and_organise(&mut world, 1, "Call the dentist tomorrow");
    assert_eq!(world.model.requests().len(), 1);
    let mut next = woken_later(&world, MONDAY);
    next.model
        .script(id(1), 1, [Said::Round1(default_round1(id(1)))]);
    next.run_for(ms(120_000));
    assert_eq!(next.model.requests().len(), 1);
    let one = estimate_tokens(body_chars(next.model.requests()[0].body.as_bytes()));
    let row = memo_row(&next, 1).usage.unwrap();
    assert_eq!(u64::from(row.tokens_in), one, "only the served request");
    assert_eq!(months(&next).total().tok_in, one);
}

#[test]
fn the_open_copy_and_the_journal_carry_the_usage() {
    let world = organised(false, true);
    let text = String::from_utf8(
        world
            .card()
            .contents(&agenda::result_path(id(1)))
            .expect("the open copy"),
    )
    .unwrap();
    assert!(
        text.contains(r#""usage": {"#) && text.contains(r#""est": ["#) && text.contains("\"in\""),
        "{text}"
    );
    // the memo's row in the snapshot of a fresh fold is the same
    let journal = world.card().contents(agenda::JOURNAL_PATH).unwrap();
    let journal = String::from_utf8(journal).unwrap();
    assert!(journal.contains(r#""usage":{"tx_s":"#), "{journal}");
}

#[test]
fn a_memo_an_older_card_holds_has_no_usage_and_adds_none() {
    let mut card = MemVfs::new();
    seed(&mut card, [memo_op(1, &[], &[])]);
    let world = org_device(card, MONDAY, true, true);
    assert_eq!(memo_row(&world, 1).usage, None);
    assert_eq!(agenda_of(&world).memo(id(1)).unwrap().usage, None);
    assert!(world.counted.is_empty());
}

#[test]
fn the_months_on_the_card_are_what_was_counted() {
    for (model, service) in [(true, true), (false, true), (true, false), (false, false)] {
        let world = organised(model, service);
        assert!(!world.counted.is_empty());
        assert_eq!(
            world.stats().months,
            months(&world),
            "model reports {model}, service reports {service}"
        );
        assert!(!months(&world).is_empty());
    }
}
