// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! The sign-in redeemed on the whole device: the browser's return becomes a `WebMode` session whose turn redeems the code at
//! Microsoft's token endpoint (`FakeGraph`, over the board's driver), the refresh token and the row are written in one go, the access
//! token stays on the `tx` thread, a refusal or a failure shows in the group, a renewed refresh token is stored once at the end of the
//! row's turn, `invalid_grant` on a renewal is the problem *sign-in expired or revoked*, the account's lists are asked for the choose
//! step and a Google disconnect takes its sign-in back first.

mod common;

use common::conn::device;
use common::outlet::web_on_home;
use nota_core::connect::oauth::{Connect, FORWARDING_PAGE};
use nota_core::connect::{
    Back, Chosen, ConnState, ConnStore, Kind, Problem, Seeds, SignRefusal, SignView, Slot,
};
use nota_core::settings::{Secret, SettingsChange};
use nota_core::time::UnixSecs;
use nota_core::web::{ConnAsk, Ticket, WebEvent, WebReply};
use nota_sim::connect::graph::{Fault, Route, Target};
use nota_sim::connect::{Call, FakeGraph, Order, Said, TokenCall};
use nota_sim::{ms, Persistence, World};

const CAL: Connect = Connect {
    slot: Slot::Cal,
    kind: Kind::Microsoft,
    both: false,
};
const BOTH: Connect = Connect { both: true, ..CAL };
const CLIENT: &str = "ms-client";

fn graph() -> FakeGraph {
    use nota_core::connect::conv::Host;
    let mut graph = FakeGraph::new(
        Host::new("graph.microsoft.com", 443).unwrap(),
        Host::new("login.microsoftonline.com", 443).unwrap(),
    );
    graph.set_client(CLIENT, None);
    graph.set_account("Alice Example", "alice@example.test");
    graph
}

fn home() -> World {
    let mut world = device(vec![], [None, None]);
    web_on_home(&mut world);
    world.graph = Some(graph());
    world
}

fn ask(world: &mut World, n: u32, event: WebEvent) -> Option<WebReply> {
    world.request(event);
    world.run_for(ms(300));
    world.reply_to(Ticket::new(n))
}

/// An ask whose answer comes after a session (the take-back, the lists).
fn ask_after_session(world: &mut World, n: u32, event: WebEvent) -> Option<WebReply> {
    world.request(event);
    world.run_for(ms(30_000));
    world.reply_to(Ticket::new(n))
}

fn save_app(world: &mut World, n: u32, kind: Kind, id: &str) {
    let change = SettingsChange::ClientApp {
        kind,
        id: id.to_owned(),
        tenant: String::new(),
        secret: None,
    };
    let event = WebEvent::Settings {
        ticket: Ticket::new(n),
        change,
    };
    assert_eq!(ask(world, n, event), Some(WebReply::Saved));
}

fn query(url: &str, name: &str) -> String {
    let query = url.split_once('?').expect("a query").1;
    let value = query
        .split('&')
        .find_map(|pair| pair.strip_prefix(&format!("{name}=")))
        .expect("a parameter");
    nota_core::text::pct::decode(value, 4096).expect("decodes")
}

/// Connect, the provider's sign-in page (the fake gives the code the browser would bring), the browser's return.
fn sign_in(world: &mut World, n: u32, connect: Connect) -> String {
    let event = WebEvent::ConnConnect {
        ticket: Ticket::new(n),
        connect,
        host: Some("nota.local".to_owned()),
        own: "192.168.1.9".to_owned(),
        seeds: Seeds::new(std::array::from_fn(|i| u64::from(n) * 1000 + i as u64)),
    };
    assert_eq!(ask(world, n, event), Some(WebReply::Saved));
    let url = world
        .app
        .conn_authorize_url()
        .expect("an address")
        .to_owned();
    let code = world.graph.as_mut().expect("a graph").authorize(
        FORWARDING_PAGE,
        &query(&url, "scope"),
        &query(&url, "code_challenge"),
    );
    let state = query(&url, "state");
    let event = WebEvent::ConnFinish {
        ticket: Ticket::new(n + 1),
        state: Secret::new(state),
        back: Back::Code(Secret::new(code.clone())),
    };
    assert_eq!(ask(world, n + 1, event), Some(WebReply::Saved));
    code
}

