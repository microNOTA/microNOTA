// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Requests and addresses.

use super::super::{
    Auth, Body, HeaderName, Host, Piece, Request, RequestError, Verb, HEADERS_MAX, PATH_MAX,
    VALUE_MAX,
};
use crate::connect::Secret;
use crate::params::K_CONN_BODY_MAX;

fn host(name: &str) -> Host {
    Host::new(name, 443).unwrap()
}

#[test]
fn a_host_is_a_lower_case_dns_name_or_an_address_without_a_trailing_dot() {
    assert_eq!(
        Host::new("Dav.Example.NET.", 443).unwrap().name(),
        "dav.example.net"
    );
    assert!(Host::new("192.168.1.20", 8443).is_some());
    assert!(Host::new("xn--bcher-kva.example", 443).is_some());
    let long_label = "a".repeat(64);
    let too_long = vec!["a".repeat(60); 5].join(".");
    for bad in [
        "",
        ".",
        "a..b",
        "-a.example",
        "a-.example",
        "a_b.example",
        "a b",
        "a/b",
        "::1",
        "[::1]",
        "a:b",
        "bücher.example",
        &long_label,
        &too_long,
    ] {
        assert!(Host::new(bad, 443).is_none(), "{bad}");
    }
    assert!(Host::new("dav.example", 0).is_none());
}

#[test]
fn an_address_splits_into_host_port_and_path() {
    let cases = [
        (
            "https://Dav.Example.NET/remote.php/dav",
            "dav.example.net",
            443,
            "/remote.php/dav",
        ),
        ("HTTPS://dav.example.net", "dav.example.net", 443, "/"),
        (
            "https://dav.example.net:8443?x=1",
            "dav.example.net",
            8443,
            "/?x=1",
        ),
        (
            "https://dav.example.net:8443/a/b?c=d",
            "dav.example.net",
            8443,
            "/a/b?c=d",
        ),
        (
            "https://user:pw@dav.example.net/x",
            "dav.example.net",
            443,
            "/x",
        ),
        (
            "https://good.example@evil.example/",
            "evil.example",
            443,
            "/",
        ),
        (
            "https://dav.example.net.:443/x",
            "dav.example.net",
            443,
            "/x",
        ),
    ];
    for (url, name, port, path) in cases {
        let (h, p) = Host::split_url(url).unwrap_or_else(|| panic!("{url}"));
        assert_eq!(
            (h.name(), h.port(), p.as_str()),
            (name, port, path),
            "{url}"
        );
    }
}

#[test]
fn an_address_that_is_not_plain_https_is_refused() {
    let long = format!("https://h.example/{}", "a".repeat(PATH_MAX));
    let bad = [
        "http://dav.example.net/",
        "ftp://dav.example.net/",
        "dav.example.net/",
        "https://",
        "https:///x",
        "https://h.example/x#frag",
        "https://h.example/a b",
        "https://h.example\\x",
        "https://h.example/\u{7}",
        "https://h.example/\n",
        "https://h.example:0/",
        "https://h.example:99999/",
        "https://h.example:+80/",
        "https://h.example:/x",
        "https://[::1]/",
        "https://h.example%2eevil/",
        &long,
    ];
    for url in bad {
        assert!(Host::split_url(url).is_none(), "{url:?}");
        assert!(Host::of_url(url).is_none());
    }
}

#[test]
fn a_host_prints_its_address() {
    assert_eq!(
        host("dav.example").url("/x?y=1"),
        "https://dav.example/x?y=1"
    );
    assert_eq!(
        Host::new("dav.example", 8443).unwrap().url("/"),
        "https://dav.example:8443/"
    );
    let r = Request::to_url(Verb::Get, "https://u@dav.example:8443/a?b=c").unwrap();
    assert_eq!(r.url(), "https://dav.example:8443/a?b=c");
}

