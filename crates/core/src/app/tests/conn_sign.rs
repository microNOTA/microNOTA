// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The sign-in in the application: a state is accepted once, only the one
//! that was made, and only while it is young; a wrong one cancels nothing; a code becomes a redeem with the verifier whose
//! challenge went to the provider; web mode ending forgets the wait; the secrets print nothing.

use super::*;
use crate::connect::oauth::Connect;
use crate::connect::{Back, ClientIds, Kind, Seeds, SignRefusal, SignView, Slot};
use crate::params::P_SIGN_WAIT;
use crate::settings::Secret;
use crate::web::{Ticket, WebEvent, WebReply};

const CAL: Connect = Connect {
    slot: Slot::Cal,
    kind: Kind::Google,
    both: false,
};

fn rig() -> Rig {
    let mut rig = Rig::new(boot());
    let mut ids = ClientIds::default();
    ids.set(Kind::Google, "client-id-1").expect("an id");
    ids.set(Kind::Microsoft, "client-id-2").expect("an id");
    rig.app.set_client_ids(ids);
    rig
}

fn seeds(n: u64) -> Seeds {
    Seeds::new(std::array::from_fn(|i| n * 100 + i as u64))
}

fn reply(fx: &[Effect], ticket: u32) -> WebReply {
    fx.iter()
        .find_map(|e| match e {
            Effect::WebReply(t, reply) if *t == Ticket::new(ticket) => Some(*reply),
            _ => None,
        })
        .expect("an answer")
}

fn connect(rig: &mut Rig, t: u64, ticket: u32, connect: Connect, n: u64) -> WebReply {
    let fx = rig.send(
        t,
        Event::Web(WebEvent::ConnConnect {
            ticket: Ticket::new(ticket),
            connect,
            host: Some("nota.local".to_owned()),
            own: "192.168.1.9".to_owned(),
            seeds: seeds(n),
        }),
    );
    reply(&fx, ticket)
}

fn finish(rig: &mut Rig, t: u64, ticket: u32, state: &str, back: Back) -> WebReply {
    let fx = rig.send(
        t,
        Event::Web(WebEvent::ConnFinish {
            ticket: Ticket::new(ticket),
            state: Secret::new(state.to_owned()),
            back,
        }),
    );
    reply(&fx, ticket)
}

fn state_of(rig: &Rig) -> String {
    let url = rig.app.conn_authorize_url().expect("an address");
    let query = url.split_once('?').expect("a query").1;
    query
        .split('&')
        .find_map(|pair| pair.strip_prefix("state="))
        .expect("a state")
        .replace("%2E", ".")
}

fn code() -> Back {
    Back::Code(Secret::new("4/code-from-the-provider".to_owned()))
}

#[test]
fn a_connect_makes_the_address_and_waits() {
    let mut rig = rig();
    assert_eq!(connect(&mut rig, 0, 1, CAL, 1), WebReply::Saved);
    let url = rig.app.conn_authorize_url().expect("an address");
    assert!(url.starts_with("https://accounts.google.com/o/oauth2/v2/auth?"));
    assert!(url.contains("client_id=client-id-1"));
    assert_eq!(rig.app.conn_sign(), SignView::Waiting(CAL));
}

#[test]
fn a_connect_draws_exactly_the_seeds_it_is_given() {
    let mut calls = 0;
    let given = seeds(7);
    let mut source = given.source();
    let mut sign = crate::connect::oauth::SignState::new();
    let begun = sign.begin(
        CAL,
        None,
        "192.168.1.9",
        &mut || {
            calls += 1;
            source()
        },
        Millis::ZERO,
    );
    assert!(begun.is_ok());
    assert_eq!(
        calls,
        Seeds::COUNT,
        "a Connect that asked for more would repeat bits"
    );
    assert!(!format!("{given:?}").contains('7'));
}