fn rows(world: &World) -> [Option<Kind>; 2] {
    [Slot::Cal, Slot::Task].map(|slot| world.app.connection(slot).map(|s| s.kind))
}

fn secret_of(world: &World, slot: Slot) -> Option<String> {
    world.conn_secrets[usize::from(slot.number()) - 1]
        .as_ref()
        .map(|s| s.expose().clone())
}

#[test]
fn a_good_code_makes_the_row_with_its_refresh_token_and_the_label() {
    let mut world = home();
    save_app(&mut world, 1, Kind::Microsoft, CLIENT);
    sign_in(&mut world, 2, CAL);
    world.run_for(ms(5_000));
    assert_eq!(rows(&world), [Some(Kind::Microsoft), None]);
    assert_eq!(world.app.conn_sign(), SignView::Idle);
    let settings = world.app.connection(Slot::Cal).expect("the row");
    assert_eq!(settings.label, "alice@example.test");
    assert!(!settings.same_account);
    let stored = secret_of(&world, Slot::Cal).expect("a refresh token in the settings");
    assert!(!stored.is_empty());
    assert_eq!(world.graph.as_ref().unwrap().redeemed(), 1);
    assert_eq!(world.tls.beside_conn(), 0);
}

#[test]
fn one_sign_in_for_both_rows_makes_the_tasks_row_on_the_same_account() {
    let mut world = home();
    save_app(&mut world, 1, Kind::Microsoft, CLIENT);
    sign_in(&mut world, 2, BOTH);
    world.run_for(ms(5_000));
    assert_eq!(rows(&world), [Some(Kind::Microsoft), Some(Kind::Microsoft)]);
    let task = world.app.connection(Slot::Task).expect("the tasks row");
    assert!(
        task.same_account,
        "the tasks row signs in with the calendar's account"
    );
    assert_eq!(task.label, "alice@example.test");
    assert!(secret_of(&world, Slot::Cal).is_some());
    assert!(
        secret_of(&world, Slot::Task).is_none(),
        "one token serves both rows: no second copy"
    );
}

#[test]
fn a_refused_code_shows_why_and_makes_no_row() {
    let mut world = home();
    save_app(&mut world, 1, Kind::Microsoft, CLIENT);
    world
        .graph
        .as_mut()
        .unwrap()
        .script(Target::Token, [Fault::oauth("invalid_grant", 70008)]);
    sign_in(&mut world, 2, CAL);
    world.run_for(ms(5_000));
    assert_eq!(rows(&world), [None, None]);
    assert_eq!(
        world.app.conn_sign(),
        SignView::Refused {
            connect: CAL,
            why: SignRefusal::InvalidGrant
        }
    );
    assert!(secret_of(&world, Slot::Cal).is_none());
    assert!(world.app.conn_redeem().is_none(), "the code is used once");
}

#[test]
fn a_denied_consent_and_an_admin_policy_are_told_apart() {
    for (word, code, why) in [
        ("consent_required", 65001, SignRefusal::Consent),
        ("access_denied", 90094, SignRefusal::Admin),
    ] {
        let mut world = home();
        save_app(&mut world, 1, Kind::Microsoft, CLIENT);
        world
            .graph
            .as_mut()
            .unwrap()
            .script(Target::Token, [Fault::oauth(word, code)]);
        sign_in(&mut world, 2, CAL);
        world.run_for(ms(5_000));
        assert_eq!(rows(&world), [None, None], "{word}");
        assert_eq!(
            world.app.conn_sign(),
            SignView::Refused { connect: CAL, why },
            "{word}"
        );
    }
}

