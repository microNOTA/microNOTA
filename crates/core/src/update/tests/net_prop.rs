// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What a release host's head and body can say never panics the release client or holds it: any status, `Location`,
//! `Content-Range` and length, any body in any pieces, a wire that fails at any point. Every request that goes out is an `https://` URL of visible
//! ASCII, a redirect is followed once, and the clock ends every wait.

use std::cell::Cell;
use std::rc::Rc;

use proptest::prelude::*;

use crate::params::P_UPD_TIMEOUT;
use crate::ports::Clock;
use crate::time::Millis;
use crate::update::flow::ports::Fetch;
use crate::update::flow::ReleaseSource;
use crate::update::manifest::releases::{Asset, Release};
use crate::update::net::{
    parse_content_range, Head, Image, Releases, Wire, WireError, API_BASE, LOCATION_MAX,
};
use crate::update::version::Version;

const LIST: &[u8] = include_bytes!("../../../tests/fixtures/update/github-releases.json");
const MANIFEST: &[u8] = include_bytes!("../../../tests/fixtures/update/manifest-2.json");
const URL: &str = "https://github.com/microNOTA/microNOTA/releases/download/v0.1.0/manifest.json";

#[derive(Clone)]
struct Clk(Rc<Cell<u64>>);

impl Clock for Clk {
    fn now(&self) -> Millis {
        Millis::new(self.0.get())
    }
}

/// One answer of the wild wire: a head and a body that comes in pieces and may break off.
#[derive(Debug, Clone)]
struct Wild {
    status: u16,
    location: Option<String>,
    content_range: Option<String>,
    length: Option<u64>,
    body: Vec<u8>,
    piece: usize,
    break_after: Option<usize>,
}

struct WildWire {
    answers: Vec<Wild>,
    gets: Vec<String>,
    clock: Clk,
    open: Option<(Wild, usize, usize)>,
    fail_get_at: Option<usize>,
}

impl Wire for WildWire {
    fn get(
        &mut self,
        url: &str,
        _headers: &[(&str, &str)],
        _wait: Millis,
    ) -> Result<Head, WireError> {
        self.clock.0.set(self.clock.0.get() + 50);
        self.gets.push(url.to_string());
        self.open = None;
        if self.fail_get_at == Some(self.gets.len() - 1) {
            return Err(WireError);
        }
        let answer = self.answers[(self.gets.len() - 1) % self.answers.len()].clone();
        let head = Head {
            status: answer.status,
            location: answer.location.clone(),
            content_range: answer.content_range.clone(),
            length: answer.length,
        };
        self.open = Some((answer, 0, 0));
        Ok(head)
    }

    fn read(&mut self, buf: &mut [u8], _wait: Millis) -> Result<usize, WireError> {
        self.clock.0.set(self.clock.0.get() + 5);
        let Some((answer, at, reads)) = self.open.as_mut() else {
            return Ok(0);
        };
        *reads += 1;
        if answer.break_after.is_some_and(|n| *reads > n) {
            return Err(WireError);
        }
        let n = answer
            .piece
            .max(1)
            .min(buf.len())
            .min(answer.body.len() - *at);
        buf[..n].copy_from_slice(&answer.body[*at..*at + n]);
        *at += n;
        Ok(n)
    }

    fn close(&mut self) {
        self.open = None;
    }
}

fn status() -> impl Strategy<Value = u16> {
    prop_oneof![
        3 => Just(200u16),
        2 => Just(206u16),
        3 => proptest::sample::select(vec![301u16, 302, 303, 307, 308]),
        2 => proptest::sample::select(vec![403u16, 404, 416, 429, 500, 503]),
        1 => any::<u16>(),
    ]
}

fn location() -> impl Strategy<Value = Option<String>> {
    proptest::option::of(prop_oneof![
        3 => "https://[a-z0-9./?=&%-]{1,60}",
        1 => "http://[a-z./]{0,20}",
        1 => "[ -~]{0,30}",
        1 => "https://[ -~]{0,20}",
        1 => "https://\\PC{0,10}",
        1 => (LOCATION_MAX - 12..LOCATION_MAX + 40).prop_map(|n| format!("https://{}", "a".repeat(n - 8))),
        1 => Just("https://".to_string()),
    ])
}

fn content_range() -> impl Strategy<Value = Option<String>> {
    proptest::option::of(prop_oneof![
        3 => (any::<u64>(), any::<u64>(), any::<u64>()).prop_map(|(a, b, c)| format!("bytes {a}-{b}/{c}")),
        3 => (0u64..4000, 0u64..4000, 0u64..4000).prop_map(|(a, b, c)| format!("bytes {a}-{b}/{c}")),
        1 => "[ -~]{0,40}",
    ])
}

fn body() -> impl Strategy<Value = Vec<u8>> {
    prop_oneof![
        2 => proptest::collection::vec(any::<u8>(), 0..400),
        1 => Just(LIST.to_vec()),
        1 => Just(MANIFEST.to_vec()),
        2 => (
            prop_oneof![Just(LIST), Just(MANIFEST)],
            proptest::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 0..4),
            any::<prop::sample::Index>(),
        )
            .prop_map(|(base, edits, cut)| {
                let mut bytes = base.to_vec();
                for (at, byte) in edits {
                    let at = at.index(bytes.len());
                    bytes[at] = byte;
                }
                bytes.truncate(cut.index(bytes.len() + 1));
                bytes
            }),
    ]
}

