// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use super::*;
use crate::http::{self, Request};

const ADDR: IpAddr = IpAddr::V4(Ipv4Addr::new(192, 168, 4, 1));

fn site() -> Site {
    Site::new(ADDR, 80)
        .with_name("nota.local")
        .with_name("NOTA-3F2A.local.")
}

fn head(text: &str) -> Head<'_> {
    Head::parse(text).unwrap_or_else(|| panic!("valid head: {text:?}"))
}

/// A `POST /r/3/delete` with these extra header lines.
fn post(headers: &str) -> String {
    format!("POST /r/3/delete HTTP/1.1\r\nHost: nota.local{headers}")
}

fn allowed(headers: &str) -> bool {
    may_change(&head(&post(headers)))
}

/// The cross-site matrix.
#[test]
fn cross_site_matrix() {
    let cases = [
        ("", true),
        ("\r\nSec-Fetch-Site: same-origin", true),
        ("\r\nSec-Fetch-Site: none", true),
        ("\r\nSec-Fetch-Site: SAME-ORIGIN", true),
        ("\r\nSec-Fetch-Site: same-site", false),
        ("\r\nSec-Fetch-Site: cross-site", false),
        ("\r\nSec-Fetch-Site: something-new", false),
        ("\r\nOrigin: http://nota.local", true),
        ("\r\nOrigin: http://NOTA.local:80", true),
        ("\r\nOrigin: http://evil.example", false),
        ("\r\nOrigin: http://other.local", false),
        ("\r\nOrigin: https://nota.local", false),
        ("\r\nOrigin: http://nota.local:8080", false),
        ("\r\nOrigin: http://nota.local/", false),
        ("\r\nOrigin: null", false),
        ("\r\nOrigin: ", false),
        ("\r\nReferer: http://nota.local/?page=2", true),
        ("\r\nReferer: http://nota.local", true),
        ("\r\nReferer: http://nota.local#top", true),
        ("\r\nReferer: http://evil.example/nota.local", false),
        ("\r\nReferer: http://nota.local.evil.example/", false),
        ("\r\nReferer: http://user@evil.example/", false),
        ("\r\nReferer: https://nota.local/", false),
        ("\r\nReferer: about:blank", false),
        // Fetch metadata decides alone; the origin decides before the referrer.
        (
            "\r\nSec-Fetch-Site: cross-site\r\nOrigin: http://nota.local",
            false,
        ),
        (
            "\r\nSec-Fetch-Site: same-origin\r\nOrigin: http://evil.example",
            true,
        ),
        (
            "\r\nOrigin: http://evil.example\r\nReferer: http://nota.local/",
            false,
        ),
        (
            "\r\nOrigin: http://nota.local\r\nReferer: http://evil.example/",
            true,
        ),
    ];
    for (headers, expected) in cases {
        assert_eq!(allowed(headers), expected, "{headers:?}");
    }
}

#[test]
fn an_origin_without_a_host_is_refused() {
    let text = "POST /clock HTTP/1.1\r\nOrigin: http://nota.local";
    assert!(!may_change(&head(text)));
    assert!(may_change(&head("POST /clock HTTP/1.1")));
}

#[test]
fn the_origin_is_compared_with_the_host_sent() {
    let text = "POST /clock HTTP/1.1\r\nHost: 192.168.4.1\r\nOrigin: http://192.168.4.1";
    assert!(may_change(&head(text)));
    let dev =
        "POST /clock HTTP/1.1\r\nHost: 127.0.0.1:8080\r\nReferer: http://127.0.0.1:8080/settings";
    assert!(may_change(&head(dev)));
    let v6 = "POST /clock HTTP/1.1\r\nHost: [::1]:8080\r\nOrigin: http://[::1]:8080";
    assert!(may_change(&head(v6)));
}

#[test]
fn host_check() {
    let site = site();
    for host in [
        "192.168.4.1",
        "192.168.4.1:80",
        "nota.local",
        "Nota.Local",
        "nota.local.",
        "nota-3f2a.local",
        "NOTA-3F2A.LOCAL:80",
    ] {
        assert!(site.is_host(Some(host)), "{host}");
    }
    for host in [
        "",
        "evil.example",
        "nota.local.evil.example",
        "connectivitycheck.gstatic.com",
        "192.168.4.2",
        "192.168.4.1:8080",
        "nota.local:",
        "nota.local:x",
        "nota.local:99999",
        "user@nota.local",
        "nota",
        "[192.168.4.1]",
        ":80",
    ] {
        assert!(!site.is_host(Some(host)), "{host}");
    }
    assert!(!site.is_host(None));
}

#[test]
fn another_host_is_sent_to_the_address() {
    let response = site().redirect();
    assert_eq!(response.status(), StatusCode::FOUND);
    assert_eq!(
        response.header_value("location"),
        Some("http://192.168.4.1/")
    );
    let dev = Site::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 8080);
    assert_eq!(dev.home(), "http://127.0.0.1:8080/");
    assert!(dev.is_host(Some("127.0.0.1:8080")));
    let v6 = Site::new(IpAddr::V6(Ipv6Addr::LOCALHOST), 8080);
    assert_eq!(v6.home(), "http://[::1]:8080/");
    assert!(v6.is_host(Some("[::1]:8080")));
    assert_eq!(v6.addr(), IpAddr::V6(Ipv6Addr::LOCALHOST));
}