#[test]
fn a_server_that_is_busy_is_tried_again_with_the_same_code() {
    for busy in [
        Fault::Status(503),
        Fault::Throttled {
            status: 429,
            retry_after: 5,
        },
    ] {
        let mut world = home();
        save_app(&mut world, 1, Kind::Microsoft, CLIENT);
        world
            .graph
            .as_mut()
            .unwrap()
            .script(Target::Token, [busy.clone()]);
        sign_in(&mut world, 2, CAL);
        world.run_for(ms(60_000));
        assert_eq!(
            rows(&world),
            [Some(Kind::Microsoft), None],
            "{busy:?} is not the code's refusal"
        );
        assert_eq!(world.graph.as_ref().unwrap().redeemed(), 1);
    }
}

#[test]
fn a_lost_connection_for_good_is_no_connection_and_not_a_refusal() {
    let mut world = home();
    save_app(&mut world, 1, Kind::Microsoft, CLIENT);
    world.graph.as_mut().unwrap().set_down(Fault::Status(503));
    sign_in(&mut world, 2, CAL);
    world.run_for(ms(120_000));
    assert_eq!(rows(&world), [None, None]);
    match world.app.conn_sign() {
        SignView::Refused {
            why: SignRefusal::Other(word),
            ..
        } => assert_eq!(word.as_str(), "no_connection"),
        other => panic!("{other:?}"),
    }
    assert_eq!(world.tls.beside_conn(), 0);
}

fn requests_to(world: &World, route: Route) -> usize {
    world.graph.as_ref().unwrap().of(route).len()
}

/// Signed in, the calendar chosen on the card, the device started again (a new process: nothing held but the flash and the card).
fn chosen() -> World {
    let mut world = home();
    save_app(&mut world, 1, Kind::Microsoft, CLIENT);
    sign_in(&mut world, 2, CAL);
    world.run_for(ms(5_000));
    let settings = world.app.connection(Slot::Cal).expect("the row").clone();
    let id = world.graph.as_mut().unwrap().add_calendar("Work", true);
    let mut state = ConnState::new(Kind::Microsoft, settings.epoch, UnixSecs::new(0));
    state.cal = Some(Chosen {
        id,
        name: "Work".to_owned(),
    });
    world.store_conn(&ConnStore::Save {
        slot: Slot::Cal,
        state: Box::new(state),
    });
    let mut world = world.reboot(Persistence::Synced);
    world.net.in_range = vec![nota_sim::home()];
    world.store_latency = ms(100);
    world.start();
    world.run_for(ms(3_000));
    world
}

fn sync_now(world: &mut World, n: u32) {
    let event = WebEvent::ConnSyncNow {
        ticket: Ticket::new(n),
    };
    assert_eq!(ask(world, n, event), Some(WebReply::Saved));
    world.run_for(ms(20_000));
}

#[test]
fn a_session_renews_the_access_at_the_rows_first_request_and_stores_the_new_refresh_token_once() {
    let mut world = chosen();
    web_on_home(&mut world);
    world.run_for(ms(20_000));
    let first = secret_of(&world, Slot::Cal).expect("a refresh token");
    assert_eq!(
        requests_to(&world, Route::Token),
        2,
        "the redeem and one renewal"
    );
    assert_eq!(requests_to(&world, Route::CalendarView), 1);
    assert_eq!(world.secret_writes, 1, "the renewed token is written once");
    assert_ne!(secret_of(&world, Slot::Cal).as_deref(), Some("refresh-0"));
    // strict rotation: the old token is dead, so a second renewal works only with the stored one
    sync_now(&mut world, 10);
    assert_eq!(requests_to(&world, Route::Token), 3);
    assert_eq!(world.secret_writes, 2);
    assert_ne!(secret_of(&world, Slot::Cal), Some(first));
    assert!(world.app.conn_state(Slot::Cal).unwrap().problem.is_none());
}

#[test]
fn an_answer_with_no_new_refresh_token_writes_nothing() {
    let mut world = chosen();
    world
        .graph
        .as_mut()
        .unwrap()
        .set_rotation(nota_sim::connect::graph::Rotation::Absent);
    let before = secret_of(&world, Slot::Cal);
    web_on_home(&mut world);
    world.run_for(ms(20_000));
    assert_eq!(requests_to(&world, Route::Token), 2);
    assert_eq!(world.secret_writes, 0);
    assert_eq!(secret_of(&world, Slot::Cal), before);
}

