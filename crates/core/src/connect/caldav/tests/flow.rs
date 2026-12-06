// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The requests discovery sends and how it ends: redirects, other hosts, the four causes, the bounds.

use super::*;
use crate::connect::caldav::Moved;
use crate::connect::conv::{Class, Host};
use crate::connect::Problem;
use crate::params::{K_CONN_BODY_MAX, K_CONN_REDIRECTS};

fn found(run: Run) -> (Host, Vec<(String, bool, bool)>) {
    match run.result {
        Ok(Found::Collections { host, list }) => (
            host,
            list.into_iter()
                .map(|c| (c.id, c.events, c.tasks))
                .collect(),
        ),
        other => panic!("not found: {other:?}"),
    }
}

#[test]
fn a_bare_address_goes_well_known_principal_home_listing() {
    let mut site = radicale();
    let run = discover(&url(), Want::Events, &mut site);
    assert_eq!(
        site.paths(),
        [
            "dav.example.test 0 /.well-known/caldav",
            "dav.example.test 0 /",
            "dav.example.test 0 /user/",
            "dav.example.test 1 /user/",
        ]
    );
    assert!(site.seen.iter().all(|s| s.auth == Auth::Basic));
    assert!(site.seen[0].body.contains("current-user-principal"));
    assert!(site.seen[3].body.contains("current-user-privilege-set"));
    let (host, list) = found(run);
    assert_eq!(host, Host::new(SITE, 443).unwrap());
    assert_eq!(list, [("/user/calendar/".to_owned(), true, false)]);
}

#[test]
fn tasks_get_the_task_collection_of_the_same_account() {
    let mut site = radicale();
    let (_, list) = found(discover(&url(), Want::Tasks, &mut site));
    assert_eq!(list, [("/user/tasks/".to_owned(), false, true)]);
}

#[test]
fn the_token_of_the_listing_comes_with_the_collection() {
    let mut site = radicale();
    let Ok(Found::Collections { list, .. }) = discover(&url(), Want::Events, &mut site).result
    else {
        panic!("no collections");
    };
    assert_eq!(list[0].name, "Seed calendar");
    let token = list[0].token.as_deref().unwrap();
    assert!(token.starts_with("http://radicale.org/ns/sync/"));
    let debug = format!("{:?}", list[0]);
    assert!(
        !debug.contains("Seed") && !debug.contains("radicale.org"),
        "{debug}"
    );
}

#[test]
fn every_piece_size_gives_the_same_answer() {
    let mut whole = radicale();
    let want = found(discover(&url(), Want::Events, &mut whole));
    for piece in [1, 2, 3, 7, 64, 100_000] {
        let mut site = radicale();
        site.piece = piece;
        assert_eq!(
            found(discover(&url(), Want::Events, &mut site)),
            want,
            "{piece}"
        );
    }
}

#[test]
fn an_address_that_is_a_calendar_is_accepted_directly() {
    let address = format!("{}/user/calendar/", url());
    let mut site = Site::new().on("0 /user/calendar/", xml(RADICALE_CALENDAR));
    let (_, list) = found(discover(&address, Want::Events, &mut site));
    assert_eq!(list, [("/user/calendar/".to_owned(), true, false)]);
    assert_eq!(site.seen.len(), 1);
}

#[test]
fn a_calendar_of_the_other_kind_is_no_collection() {
    let address = format!("{}/user/calendar/", url());
    let mut site = Site::new().on("0 /user/calendar/", xml(RADICALE_CALENDAR));
    let run = discover(&address, Want::Tasks, &mut site);
    assert_eq!(run.result, Err(Cause::NoCollection));
}

#[test]
fn an_address_that_is_a_home_is_listed() {
    let address = format!("{}/user/", url());
    let probe = RADICALE_HOME.replace(
        "<C:calendar-home-set><href>/user/</href></C:calendar-home-set>",
        "<resourcetype><collection /></resourcetype>",
    );
    let mut site = Site::new()
        .on("0 /user/", xml(&probe))
        .on("1 /user/", xml(RADICALE_LIST));
    let (_, list) = found(discover(&address, Want::Tasks, &mut site));
    assert_eq!(list, [("/user/tasks/".to_owned(), false, true)]);
}

