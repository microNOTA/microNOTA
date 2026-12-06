// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The outlet's status and the page's Clear in the application: the store says it after a load and at the end of a phase, the page's
//! Clear gives the store its order, and a changed URL or token forgets an outlet problem.

use super::outlet_phase::{loaded, settings};
use super::*;
use crate::app::{OutletEvent, OutletStore};
use crate::outlet::answer::{Class, Problem};
use crate::outlet::settings::{OutletForm, OutletUrl};
use crate::outlet::state::{Line, Note, Status};
use crate::settings::Secret;
use crate::web::{Ticket, WebEvent, WebReply};

fn orders(fx: &[Effect]) -> Vec<OutletStore> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Store(StoreCmd::Outlet(order)) => Some(order.clone()),
            _ => None,
        })
        .collect()
}

/// Home with the outlet on, the store's `Loaded` answered and its status after it.
fn rig(waiting: u32, note: Note, blocked: bool) -> Rig {
    let mut rig = Rig::new(boot());
    rig.app.set_outlet(settings());
    rig.start(0);
    rig.load(1_000, 1);
    rig.store(1_050, loaded(waiting));
    rig.store(
        1_060,
        StoreEvent::Outlet(OutletEvent::Status {
            waiting,
            blocked,
            note,
        }),
    );
    rig
}

fn url_form(address: &str) -> OutletForm {
    OutletForm {
        url: Some(OutletUrl::parse(address).unwrap()),
        ..settings().form
    }
}

/// A page save of `change`, written, applied.
fn save(rig: &mut Rig, t: u64, change: SettingsChange) -> Vec<Effect> {
    let ticket = Ticket::new(11);
    rig.send(t, Event::Web(WebEvent::Settings { ticket, change }));
    let fx = rig.send(t + 10, Event::SettingsWritten(Ok(())));
    assert!(fx.contains(&Effect::WebReply(ticket, WebReply::Saved)));
    fx
}

const CLEAR_PROBLEM: OutletStore = OutletStore::Clear {
    outbox: false,
    problem: true,
};

#[test]
fn a_list_load_asks_the_store_for_the_status_and_its_answer_is_what_the_page_shows() {
    let mut rig = Rig::new(boot());
    rig.app.set_outlet(settings());
    rig.start(0);
    rig.load(1_000, 1);
    let fx = rig.store(1_050, loaded(3));
    assert!(orders(&fx).contains(&OutletStore::Status));
    // before the answer the second line is empty and the count is the load's
    assert_eq!(
        rig.app.outlet_status(),
        Status {
            line: Line::Waiting(3),
            note: Note::None
        }
    );
    let note = Note::Problem(Problem::Token);
    rig.store(
        1_060,
        StoreEvent::Outlet(OutletEvent::Status {
            waiting: 3,
            blocked: true,
            note,
        }),
    );
    assert_eq!(
        rig.app.outlet_status(),
        Status {
            line: Line::Waiting(3),
            note
        }
    );
    assert!(
        !rig.app.outlet_work().ready,
        "a problem stops the deliveries"
    );
}

#[test]
fn off_shows_no_second_line_whatever_the_store_kept() {
    let mut rig = rig(2, Note::Problem(Problem::Token), true);
    let mut form = settings().form;
    form.on = false;
    save(&mut rig, 2_000, SettingsChange::Outlet(form));
    assert_eq!(
        rig.app.outlet_status(),
        Status {
            line: Line::Off,
            note: Note::None
        }
    );
    assert_eq!(rig.app.outlet_waiting(), 2, "the count is still known");
}

#[test]
fn a_phase_ends_with_the_status_after_its_tidy() {
    let mut rig = rig(0, Note::None, false);
    let mut fx = Vec::new();
    rig.advance_to(3_000);
    let now = rig.now;
    rig.app
        .outlet_phase_out(now, crate::outlet::phase::OutletOut::Tidy, &mut fx);
    assert_eq!(orders(&fx), [OutletStore::Tidy, OutletStore::Status]);
    let note = Note::Last {
        at: crate::time::UnixSecs::new(1_790_000_000),
        class: Class::Delivered,
    };
    rig.store(
        3_100,
        StoreEvent::Outlet(OutletEvent::Status {
            waiting: 0,
            blocked: false,
            note,
        }),
    );
    assert_eq!(rig.app.outlet_status().note, note);
}