#[test]
fn a_revoked_grant_is_the_problem_sign_in_expired_and_the_row_asks_no_more() {
    let mut world = chosen();
    world.graph.as_mut().unwrap().revoke_grants();
    web_on_home(&mut world);
    world.run_for(ms(20_000));
    let state = world.app.conn_state(Slot::Cal).expect("the state");
    assert_eq!(
        state.problem.as_ref().map(|p| p.class),
        Some(Problem::Revoked)
    );
    assert_eq!(requests_to(&world, Route::Token), 2);
    assert_eq!(requests_to(&world, Route::CalendarView), 0);
    assert_eq!(world.secret_writes, 0);
    // a stopped connection makes no request in the next session either
    let event = WebEvent::ConnSyncNow {
        ticket: Ticket::new(10),
    };
    assert_eq!(ask(&mut world, 10, event), Some(WebReply::Failed));
    assert_eq!(requests_to(&world, Route::Token), 2);
}

#[test]
fn a_busy_token_endpoint_on_a_renewal_is_not_a_problem() {
    let mut world = chosen();
    world
        .graph
        .as_mut()
        .unwrap()
        .script(Target::Token, [Fault::Status(503)]);
    web_on_home(&mut world);
    world.run_for(ms(60_000));
    let state = world.app.conn_state(Slot::Cal).expect("the state");
    assert!(state.problem.is_none(), "{:?}", state.problem);
    assert_eq!(requests_to(&world, Route::CalendarView), 1);
}

#[test]
fn the_choose_step_asks_for_the_accounts_calendars() {
    let mut world = chosen();
    web_on_home(&mut world);
    world.run_for(ms(20_000));
    world.graph.as_mut().unwrap().add_calendar("Family", true);
    let event = WebEvent::Conn {
        ticket: Ticket::new(20),
        slot: Slot::Cal,
        ask: ConnAsk::List,
    };
    assert_eq!(ask(&mut world, 20, event), Some(WebReply::Saved));
    world.run_for(ms(20_000));
    let offered = world.app.conn_offered(Slot::Cal).expect("the lists");
    let names: Vec<&str> = offered.iter().map(|l| l.name.as_str()).collect();
    assert_eq!(names, ["Work", "Family"]);
    assert!(!world.app.conn_listing(Slot::Cal));
    assert_eq!(world.tls.beside_conn(), 0);
}

#[test]
fn a_microsoft_disconnect_asks_the_provider_for_nothing() {
    let mut world = chosen();
    web_on_home(&mut world);
    world.run_for(ms(20_000));
    let tokens = requests_to(&world, Route::Token);
    let event = WebEvent::Conn {
        ticket: Ticket::new(30),
        slot: Slot::Cal,
        ask: ConnAsk::Disconnect,
    };
    assert_eq!(ask(&mut world, 30, event), Some(WebReply::Saved));
    world.run_for(ms(5_000));
    assert!(world.app.connection(Slot::Cal).is_none());
    assert!(secret_of(&world, Slot::Cal).is_none());
    assert_eq!(requests_to(&world, Route::Token), tokens);
}

fn google_home() -> World {
    let mut world = device(
        vec![],
        [
            Some((
                Kind::Google,
                Some(common::conn::state(Kind::Google, Some(1))),
            )),
            None,
        ],
    );
    world.conn_secrets[0] = Some(Secret::new("refresh-google".to_owned()));
    web_on_home(&mut world);
    world.run_for(ms(60_000));
    world
}

fn disconnect(world: &mut World) -> Option<WebReply> {
    let event = WebEvent::Conn {
        ticket: Ticket::new(30),
        slot: Slot::Cal,
        ask: ConnAsk::Disconnect,
    };
    ask_after_session(world, 30, event)
}

fn revokes(world: &mut World) -> usize {
    world
        .remote(Slot::Cal)
        .requests()
        .iter()
        .filter(|seen| seen.order == Order::Token(TokenCall::Revoke))
        .count()
}