#[test]
fn a_connect_is_refused_without_a_client_id_with_a_row_connected_or_without_an_address() {
    let mut rig = rig();
    let microsoft = Connect {
        kind: Kind::Microsoft,
        ..CAL
    };
    rig.app.set_client_ids(ClientIds::default());
    assert_eq!(connect(&mut rig, 0, 1, CAL, 1), WebReply::Failed);
    assert!(rig.app.conn_authorize_url().is_none());
    assert_eq!(rig.app.conn_sign(), SignView::Idle);

    let mut ids = ClientIds::default();
    ids.set(Kind::Microsoft, "client-id-2").expect("an id");
    rig.app.set_client_ids(ids);
    assert_eq!(
        connect(&mut rig, 10, 2, CAL, 1),
        WebReply::Failed,
        "no Google id"
    );
    assert_eq!(connect(&mut rig, 20, 3, microsoft, 1), WebReply::Saved);

    let mut settings = crate::connect::ConnSettings::new(
        Kind::CalDav,
        crate::connect::Epoch::new(5).expect("an epoch"),
    );
    settings.url = "https://dav.example.com/".to_owned();
    settings.user = "me".to_owned();
    rig.app.set_connections([None, Some(settings)]);
    let both = Connect {
        both: true,
        ..microsoft
    };
    assert_eq!(
        connect(&mut rig, 30, 4, both, 2),
        WebReply::Failed,
        "Tasks is connected"
    );
    let task = Connect {
        slot: Slot::Task,
        ..microsoft
    };
    assert_eq!(connect(&mut rig, 40, 5, task, 2), WebReply::Failed);
}

#[test]
fn a_connect_is_refused_when_the_browser_has_no_address_the_forwarding_page_may_use() {
    let mut rig = rig();
    let fx = rig.send(
        0,
        Event::Web(WebEvent::ConnConnect {
            ticket: Ticket::new(1),
            connect: CAL,
            host: Some("evil.example.com".to_owned()),
            own: "8.8.8.8".to_owned(),
            seeds: seeds(1),
        }),
    );
    assert_eq!(reply(&fx, 1), WebReply::Failed);
    assert!(rig.app.conn_authorize_url().is_none());
}

#[test]
fn the_state_that_was_made_is_accepted_once_and_the_code_goes_to_the_redeem() {
    let mut rig = rig();
    connect(&mut rig, 0, 1, CAL, 1);
    let state = state_of(&rig);
    assert_eq!(finish(&mut rig, 1_000, 2, &state, code()), WebReply::Saved);
    assert_eq!(rig.app.conn_sign(), SignView::Redeeming(CAL));
    assert!(
        rig.app.conn_authorize_url().is_none(),
        "the address is used up"
    );
    let redeem = rig.app.conn_redeem().expect("a redeem");
    assert_eq!(redeem.connect, CAL);
    assert_eq!(redeem.code.expose(), "4/code-from-the-provider");
    assert!(rig.app.conn_redeem().is_none(), "taken once");
    assert_eq!(
        finish(&mut rig, 2_000, 3, &state, code()),
        WebReply::Failed,
        "used once"
    );
    assert!(rig.app.conn_redeem().is_none());
}

#[test]
fn the_verifier_is_the_one_whose_challenge_went_to_the_provider() {
    let mut rig = rig();
    connect(&mut rig, 0, 1, CAL, 1);
    let url = rig.app.conn_authorize_url().expect("an address").to_owned();
    let challenge = url
        .split('&')
        .find_map(|pair| pair.strip_prefix("code_challenge="))
        .expect("a challenge")
        .to_owned();
    let state = state_of(&rig);
    finish(&mut rig, 1_000, 2, &state, code());
    let redeem = rig.app.conn_redeem().expect("a redeem");
    assert_eq!(redeem.verifier.challenge(), challenge);
}

#[test]
fn a_state_that_was_not_made_is_refused_and_keeps_the_sign_in() {
    let mut rig = rig();
    connect(&mut rig, 0, 1, CAL, 1);
    let state = state_of(&rig);
    let forged = "AAAAAAAAAAAAAAAAAAAAAA.nota.local";
    assert_eq!(finish(&mut rig, 100, 2, forged, code()), WebReply::Failed);
    assert_eq!(finish(&mut rig, 200, 3, "", code()), WebReply::Failed);
    assert_eq!(rig.app.conn_sign(), SignView::Waiting(CAL));
    assert!(rig.app.conn_redeem().is_none());
    assert_eq!(finish(&mut rig, 300, 4, &state, code()), WebReply::Saved);
}

#[test]
fn a_new_connect_replaces_the_old_state() {
    let mut rig = rig();
    connect(&mut rig, 0, 1, CAL, 1);
    let old = state_of(&rig);
    connect(&mut rig, 10, 2, CAL, 2);
    let new = state_of(&rig);
    assert_ne!(old, new);
    assert_eq!(finish(&mut rig, 20, 3, &old, code()), WebReply::Failed);
    assert_eq!(finish(&mut rig, 30, 4, &new, code()), WebReply::Saved);
}