#[test]
fn a_path_starts_with_a_slash_and_holds_nothing_odd() {
    let at_limit = format!("/{}", "a".repeat(PATH_MAX - 1));
    assert!(Request::new(Verb::Get, host("h.example"), &at_limit).is_ok());
    let over = format!("/{}", "a".repeat(PATH_MAX));
    for bad in [
        "",
        "x",
        "//x y",
        "/a b",
        "/a#b",
        "/a\\b",
        "/a\nb",
        "/a\u{0}b",
        over.as_str(),
    ] {
        assert_eq!(
            Request::new(Verb::Get, host("h.example"), bad).unwrap_err(),
            RequestError::Path,
            "{bad:?}"
        );
    }
    assert_eq!(
        Request::to_url(Verb::Get, "http://h.example/").unwrap_err(),
        RequestError::Address
    );
}

#[test]
fn headers_are_typed_replace_each_other_and_are_bounded() {
    let r = Request::new(Verb::Propfind, host("h.example"), "/")
        .unwrap()
        .with_auth(Auth::Basic)
        .with_header(HeaderName::Depth, "0")
        .unwrap()
        .with_header(HeaderName::Depth, "1")
        .unwrap()
        .with_header(HeaderName::IfNoneMatch, "*")
        .unwrap();
    assert_eq!(r.auth, Auth::Basic);
    assert_eq!(r.header(HeaderName::Depth), Some("1"));
    assert_eq!(r.header(HeaderName::Accept), None);
    assert_eq!(r.headers().count(), 2);

    let base = Request::new(Verb::Get, host("h.example"), "/").unwrap();
    assert!(base
        .clone()
        .with_header(HeaderName::Prefer, &"a".repeat(VALUE_MAX))
        .is_ok());
    for bad in ["a\r\nHost: evil", "a\u{7}", &"a".repeat(VALUE_MAX + 1)] {
        assert_eq!(
            base.clone()
                .with_header(HeaderName::Prefer, bad)
                .unwrap_err(),
            RequestError::Header
        );
    }
    let names = [
        HeaderName::Accept,
        HeaderName::ContentType,
        HeaderName::Depth,
        HeaderName::IfMatch,
        HeaderName::IfNoneMatch,
        HeaderName::Prefer,
    ];
    assert!(names.len() <= HEADERS_MAX);
    let all = names
        .iter()
        .fold(base, |r, n| r.with_header(*n, "x").unwrap());
    assert_eq!(all.headers().count(), names.len());
}

#[test]
fn a_body_is_pieces_and_is_bounded() {
    let mut body = Body::text("grant_type=refresh_token&refresh_token=");
    body.push(Piece::Secret(Secret::from_text("r3fresh").unwrap()));
    assert_eq!(body.len(), 39 + 7);
    assert_eq!(body.pieces().len(), 2);
    assert_eq!(body.pieces()[1].bytes(), b"r3fresh");
    assert!(Body::new().is_empty());

    let base = Request::new(Verb::Put, host("h.example"), "/x").unwrap();
    let at = Body::text("a".repeat(K_CONN_BODY_MAX));
    assert!(base.clone().with_body(at).is_ok());
    let over = Body::text("a".repeat(K_CONN_BODY_MAX + 1));
    assert_eq!(base.with_body(over).unwrap_err(), RequestError::Body);
}

#[test]
fn a_request_prints_no_path_header_or_body_text() {
    let mut body = Body::text("code=");
    body.push(Piece::Secret(Secret::from_text("s3cretcode").unwrap()));
    let r = Request::new(Verb::Post, host("login.example"), "/token?state=abc123")
        .unwrap()
        .with_header(HeaderName::IfMatch, "\"etag-777\"")
        .unwrap()
        .with_body(body)
        .unwrap();
    let text = format!("{r:?}");
    for leaked in ["abc123", "s3cretcode", "etag-777", "login.example", "token"] {
        assert!(!text.contains(leaked), "{text}");
    }
    assert!(text.contains("POST"));
}

#[test]
fn every_verb_has_its_name() {
    let names: Vec<_> = [
        Verb::Get,
        Verb::Post,
        Verb::Put,
        Verb::Patch,
        Verb::Delete,
        Verb::Propfind,
        Verb::Proppatch,
        Verb::Mkcol,
        Verb::Report,
    ]
    .iter()
    .map(|v| v.name())
    .collect();
    assert_eq!(
        names,
        [
            "GET",
            "POST",
            "PUT",
            "PATCH",
            "DELETE",
            "PROPFIND",
            "PROPPATCH",
            "MKCOL",
            "REPORT"
        ]
    );
}