#[test]
fn the_pages_clear_orders_the_store_and_answers_at_once() {
    let mut rig = rig(4, Note::Gap(Some(2)), false);
    let ticket = Ticket::new(5);
    let fx = rig.send(2_000, Event::Web(WebEvent::OutletClear { ticket }));
    assert_eq!(
        orders(&fx),
        [OutletStore::Clear {
            outbox: true,
            problem: false
        }]
    );
    assert!(fx.contains(&Effect::WebReply(ticket, WebReply::Saved)));
    // the count shows 0 before the store says so; a gap went with the outbox
    assert_eq!(rig.app.outlet_waiting(), 0);
    assert_eq!(rig.app.outlet_status().note, Note::None);
}

#[test]
fn a_clear_keeps_what_is_not_the_outbox() {
    let mut rig = rig(4, Note::Problem(Problem::Token), true);
    rig.send(
        2_000,
        Event::Web(WebEvent::OutletClear {
            ticket: Ticket::new(5),
        }),
    );
    assert_eq!(
        rig.app.outlet_status().note,
        Note::Problem(Problem::Token),
        "the problem stays until the URL or the token changes"
    );
}

#[test]
fn a_changed_url_forgets_the_problem_and_the_same_url_does_not() {
    let mut rig = rig(0, Note::Problem(Problem::Token), true);
    let same = save(&mut rig, 2_000, SettingsChange::Outlet(settings().form));
    assert!(!orders(&same).contains(&CLEAR_PROBLEM), "the same address");
    assert_eq!(rig.app.outlet_status().note, Note::Problem(Problem::Token));
    let moved = save(
        &mut rig,
        3_000,
        SettingsChange::Outlet(url_form("https://n8n.example.net/other")),
    );
    assert_eq!(
        orders(&moved)
            .iter()
            .filter(|o| **o == CLEAR_PROBLEM)
            .count(),
        1
    );
    assert_eq!(rig.app.outlet_status().note, Note::None);
}

#[test]
fn a_new_or_removed_token_forgets_the_problem() {
    for change in [
        SettingsChange::SetOutletToken(Secret::new("a-token".to_string())),
        SettingsChange::RemoveOutletToken,
    ] {
        let mut rig = rig(1, Note::Problem(Problem::Token), true);
        let fx = save(&mut rig, 2_000, change);
        assert!(orders(&fx).contains(&CLEAR_PROBLEM));
        assert_eq!(rig.app.outlet_status().note, Note::None);
        // and the deliveries are not held back by it any more
        assert_eq!(rig.app.outlet_work().ready, rig.app.outlet().token_set);
    }
}

#[test]
fn an_answer_that_is_a_status_never_starts_anything() {
    let mut rig = rig(0, Note::None, false);
    let fx = rig.store(
        2_000,
        StoreEvent::Outlet(OutletEvent::Status {
            waiting: 5,
            blocked: false,
            note: Note::Gap(None),
        }),
    );
    assert!(
        fx.iter()
            .all(|e| !matches!(e, Effect::Tx(_) | Effect::Net(_))),
        "the page's status is no reason for a session: {fx:?}"
    );
}

// --- Send test ----------------------------------------------------------------------

#[test]
fn a_test_off_the_home_network_is_refused_and_sends_and_keeps_nothing() {
    use crate::outlet::sendtest::SendTest;
    // web mode is not running: no station, no test
    let mut rig = rig(0, Note::None, false);
    let ticket = Ticket::new(8);
    let fx = rig.send(2_000, Event::Web(WebEvent::OutletTest { ticket }));
    assert!(fx.contains(&Effect::WebReply(ticket, WebReply::Failed)));
    assert!(orders(&fx).is_empty());
    assert!(!fx
        .iter()
        .any(|e| matches!(e, Effect::Tx(_) | Effect::Net(_))));
    assert_eq!(rig.app.outlet_test(), SendTest::Idle);
}