#[test]
fn a_missing_well_known_falls_back_to_the_address_as_typed() {
    let mut site = Site::new()
        .on("0 /", xml(RADICALE_ROOT))
        .on("0 /user/", xml(RADICALE_HOME))
        .on("1 /user/", xml(RADICALE_LIST));
    let (_, list) = found(discover(&url(), Want::Events, &mut site));
    assert_eq!(list.len(), 1);
    assert_eq!(
        site.paths()[..2],
        [
            "dav.example.test 0 /.well-known/caldav",
            "dav.example.test 0 /"
        ]
    );
}

#[test]
fn a_well_known_that_wants_a_login_is_not_a_missing_one() {
    let mut site = Site::new().on("0 /.well-known/caldav", Reply::Plain(401));
    let run = discover(&url(), Want::Events, &mut site);
    assert_eq!(run.result, Err(Cause::Login));
    assert_eq!(site.seen.len(), 1);
}

#[test]
fn the_principal_and_the_homes_of_the_rfc_example() {
    let https = |text: &str| text.replace("http://cal.example.com", &url());
    let mut site = Site::new()
        .on(
            "0 /.well-known/caldav",
            Reply::Redirect(301, "/principals/users/bernard/"),
        )
        .on("0 /principals/users/bernard/", xml(&https(RFC_HOME_SET)))
        .on("1 /home/bernard/calendars/", xml(RFC_COLLECTIONS))
        .on("1 /home/bernard/shared/", xml(SABRE_COLLECTIONS));
    let (_, list) = found(discover(&url(), Want::Tasks, &mut site));
    assert_eq!(
        site.paths()[2..],
        [
            "dav.example.test 1 /home/bernard/calendars/",
            "dav.example.test 1 /home/bernard/shared/",
        ]
    );
    assert_eq!(
        list,
        [
            ("/home/bernard/calendars/work/".to_owned(), true, true),
            (
                "/remote.php/dav/calendars/user/personal/".to_owned(),
                true,
                true
            ),
        ]
    );
}

#[test]
fn a_redirect_inside_the_host_is_followed_up_to_the_limit() {
    let mut site = radicale().on(
        "0 /.well-known/caldav",
        Reply::Redirect(307, "https://dav.example.test/dav/"),
    );
    site = site.on("0 /dav/", Reply::Redirect(302, "/"));
    let (_, list) = found(discover(&url(), Want::Events, &mut site));
    assert_eq!(list.len(), 1);

    let mut chain = Site::new();
    for hop in 0..=K_CONN_REDIRECTS {
        let from = if hop == 0 {
            "/.well-known/caldav".to_owned()
        } else {
            format!("/hop{hop}")
        };
        let to: &'static str = Box::leak(format!("/hop{}", hop + 1).into_boxed_str());
        chain = chain.on(&format!("0 {from}"), Reply::Redirect(302, to));
    }
    let run = discover(&url(), Want::Events, &mut chain);
    assert_eq!(run.result, Err(Cause::Unreachable));
    assert_eq!(run.failed, [Class::Problem(Problem::Server)]);
    assert_eq!(chain.seen.len() as u32, K_CONN_REDIRECTS + 1);
}

#[test]
fn exactly_the_limit_of_redirects_still_works() {
    let mut site = radicale().on("0 /.well-known/caldav", Reply::Redirect(301, "/a"));
    site = site
        .on("0 /a", Reply::Redirect(301, "/b"))
        .on("0 /b", Reply::Redirect(301, "/"));
    assert_eq!(K_CONN_REDIRECTS, 3);
    let (_, list) = found(discover(&url(), Want::Events, &mut site));
    assert_eq!(list.len(), 1);
}

#[test]
fn a_redirect_to_another_host_is_returned_and_nothing_is_sent_there() {
    let mut site = Site::new().on(
        "0 /.well-known/caldav",
        Reply::Redirect(301, "https://p12.other.test/dav/"),
    );
    let run = discover(&url(), Want::Events, &mut site);
    let Ok(Found::Moved(moved)) = run.result else {
        panic!("not moved: {:?}", run.result);
    };
    assert_eq!(moved.host, Host::new("p12.other.test", 443).unwrap());
    assert_eq!(moved.path, "/dav/");
    assert_eq!(moved.url(), "https://p12.other.test/dav/");
    assert_eq!(site.seen.len(), 1);
}