#[test]
fn ids() {
    for (text, number) in [("1", 1), ("42", 42), ("1019", 1019), ("9999999", 9_999_999)] {
        assert_eq!(
            parse_id(text).map(RecordingId::number),
            Some(number),
            "{text}"
        );
    }
    for text in [
        "", "0", "00", "007", "10000000", "99999999", "-1", "+1", " 1", "1 ", "1.0", "..",
        "%2e%2e", "/", "\\", "1/2", "١٢", "１２", "R0000001",
    ] {
        assert_eq!(parse_id(text), None, "{text:?}");
    }
}

#[test]
fn recording_targets() {
    let id = |n| RecordingId::new(n).expect("id");
    assert_eq!(
        recording_target("/r/12.wav"),
        Some((id(12), RecordingAction::Audio))
    );
    assert_eq!(
        recording_target("/r/12.txt"),
        Some((id(12), RecordingAction::Transcript))
    );
    assert_eq!(
        recording_target("/r/12/delete"),
        Some((id(12), RecordingAction::Delete))
    );
    assert_eq!(
        recording_target("/r/12/again"),
        Some((id(12), RecordingAction::Again))
    );
    assert_eq!(
        recording_target("/r/12"),
        Some((id(12), RecordingAction::Detail))
    );
    for path in [
        "/r/0/again",
        "/r/012/again",
        "/r//again",
        "/r/12/again/",
        "/r/12/Again",
        "/r/12/transcribe",
        "/r/12/organise",
        "/r/12.wav/again",
        "/r/../1/again",
        "/r/0.wav",
        "/r/0.txt",
        "/r/12.TXT",
        "/r/12.txt/",
        "/r/012.txt",
        "/r/.txt",
        "/r/../R0000012.TXT",
        "/r/12.wav.txt",
        "/r/12.WAV",
        "/r/12.wav/",
        "/r/12/",
        "/r/012",
        "/r/",
        "/r/.wav",
        "/r//delete",
        "/r/12/delete/",
        "/r/../R0000012.WAV",
        "/r/../../etc/passwd.wav",
        "/r/..\\12.wav",
        "/r/1/2.wav",
        "/R/12.wav",
        "/x/r/12.wav",
        "/r/R0000012.WAV",
    ] {
        assert_eq!(recording_target(path), None, "{path}");
    }
}

/// Traversal attempts as a browser would send them: the decoded path never becomes an id.
#[test]
fn traversal_through_the_request_is_refused() {
    for target in [
        "/r/%2e%2e.wav",
        "/r/%2E%2E%2Fsecret.wav",
        "/r/..%2f..%2fR0000001.WAV",
        "/r/%5c..%5c1.wav",
        "/r/%31%2f%32.wav",
        "/r/%d9%a1.wav",
        "/r/%2e%2e.txt",
        "/r/..%2f..%2fR0000001.TXT",
    ] {
        let text = format!("GET {target} HTTP/1.1\r\nHost: nota.local\r\n\r\n");
        let request: Result<Request<'_>, _> = http::parse(text.as_bytes());
        if let Ok(request) = request {
            assert_eq!(recording_target(request.path()), None, "{target}");
        }
    }
    let encoded = "GET /r/%31%32.wav HTTP/1.1\r\n\r\n";
    let request = http::parse(encoded.as_bytes()).expect("request");
    assert_eq!(
        recording_target(request.path()).map(|(id, _)| id.number()),
        Some(12)
    );
}

#[test]
fn item_numbers_are_plain_digits_without_a_leading_zero() {
    assert_eq!(parse_number("1"), Some(1));
    assert_eq!(parse_number("123456789"), Some(123_456_789));
    for text in [
        "",
        "0",
        "01",
        "-1",
        "+1",
        "1 ",
        "1e3",
        "1234567890",
        "x",
        "٣",
    ] {
        assert_eq!(parse_number(text), None, "{text:?}");
    }
}

mod malformed {
    use proptest::prelude::*;

    use super::*;

    fn header_value() -> impl Strategy<Value = String> {
        prop_oneof![
            "[ -~]{0,60}",
            "(https?://)?[a-zA-Z0-9.:\\[\\]@%-]{0,40}(/[ -~]{0,10})?",
            Just("null".to_string()),
            Just("same-origin".to_string()),
        ]
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(128))]

        #[test]
        fn a_host_header_of_any_text_is_a_host_or_not(host in header_value()) {
            let _ = site().is_host(Some(&host));
            let _ = authority(&host);
        }

        #[test]
        fn the_cross_site_headers_of_any_text_are_answered(
            host in header_value(),
            origin in header_value(),
            referer in header_value(),
            fetch in header_value(),
        ) {
            let text = format!(
                "POST /r/3/delete HTTP/1.1\r\nHost: {host}\r\nOrigin: {origin}\r\nReferer: {referer}\r\nSec-Fetch-Site: {fetch}"
            );
            if let Some(head) = Head::parse(&text) {
                let _ = may_change(&head);
                let _ = origin_is_device(&head);
            }
        }

        #[test]
        fn a_path_of_any_text_is_a_recording_or_none(path in "\\PC{0,40}", number in "[0-9a-z+-]{0,24}") {
            let _ = recording_target(&path);
            let _ = recording_target(&format!("/r/{number}"));
            let _ = recording_target(&format!("/r/{number}/delete"));
            let _ = parse_id(&number);
            let _ = parse_number(&number);
        }
    }
}