fn wild() -> impl Strategy<Value = Wild> {
    (
        status(),
        location(),
        content_range(),
        proptest::option::of(prop_oneof![0u64..4000, any::<u64>()]),
        body(),
        1usize..900,
        proptest::option::of(0usize..6),
    )
        .prop_map(
            |(status, location, content_range, length, body, piece, break_after)| Wild {
                status,
                location,
                content_range,
                length,
                body,
                piece,
                break_after,
            },
        )
}

fn wire(answers: Vec<Wild>, fail_get_at: Option<usize>) -> (WildWire, Clk) {
    let clock = Clk(Rc::new(Cell::new(1_000)));
    let wire = WildWire {
        answers,
        gets: Vec::new(),
        clock: clock.clone(),
        open: None,
        fail_get_at,
    };
    (wire, clock)
}

/// What every request of the client must be, whatever the host said.
fn requests_are_https_ascii(gets: &[String]) -> Result<(), TestCaseError> {
    for (n, url) in gets.iter().enumerate() {
        prop_assert!(url.starts_with("https://"), "{url:?}");
        if n > 0 {
            // Only the first request is the client's own; the others are redirect targets or a retry of the first.
            prop_assert!(
                url == &gets[0]
                    || (url.len() <= LOCATION_MAX && url.bytes().all(|b| b.is_ascii_graphic())),
                "{url:?}"
            );
        }
    }
    Ok(())
}

fn release(manifest: &str) -> Release {
    Release {
        tag: "v0.1.0".to_string(),
        version: Version::new(0, 1, 0),
        name: None,
        prerelease: false,
        published: None,
        notes_url: None,
        manifest: Asset {
            url: manifest.to_string(),
            size: MANIFEST.len() as u64,
        },
        firmware: Asset {
            url: URL.to_string(),
            size: 0,
        },
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(96))]

    #[test]
    fn the_list_of_any_host_is_an_answer_or_a_failure(
        answers in proptest::collection::vec(wild(), 1..4),
        fail_get_at in proptest::option::of(0usize..3),
    ) {
        let (mut wire, clock) = wire(answers, fail_get_at);
        let list = Releases::new(&mut wire, &clock, API_BASE).list();
        prop_assert!(wire.gets.len() <= 2, "{:?}", wire.gets);
        requests_are_https_ascii(&wire.gets)?;
        if let Ok(list) = list {
            prop_assert!(list.len() <= crate::update::manifest::releases::MAX_KEPT);
        }
    }

    #[test]
    fn the_manifests_of_any_host_are_read_or_ignored_and_the_budget_ends_the_look(
        answers in proptest::collection::vec(wild(), 1..4),
        fail_get_at in proptest::option::of(0usize..6),
        asks in 1usize..5,
    ) {
        let (mut wire, clock) = wire(answers, fail_get_at);
        let mut source = Releases::new(&mut wire, &clock, API_BASE);
        for _ in 0..asks {
            let _ = source.manifest(&release(URL));
        }
        prop_assert!(wire.gets.len() <= 2 * asks, "{:?}", wire.gets);
        requests_are_https_ascii(&wire.gets)?;
    }

    #[test]
    fn the_image_of_any_host_is_the_part_asked_for_or_refused_and_its_body_ends(
        answers in proptest::collection::vec(wild(), 1..4),
        fail_get_at in proptest::option::of(0usize..4),
        size in 0u64..4000,
        from in 0u64..4000,
    ) {
        let most_reads: usize = answers.iter().map(|a| a.body.len()).sum::<usize>() + 100;
        let (mut wire, clock) = wire(answers, fail_get_at);
        let mut image = Image::new(&mut wire, &clock, URL, size);
        if image.open(from).is_ok() {
            let mut buf = [0u8; 700];
            let mut reads = 0;
            loop {
                match image.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => prop_assert!(n <= buf.len()),
                }
                reads += 1;
                prop_assert!(reads < most_reads, "a body that does not end");
            }
        }
        image.close();
        prop_assert!(wire.gets.len() <= 4, "{:?}", wire.gets);
        requests_are_https_ascii(&wire.gets)?;
    }

    #[test]
    fn a_host_that_talks_forever_is_cut_off_by_the_timeout(
        piece in 1usize..16,
    ) {
        let endless = Wild {
            status: 200,
            location: None,
            content_range: None,
            length: None,
            body: vec![b' '; 200_000],
            piece,
            break_after: None,
        };
        let (mut wire, clock) = wire(vec![endless], None);
        let _ = Releases::new(&mut wire, &clock, API_BASE).list();
        prop_assert!(clock.0.get() <= 1_000 + P_UPD_TIMEOUT.get() + 100);
    }

    #[test]
    fn a_content_range_of_any_text_is_whole_and_consistent_or_nothing(text in "[ -~]{0,50}", a in any::<u64>(), b in any::<u64>(), c in any::<u64>()) {
        for text in [text, format!("bytes {a}-{b}/{c}"), format!(" BYTES  {a}-{b} / {c} ")] {
            if let Some((first, last, total)) = parse_content_range(&text) {
                prop_assert!(first <= last && last < total, "{text:?}");
            }
        }
    }
}