#[test]
fn a_redirect_to_another_port_is_another_host() {
    let mut site = Site::new().on(
        "0 /.well-known/caldav",
        Reply::Redirect(301, "https://dav.example.test:8443/dav/"),
    );
    let run = discover(&url(), Want::Events, &mut site);
    assert!(
        matches!(run.result, Ok(Found::Moved(_))),
        "{:?}",
        run.result
    );
}

#[test]
fn a_user_name_in_a_redirect_does_not_pass_for_the_host() {
    let mut site = Site::new().on(
        "0 /.well-known/caldav",
        Reply::Redirect(301, "https://dav.example.test@evil.test/dav/"),
    );
    let Ok(Found::Moved(moved)) = discover(&url(), Want::Events, &mut site).result else {
        panic!("not moved");
    };
    assert_eq!(moved.host, Host::new("evil.test", 443).unwrap());
    assert_eq!(moved.url(), "https://evil.test/dav/");
}

#[test]
fn a_redirect_that_leaves_https_or_has_no_target_is_unreachable() {
    for to in ["http://dav.example.test/dav/", "dav/", "//evil.test/x"] {
        let mut site = Site::new().on("0 /.well-known/caldav", Reply::Redirect(301, to));
        let run = discover(&url(), Want::Events, &mut site);
        assert_eq!(run.result, Err(Cause::Unreachable), "{to}");
        assert_eq!(site.seen.len(), 1, "{to}");
    }
    let mut site = Site::new().on("0 /.well-known/caldav", Reply::Plain(301));
    assert_eq!(
        discover(&url(), Want::Events, &mut site).result,
        Err(Cause::Unreachable)
    );
}

#[test]
fn the_confirmed_host_is_followed_and_holds_the_collections() {
    let other = Host::new("p12.other.test", 443).unwrap();
    let moved = Moved {
        host: other.clone(),
        path: "/dav/".to_owned(),
    };
    let mut site = Site::new()
        .at("p12.other.test", "0 /dav/", xml(RADICALE_ROOT))
        .at("p12.other.test", "0 /user/", xml(RADICALE_HOME))
        .at("p12.other.test", "1 /user/", xml(RADICALE_LIST));
    let mut discovery = Discovery::new(&moved.url(), Want::Events, Some(&other)).unwrap();
    let run = drive(&mut discovery, &hosts(&url(), Some(&other)), &mut site);
    let (host, list) = found(run);
    assert_eq!(host, other);
    assert_eq!(list.len(), 1);
}

#[test]
fn a_home_on_another_host_is_returned_for_the_user_to_confirm() {
    let icloud = RADICALE_HOME.replace(
        "<href>/user/</href></C:calendar-home-set>",
        "<href>https://p12.other.test:443/123/calendars/</href></C:calendar-home-set>",
    );
    let mut site = radicale().on("0 /user/", xml(&icloud));
    let run = discover(&url(), Want::Events, &mut site);
    let Ok(Found::Moved(moved)) = run.result else {
        panic!("not moved: {:?}", run.result);
    };
    assert_eq!(moved.url(), "https://p12.other.test/123/calendars/");
    assert_eq!(site.seen.len(), 3);
}

#[test]
fn a_principal_on_another_host_is_returned_too() {
    let far = RADICALE_ROOT.replace(
        "<href>/user/</href>",
        "<href>https://p12.other.test/user/</href>",
    );
    let mut site = radicale().on("0 /", xml(&far));
    let run = discover(&url(), Want::Events, &mut site);
    assert!(
        matches!(run.result, Ok(Found::Moved(_))),
        "{:?}",
        run.result
    );
}

#[test]
fn the_causes() {
    let cases: [(Reply, Cause, Class); 6] = [
        (
            Reply::Plain(401),
            Cause::Login,
            Class::Problem(Problem::Password),
        ),
        (
            Reply::Plain(403),
            Cause::Login,
            Class::Problem(Problem::Permission),
        ),
        (
            Reply::Plain(404),
            Cause::Unreachable,
            Class::Problem(Problem::Server),
        ),
        (
            Reply::Net(NetKind::CertVerify),
            Cause::Certificate,
            Class::Problem(Problem::Certificate),
        ),
        (
            Reply::Net(NetKind::Dns),
            Cause::Unreachable,
            Class::Problem(Problem::Server),
        ),
        (
            Reply::Xml(200, "<html><body>log in</body></html>".to_owned()),
            Cause::Unreachable,
            Class::Problem(Problem::Server),
        ),
    ];
    for (reply, cause, class) in cases {
        let address = format!("{}/dav/", url());
        let mut site = Site::new().on("0 /dav/", reply);
        let run = discover(&address, Want::Events, &mut site);
        assert_eq!(run.result, Err(cause), "{class:?}");
        assert_eq!(run.failed, [class]);
        assert_eq!(site.seen.len(), 1);
    }
}