#[test]
fn a_google_disconnect_takes_the_sign_in_back_before_the_row_goes() {
    let mut world = google_home();
    assert_eq!(disconnect(&mut world), Some(WebReply::Saved));
    assert_eq!(revokes(&mut world), 1, "the take-back was asked once");
    assert!(world.app.connection(Slot::Cal).is_none());
    assert!(secret_of(&world, Slot::Cal).is_none());
}

#[test]
fn a_google_disconnect_goes_through_although_the_provider_does_not_answer() {
    let mut world = google_home();
    world.remote(Slot::Cal).script(
        Call::Token,
        [Said::Fail(nota_core::connect::conv::Failure::Net(
            nota_core::transcribe::answer::NetKind::Timeout,
        ))],
    );
    assert_eq!(disconnect(&mut world), Some(WebReply::Saved));
    assert_eq!(revokes(&mut world), 1);
    assert!(
        world.app.connection(Slot::Cal).is_none(),
        "a disconnect does not wait for the provider"
    );
}

fn google_state(world: &World) -> nota_core::connect::ConnState {
    world.app.conn_state(Slot::Cal).expect("the state").clone()
}

fn google_with_token(script: Vec<Said>) -> World {
    let mut world = device(
        vec![],
        [
            Some((
                Kind::Google,
                Some(common::conn::state(Kind::Google, Some(1))),
            )),
            None,
        ],
    );
    world.conn_secrets[0] = Some(Secret::new("refresh-google".to_owned()));
    world.remote(Slot::Cal).script(Call::Token, script);
    web_on_home(&mut world);
    world.run_for(ms(90_000));
    world
}

#[test]
fn every_class_of_a_token_call_is_the_phases_class() {
    use nota_core::connect::conv::Failure;
    use nota_core::connect::Outcome;
    use nota_core::transcribe::answer::NetKind;
    // (what the token endpoint says, the problem it makes, if any)
    let cases: Vec<(Said, Option<Problem>)> = vec![
        (Said::TryAgain, None),
        (Said::Throttled(5), None),
        (Said::Fail(Failure::Net(NetKind::Timeout)), None),
        (Said::Fail(Failure::Net(NetKind::Dns)), None),
        (Said::Problem(Problem::Revoked), Some(Problem::Revoked)),
        (
            Said::Fail(Failure::Net(NetKind::CertVerify)),
            Some(Problem::Certificate),
        ),
    ];
    for (said, problem) in cases {
        let world = google_with_token(vec![said.clone()]);
        let state = google_state(&world);
        assert_eq!(state.problem.as_ref().map(|p| p.class), problem, "{said:?}");
        if problem.is_none() {
            // the renewal is made again inside the session, and the read goes on
            assert_eq!(state.last.result, Some(Outcome::Ok), "{said:?}");
        }
    }
}

#[test]
fn a_redeem_the_generic_other_side_refuses_is_shown_and_one_it_cannot_answer_is_tried_again() {
    let mut world = home();
    save_app(&mut world, 1, Kind::Microsoft, CLIENT);
    world.graph = None;
    world
        .remote(Slot::Cal)
        .script(Call::Token, [Said::TryAgain, Said::Ok]);
    sign_in_without_fake(&mut world, 2, CAL);
    world.run_for(ms(60_000));
    assert_eq!(rows(&world), [Some(Kind::Microsoft), None]);
    let tries = world
        .remote(Slot::Cal)
        .requests()
        .iter()
        .filter(|seen| seen.order == Order::Token(TokenCall::Redeem))
        .count();
    assert_eq!(tries, 2, "the same code was sent again");
}

