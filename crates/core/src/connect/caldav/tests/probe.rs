// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The page's look at a server: the credentials it sets and forgets, the retries, the causes and another host.

use super::*;
use crate::connect::caldav::{Probe, Probed};
use crate::connect::run::Carrier;
use crate::connect::Secret;
use crate::connect::Slot;
use crate::settings::Secret as Typed;

const MARK: &str = "MARKPW-5d2a app password";

/// A scripted site that is a carrier: it notes the credentials it was given and when they were forgotten.
struct Net {
    site: Site,
    users: Vec<String>,
    passwords: Vec<String>,
    forgotten: bool,
    closed: bool,
}

impl Net {
    fn new(site: Site) -> Net {
        Net {
            site,
            users: Vec::new(),
            passwords: Vec::new(),
            forgotten: false,
            closed: false,
        }
    }
}

impl Transport for Net {
    fn send(&mut self, request: &Request, answer: &mut dyn Answer) -> Result<(), NetKind> {
        assert!(
            self.users.len() == 1 && !self.forgotten,
            "the credentials are set before the first request"
        );
        self.site.send(request, answer)
    }
}

impl Carrier for Net {
    fn set_basic(&mut self, user: &str, password: &Secret) {
        self.users.push(user.to_owned());
        self.passwords.push(password.expose().to_owned());
    }

    fn forget(&mut self) {
        self.forgotten = true;
    }

    fn close(&mut self) {
        self.closed = true;
    }
}

fn job(address: &str, slot: Slot, confirmed: Option<Host>) -> Probe {
    Probe {
        slot,
        address: address.to_owned(),
        user: "anna".to_owned(),
        password: Some(Typed::new(MARK.to_owned())),
        confirmed,
    }
}

fn ended(net: &Net) {
    assert!(
        net.forgotten && net.closed,
        "the credentials are forgotten and the connection dropped"
    );
}

#[test]
fn a_look_finds_the_collections_with_the_typed_credentials_and_forgets_them() {
    let mut net = Net::new(radicale());
    let Probed { slot, result } = job(&url(), Slot::Cal, None).run(&mut net, None);
    assert_eq!(slot, Slot::Cal);
    let Ok(Found::Collections { list, .. }) = result else {
        panic!("{result:?}");
    };
    assert_eq!(list.len(), 1);
    assert_eq!(
        (net.users.as_slice(), net.passwords.as_slice()),
        (&["anna".to_owned()][..], &[MARK.to_owned()][..])
    );
    ended(&net);
}

#[test]
fn a_connected_row_looks_with_its_own_password_when_none_was_typed() {
    let mut net = Net::new(radicale());
    let mut probe = job(&url(), Slot::Task, None);
    probe.password = None;
    let own = Secret::from_text("stored-pw").unwrap();
    let result = probe.run(&mut net, Some(&own)).result;
    assert!(
        matches!(result, Ok(Found::Collections { .. })),
        "{result:?}"
    );
    assert_eq!(net.passwords, ["stored-pw"]);
    ended(&net);
}

#[test]
fn no_password_at_all_is_a_refused_login_and_no_request() {
    let mut net = Net::new(radicale());
    let mut probe = job(&url(), Slot::Cal, None);
    probe.password = None;
    assert_eq!(probe.run(&mut net, None).result, Err(Cause::Login));
    assert!(net.site.seen.is_empty() && net.users.is_empty());
}

#[test]
fn a_request_that_may_clear_is_asked_again_up_to_the_tries_and_then_it_is_unreachable() {
    let replies = vec![Reply::Net(NetKind::Timeout); P_CONN_TRIES as usize];
    let mut net = Net::new(Site::new().then("0 /.well-known/caldav", replies));
    let result = job(&url(), Slot::Cal, None).run(&mut net, None).result;
    assert_eq!(result, Err(Cause::Unreachable));
    assert_eq!(net.site.seen.len(), P_CONN_TRIES as usize);
    ended(&net);
    let mut once = Net::new(
        Site::new()
            .then(
                "0 /.well-known/caldav",
                vec![Reply::Net(NetKind::Timeout), Reply::Redirect(301, "/")],
            )
            .on("0 /", xml(RADICALE_ROOT))
            .on("0 /user/", xml(RADICALE_HOME))
            .on("1 /user/", xml(RADICALE_LIST)),
    );
    let result = job(&url(), Slot::Cal, None).run(&mut once, None).result;
    assert!(
        matches!(result, Ok(Found::Collections { .. })),
        "a try that clears is not a failure: {result:?}"
    );
}

#[test]
fn the_causes_come_through() {
    let cases = [
        (Reply::Plain(401), Cause::Login),
        (Reply::Net(NetKind::CertVerify), Cause::Certificate),
        (Reply::Plain(500), Cause::Unreachable),
    ];
    for (reply, cause) in cases {
        let mut net = Net::new(Site::new().on("0 /.well-known/caldav", reply));
        assert_eq!(
            job(&url(), Slot::Cal, None).run(&mut net, None).result,
            Err(cause)
        );
        ended(&net);
    }
    let mut net = Net::new(radicale());
    let task = job(&format!("{}/user/calendar/", url()), Slot::Task, None);
    let mut calendar = Net::new(Site::new().on("0 /user/calendar/", xml(RADICALE_CALENDAR)));
    assert_eq!(
        task.run(&mut calendar, None).result,
        Err(Cause::NoCollection)
    );
    let _ = &mut net;
}

#[test]
fn another_host_is_not_asked_before_the_user_agrees_and_then_it_is() {
    let site = || {
        Site::new()
            .on(
                "0 /.well-known/caldav",
                Reply::Redirect(301, "https://p12.dav.example.test/"),
            )
            .at("p12.dav.example.test", "0 /", xml(RADICALE_ROOT))
            .at("p12.dav.example.test", "0 /user/", xml(RADICALE_HOME))
            .at("p12.dav.example.test", "1 /user/", xml(RADICALE_LIST))
    };
    let mut net = Net::new(site());
    let Ok(Found::Moved(moved)) = job(&url(), Slot::Cal, None).run(&mut net, None).result else {
        panic!("no move");
    };
    assert_eq!(moved.host.name(), "p12.dav.example.test");
    assert_eq!(net.site.seen.len(), 1, "nothing went to the other host");
    ended(&net);
    let mut agreed = Net::new(site());
    let probe = job(&moved.url(), Slot::Cal, Some(moved.host.clone()));
    let Ok(Found::Collections { host, list }) = probe.run(&mut agreed, None).result else {
        panic!("not found");
    };
    assert_eq!((host, list.len()), (moved.host, 1));
}

#[test]
fn a_bad_address_is_unreachable_and_debug_holds_no_text() {
    let mut net = Net::new(radicale());
    assert_eq!(
        job("http://dav.example.test", Slot::Cal, None)
            .run(&mut net, None)
            .result,
        Err(Cause::Unreachable)
    );
    let probe = job(&url(), Slot::Cal, None);
    let shown = format!(
        "{probe:?}{:?}",
        Probed {
            slot: Slot::Cal,
            result: Err(Cause::Login)
        }
    );
    assert!(
        !shown.contains(MARK) && !shown.contains("anna") && !shown.contains(SITE),
        "{shown}"
    );
}