#[test]
fn a_server_that_is_down_is_tried_again_and_then_unreachable() {
    for reply in [
        Reply::Net(NetKind::Timeout),
        Reply::Net(NetKind::Connect),
        Reply::Plain(503),
        Reply::Plain(429),
    ] {
        let mut site = Site::new().on("0 /.well-known/caldav", reply);
        let run = discover(&url(), Want::Events, &mut site);
        assert_eq!(run.result, Err(Cause::Unreachable));
        assert_eq!(site.seen.len() as u32, P_CONN_TRIES);
        assert_eq!(run.failed.len() as u32, P_CONN_TRIES);
    }
}

#[test]
fn a_try_that_works_after_a_failure_ends_found() {
    let mut site = radicale().then(
        "0 /.well-known/caldav",
        vec![Reply::Plain(503), Reply::Redirect(301, "/")],
    );
    let run = discover(&url(), Want::Events, &mut site);
    assert_eq!(run.failed.len(), 1);
    assert!(run.result.is_ok());
}

#[test]
fn an_answer_that_is_not_a_multistatus_is_unreachable() {
    let bodies = [
        "".to_owned(),
        "not xml at all".to_owned(),
        RADICALE_ROOT[..RADICALE_ROOT.len() / 2].to_owned(),
        "<?xml version='1.0'?><!DOCTYPE x [<!ENTITY a 'b'>]><multistatus xmlns=\"DAV:\"/>"
            .to_owned(),
    ];
    for body in bodies {
        let address = format!("{}/dav/", url());
        let mut site = Site::new().on("0 /dav/", Reply::Xml(207, body.clone()));
        let run = discover(&address, Want::Events, &mut site);
        assert_eq!(run.result, Err(Cause::Unreachable), "{body:.40}");
        assert_eq!(run.failed, [Class::Problem(Problem::Server)]);
    }
}

#[test]
fn an_endless_answer_is_cut_and_is_unreachable() {
    let filler = "x".repeat(K_CONN_BODY_MAX + 1);
    let body = format!("{}{filler}", &RADICALE_ROOT[..RADICALE_ROOT.len() - 20]);
    let address = format!("{}/dav/", url());
    let mut site = Site::new().on("0 /dav/", Reply::Xml(207, body));
    site.piece = 8_192;
    let run = discover(&address, Want::Events, &mut site);
    assert_eq!(run.result, Err(Cause::Unreachable));
    assert_eq!(run.failed, [Class::Problem(Problem::Server)]);
}

#[test]
fn an_address_must_be_https_and_short() {
    for bad in [
        "http://dav.example.test",
        "dav.example.test",
        "ftp://x",
        "https://",
        "https://a b/",
    ] {
        assert!(Discovery::new(bad, Want::Events, None).is_err(), "{bad}");
    }
    let long = format!("https://dav.example.test/{}", "a".repeat(240));
    assert!(Discovery::new(&long, Want::Events, None).is_err());
    assert!(Discovery::new("https://dav.example.test:8443/dav/?x=1", Want::Events, None).is_ok());
}

#[test]
fn the_cause_of_each_class() {
    use Cause::*;
    let table = [
        (Class::Problem(Problem::Certificate), Certificate),
        (Class::Problem(Problem::Password), Login),
        (Class::Problem(Problem::Permission), Login),
        (Class::Problem(Problem::Revoked), Login),
        (Class::Problem(Problem::Server), Unreachable),
        (Class::Problem(Problem::Gone), Unreachable),
        (Class::TRY_AGAIN, Unreachable),
    ];
    for (class, cause) in table {
        assert_eq!(Cause::of(class), cause, "{class:?}");
    }
    let names: Vec<_> = Cause::ALL.iter().map(|c| c.name()).collect();
    assert_eq!(names, ["unreachable", "certificate", "login", "none"]);
}

#[test]
fn asked_too_early_the_result_is_unreachable() {
    let mut discovery = Discovery::new(&url(), Want::Events, None).unwrap();
    assert_eq!(discovery.result(), Err(Cause::Unreachable));
}