/// Connect and the return with a code of the test's own (no stand-in gave it).
fn sign_in_without_fake(world: &mut World, n: u32, connect: Connect) {
    let event = WebEvent::ConnConnect {
        ticket: Ticket::new(n),
        connect,
        host: Some("nota.local".to_owned()),
        own: "192.168.1.9".to_owned(),
        seeds: Seeds::new(std::array::from_fn(|i| u64::from(n) * 1000 + i as u64)),
    };
    assert_eq!(ask(world, n, event), Some(WebReply::Saved));
    let url = world
        .app
        .conn_authorize_url()
        .expect("an address")
        .to_owned();
    let event = WebEvent::ConnFinish {
        ticket: Ticket::new(n + 1),
        state: Secret::new(query(&url, "state")),
        back: Back::Code(Secret::new("a-code".to_owned())),
    };
    assert_eq!(ask(world, n + 1, event), Some(WebReply::Saved));
}

#[test]
fn the_token_lengths_the_fake_gives_fit_the_limits_and_longer_ones_are_refused_whole() {
    let mut world = home();
    save_app(&mut world, 1, Kind::Microsoft, CLIENT);
    world.graph.as_mut().unwrap().set_token_lengths(
        nota_core::params::K_CONN_ACCESS_MAX,
        nota_core::params::K_CONN_SECRET_MAX,
    );
    sign_in(&mut world, 2, CAL);
    world.run_for(ms(5_000));
    assert_eq!(
        rows(&world),
        [Some(Kind::Microsoft), None],
        "tokens at the limits fit"
    );
    let mut world = home();
    save_app(&mut world, 1, Kind::Microsoft, CLIENT);
    world
        .graph
        .as_mut()
        .unwrap()
        .set_token_lengths(nota_core::params::K_CONN_ACCESS_MAX + 1, 100);
    sign_in(&mut world, 2, CAL);
    world.run_for(ms(5_000));
    assert_eq!(rows(&world), [None, None]);
    assert!(matches!(
        world.app.conn_sign(),
        SignView::Refused {
            why: SignRefusal::Other(_),
            ..
        }
    ));
}

fn sweep(world: &World, marks: &[&str]) {
    let mut places = vec![
        ("effects", format!("{:?}", world.effects.items())),
        ("events", format!("{:?}", world.events.items())),
        ("changes", format!("{:?}", world.changes.items())),
        ("replies", format!("{:?}", world.replies.items())),
        ("frames", format!("{:?}", world.frames.items())),
    ];
    for (_, live, synced) in world.card().snapshot().files {
        places.push(("a card file", String::from_utf8_lossy(&live).into_owned()));
        places.push(("a card file", String::from_utf8_lossy(&synced).into_owned()));
    }
    for (what, text) in places {
        for mark in marks {
            assert!(!text.contains(mark), "{what} holds a secret");
        }
    }
}

/// The code, the state and the refresh tokens the settings hold are in no effect, event, change, reply, frame or file of the card,
/// before and after a session that renewed the access.
#[test]
fn a_redeem_and_a_renewal_leave_no_code_or_token_in_any_log_screen_or_file() {
    let mut world = home();
    save_app(&mut world, 1, Kind::Microsoft, CLIENT);
    let code = sign_in(&mut world, 2, CAL);
    world.run_for(ms(5_000));
    let first = secret_of(&world, Slot::Cal).expect("a refresh token");
    sweep(&world, &[code.as_str(), first.as_str()]);
    let id = world.graph.as_mut().unwrap().add_calendar("Work", true);
    let mut state = ConnState::new(
        Kind::Microsoft,
        world.app.connection(Slot::Cal).unwrap().epoch,
        UnixSecs::new(0),
    );
    state.cal = Some(Chosen {
        id,
        name: "Work".to_owned(),
    });
    world.store_conn(&ConnStore::Save {
        slot: Slot::Cal,
        state: Box::new(state),
    });
    let mut world = world.reboot(Persistence::Synced);
    world.net.in_range = vec![nota_sim::home()];
    world.store_latency = ms(100);
    world.start();
    world.run_for(ms(3_000));
    web_on_home(&mut world);
    world.run_for(ms(20_000));
    let renewed = secret_of(&world, Slot::Cal).expect("a refresh token");
    assert_ne!(first, renewed, "control: the renewal rotated the token");
    sweep(&world, &[code.as_str(), first.as_str(), renewed.as_str()]);
}