#[test]
fn a_state_is_good_for_the_wait_and_not_a_millisecond_longer() {
    let wait = P_SIGN_WAIT.get();
    let mut rig = rig();
    connect(&mut rig, 0, 1, CAL, 1);
    let state = state_of(&rig);
    assert_eq!(finish(&mut rig, wait, 2, &state, code()), WebReply::Saved);

    let mut rig = self::rig();
    connect(&mut rig, 0, 1, CAL, 1);
    let state = state_of(&rig);
    assert_eq!(
        finish(&mut rig, wait + 1, 2, &state, code()),
        WebReply::Failed
    );
    assert_eq!(rig.app.conn_sign(), SignView::Idle, "the wait is over");
    assert!(rig.app.conn_authorize_url().is_none());
    assert!(rig.app.conn_redeem().is_none());
}

#[test]
fn any_page_request_after_the_wait_forgets_it() {
    let mut rig = rig();
    connect(&mut rig, 0, 1, CAL, 1);
    rig.send(
        P_SIGN_WAIT.get() + 1,
        Event::Web(WebEvent::OutletClear {
            ticket: Ticket::new(9),
        }),
    );
    assert_eq!(rig.app.conn_sign(), SignView::Idle);
}

#[test]
fn the_providers_error_is_a_refusal_in_words_and_uses_the_state() {
    let mut rig = rig();
    connect(&mut rig, 0, 1, CAL, 1);
    let state = state_of(&rig);
    let denied = Back::Error("access_denied".to_owned());
    assert_eq!(finish(&mut rig, 10, 2, &state, denied), WebReply::Saved);
    assert_eq!(
        rig.app.conn_sign(),
        SignView::Refused {
            connect: CAL,
            why: SignRefusal::Consent
        }
    );
    assert!(rig.app.conn_redeem().is_none());
    assert_eq!(finish(&mut rig, 20, 3, &state, code()), WebReply::Failed);
}

#[test]
fn a_code_that_is_empty_or_too_long_is_a_refusal() {
    for text in [
        String::new(),
        "c".repeat(crate::params::K_CONN_SECRET_MAX + 1),
    ] {
        let mut rig = rig();
        connect(&mut rig, 0, 1, CAL, 1);
        let state = state_of(&rig);
        assert_eq!(
            finish(&mut rig, 10, 2, &state, Back::Code(Secret::new(text))),
            WebReply::Saved
        );
        assert!(matches!(rig.app.conn_sign(), SignView::Refused { .. }));
        assert!(rig.app.conn_redeem().is_none());
    }
}

#[test]
fn the_redeems_outcome_is_the_views() {
    let mut rig = rig();
    connect(&mut rig, 0, 1, CAL, 1);
    let state = state_of(&rig);
    finish(&mut rig, 10, 2, &state, code());
    rig.app.conn_sign_failed(SignRefusal::InvalidGrant);
    assert_eq!(
        rig.app.conn_sign(),
        SignView::Refused {
            connect: CAL,
            why: SignRefusal::InvalidGrant
        }
    );
    rig.app.conn_sign_done();
    assert_eq!(rig.app.conn_sign(), SignView::Idle);
}

#[test]
fn the_secrets_print_nothing() {
    let mut rig = rig();
    connect(&mut rig, 0, 1, CAL, 1);
    let state = state_of(&rig);
    let event = WebEvent::ConnFinish {
        ticket: Ticket::new(2),
        state: Secret::new(state.clone()),
        back: code(),
    };
    finish(&mut rig, 10, 2, &state, code());
    let redeem = rig.app.conn_redeem().expect("a redeem");
    let printed = format!("{event:?} {redeem:?} {:?} {:?}", seeds(9), rig.app);
    let (random, _) = state.split_once('.').expect("a state");
    for secret in [
        "4/code-from-the-provider",
        random,
        redeem.verifier.verifier(),
    ] {
        assert!(!printed.contains(secret), "{secret} in {printed}");
    }
}

#[test]
fn a_client_app_stored_by_the_settings_changes_the_ids() {
    let mut rig = Rig::new(boot());
    rig.app.client_app_stored(Kind::Google, "g-1", "", true);
    rig.app
        .client_app_stored(Kind::Microsoft, "m-1", "contoso.com", false);
    let ids = rig.app.client_ids();
    assert_eq!(ids.get(Kind::Google), Some("g-1"));
    assert!(ids.google_secret());
    assert_eq!(
        (ids.get(Kind::Microsoft), ids.tenant()),
        (Some("m-1"), "contoso.com")
    );
    rig.app.client_app_stored(Kind::Google, "", "", false);
    assert!(rig.app.client_ids().get(Kind::Google).is_none());
    assert!(!rig.app.client_ids().google_secret());
}
