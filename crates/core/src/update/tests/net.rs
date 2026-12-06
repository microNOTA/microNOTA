// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The release source and the image fetch over a scripted wire that behaves as GitHub's two hosts and the stand-in do: the list on the API host,
//! the asset URL answering 302 to a files host, `Range` answered 206 with `Content-Range` (or 200 with the whole body by a server that ignores
//! it), bodies without a length, and bodies that break off.

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;

use crate::params::{P_UPD_LOOK, P_UPD_TIMEOUT};
use crate::ports::Clock;
use crate::time::Millis;
use crate::update::flow::ports::{Fetch, FetchError, Reply};
use crate::update::flow::store::LookFailure;
use crate::update::flow::ReleaseSource;
use crate::update::manifest::releases::{Asset, ListReader, Release};
use crate::update::manifest::{ManifestReader, Unreachable};
use crate::update::net::{
    base, list_url, parse_content_range, Head, Image, Releases, Wire, WireError, API_BASE,
    LOCATION_MAX,
};
use crate::update::version::Version;

const LIST: &[u8] = include_bytes!("../../../tests/fixtures/update/github-releases.json");
const MANIFEST: &[u8] = include_bytes!("../../../tests/fixtures/update/manifest-2.json");

const MANIFEST_URL: &str =
    "https://github.com/microNOTA/microNOTA/releases/download/v0.1.0/manifest.json";
const FILES_URL: &str = "https://release-assets.example/files/manifest.json?sig=abc";
const IMAGE_URL: &str =
    "https://github.com/microNOTA/microNOTA/releases/download/v0.1.0/FIRMWARE.BIN";
const IMAGE_FILES: &str = "https://release-assets.example/files/image?sig=abc";

#[derive(Clone)]
struct Clk(Rc<Cell<u64>>);

impl Clock for Clk {
    fn now(&self) -> Millis {
        Millis::new(self.0.get())
    }
}

#[derive(Clone, Default)]
struct Answer {
    status: u16,
    location: Option<String>,
    body: Vec<u8>,
    /// Whether the head announces the body's length.
    announce: bool,
    /// Whether a `Range` header is honoured (206 with `Content-Range`).
    ranges: bool,
    /// The body breaks off after this many bytes (counted from the start of what is sent).
    cut_after: Option<usize>,
    /// Replaces the computed `Content-Range`.
    content_range: Option<String>,
    /// Replaces the announced length.
    length: Option<u64>,
}

impl Answer {
    fn ok(body: &[u8]) -> Answer {
        Answer {
            status: 200,
            body: body.to_vec(),
            announce: true,
            ranges: true,
            ..Answer::default()
        }
    }

    fn redirect(to: &str) -> Answer {
        Answer {
            status: 302,
            location: Some(to.to_string()),
            announce: true,
            ..Answer::default()
        }
    }

    fn status(status: u16) -> Answer {
        Answer {
            status,
            announce: true,
            ..Answer::default()
        }
    }
}

struct Open {
    body: Vec<u8>,
    at: usize,
    cut_after: Option<usize>,
}

struct Script {
    routes: HashMap<String, Answer>,
    log: Vec<(String, Vec<(String, String)>)>,
    open: Option<Open>,
    closes: u32,
    clock: Clk,
    /// Time one request and each read take.
    get_ms: u64,
    read_ms: u64,
    piece: usize,
    fail_get: bool,
    reads: u32,
}

impl Script {
    fn new(clock: &Clk) -> Script {
        Script {
            routes: HashMap::new(),
            log: Vec::new(),
            open: None,
            closes: 0,
            clock: clock.clone(),
            get_ms: 100,
            read_ms: 1,
            piece: 700,
            fail_get: false,
            reads: 0,
        }
    }

    fn route(mut self, url: &str, answer: Answer) -> Script {
        self.routes.insert(url.to_string(), answer);
        self
    }

    fn header(&self, call: usize, name: &str) -> Option<&str> {
        self.log[call]
            .1
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }

    fn urls(&self) -> Vec<&str> {
        self.log.iter().map(|(u, _)| u.as_str()).collect()
    }
}

impl Wire for Script {
    fn get(
        &mut self,
        url: &str,
        headers: &[(&str, &str)],
        _wait: Millis,
    ) -> Result<Head, WireError> {
        assert!(url.starts_with("https://"), "only https is asked for");
        self.clock.0.set(self.clock.0.get() + self.get_ms);
        self.log.push((
            url.to_string(),
            headers
                .iter()
                .map(|(n, v)| (n.to_string(), v.to_string()))
                .collect(),
        ));
        self.open = None;
        if self.fail_get {
            return Err(WireError);
        }
        let Some(answer) = self.routes.get(url).cloned() else {
            return Ok(Head {
                status: 404,
                ..Head::default()
            });
        };
        let range = headers
            .iter()
            .find(|(n, _)| *n == "Range")
            .and_then(|(_, v)| {
                v.strip_prefix("bytes=")?
                    .strip_suffix('-')?
                    .parse::<usize>()
                    .ok()
            });
        let (mut status, mut body, mut content_range) = (answer.status, answer.body.clone(), None);
        if let (200, true, Some(from)) = (answer.status, answer.ranges, range) {
            if from >= body.len() {
                status = 416;
                body.clear();
            } else {
                content_range = Some(format!("bytes {from}-{}/{}", body.len() - 1, body.len()));
                body = body[from..].to_vec();
                status = 206;
            }
        }
        let head = Head {
            status,
            location: answer.location.clone(),
            content_range: answer.content_range.clone().or(content_range),
            length: answer
                .length
                .or_else(|| answer.announce.then_some(body.len() as u64)),
        };
        self.open = Some(Open {
            body,
            at: 0,
            cut_after: answer.cut_after,
        });
        Ok(head)
    }

    fn read(&mut self, buf: &mut [u8], _wait: Millis) -> Result<usize, WireError> {
        self.clock.0.set(self.clock.0.get() + self.read_ms);
        self.reads += 1;
        let piece = self.piece;
        let open = self.open.as_mut().expect("a read follows a get");
        if open.cut_after.is_some_and(|cut| open.at >= cut) {
            return Err(WireError);
        }
        let mut end = (open.at + piece.min(buf.len())).min(open.body.len());
        if let Some(cut) = open.cut_after {
            end = end.min(cut);
        }
        let n = end - open.at;
        buf[..n].copy_from_slice(&open.body[open.at..end]);
        open.at = end;
        Ok(n)
    }

    fn close(&mut self) {
        self.closes += 1;
        self.open = None;
    }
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
            url: IMAGE_URL.to_string(),
            size: 0,
        },
    }
}

fn clock() -> Clk {
    Clk(Rc::new(Cell::new(1_000)))
}

fn api(clk: &Clk, answer: Answer) -> Script {
    Script::new(clk).route(&list_url(API_BASE), answer)
}

fn list_of(wire: &mut Script, clk: &Clk) -> Result<Vec<Release>, LookFailure> {
    Releases::new(wire, clk, API_BASE).list()
}

fn manifest_script(clk: &Clk) -> Script {
    Script::new(clk)
        .route(MANIFEST_URL, Answer::redirect(FILES_URL))
        .route(FILES_URL, Answer::ok(MANIFEST))
}

// --- the list ----------------------------------------------------------------------------------

#[test]
fn the_list_is_one_get_with_the_accept_and_the_user_agent_and_reads_like_the_whole_answer() {
    let clk = clock();
    let mut wire = api(&clk, Answer::ok(LIST));
    let got = list_of(&mut wire, &clk).expect("a list");
    let mut whole = ListReader::new();
    whole.feed(LIST).unwrap();
    assert_eq!(got, whole.finish().unwrap());
    assert!(!got.is_empty());
    assert_eq!(
        wire.urls(),
        ["https://api.github.com/repos/microNOTA/microNOTA/releases?per_page=10"]
    );
    assert_eq!(
        wire.header(0, "Accept"),
        Some("application/vnd.github+json")
    );
    assert_eq!(wire.header(0, "User-Agent"), Some("microNOTA"));
    assert_eq!(wire.closes, 1, "the request ends closed");
    assert!(wire.reads > 10, "the answer came in many pieces");
}

#[test]
fn a_developer_base_replaces_the_api_host_and_a_trailing_slash_is_dropped() {
    assert_eq!(
        list_url("https://192.168.1.5:8444/"),
        "https://192.168.1.5:8444/repos/microNOTA/microNOTA/releases?per_page=10"
    );
    let clk = clock();
    let mut wire = Script::new(&clk).route(&list_url("https://192.168.1.5:8444"), Answer::ok(LIST));
    let got = Releases::new(&mut wire, &clk, base(Some("https://192.168.1.5:8444/"))).list();
    assert!(got.is_ok());
    assert_eq!(base(None), API_BASE);
}

#[test]
fn the_list_tells_no_answer_from_a_bad_answer() {
    let cases: [(Answer, LookFailure); 7] = [
        (Answer::status(403), LookFailure::NoAnswer),
        (Answer::status(429), LookFailure::NoAnswer),
        (Answer::status(503), LookFailure::NoAnswer),
        (Answer::status(404), LookFailure::BadAnswer),
        (
            Answer::ok(b"{\"message\":\"Not Found\"}"),
            LookFailure::BadAnswer,
        ),
        (
            Answer::ok(b"<html>captive portal</html>"),
            LookFailure::BadAnswer,
        ),
        (
            Answer::redirect("https://elsewhere.example/"),
            LookFailure::BadAnswer,
        ),
    ];
    for (answer, expected) in cases {
        let clk = clock();
        let mut wire = api(&clk, answer.clone());
        assert_eq!(
            list_of(&mut wire, &clk),
            Err(expected),
            "status {}",
            answer.status
        );
    }
    let clk = clock();
    let mut wire = api(&clk, Answer::ok(LIST));
    wire.fail_get = true;
    assert_eq!(list_of(&mut wire, &clk), Err(LookFailure::NoAnswer));
}

#[test]
fn a_list_that_breaks_off_is_no_answer_and_a_slow_one_gives_up_at_the_timeout() {
    let clk = clock();
    let mut broken = Answer::ok(LIST);
    broken.cut_after = Some(3_000);
    let mut wire = api(&clk, broken);
    assert_eq!(list_of(&mut wire, &clk), Err(LookFailure::NoAnswer));

    let clk = clock();
    let mut wire = api(&clk, Answer::ok(LIST));
    wire.read_ms = 1_000;
    let began = clk.now();
    assert_eq!(list_of(&mut wire, &clk), Err(LookFailure::NoAnswer));
    let took = clk.now().saturating_since(began);
    assert!(
        took >= P_UPD_TIMEOUT && took < Millis::from_secs(22),
        "gave up at the timeout: {took:?}"
    );
}

// --- a release's manifest ----------------------------------------------------------------------

#[test]
fn the_manifest_follows_one_redirect_and_reads_like_the_whole_file() {
    let clk = clock();
    let mut wire = manifest_script(&clk);
    let got = Releases::new(&mut wire, &clk, API_BASE)
        .manifest(&release(MANIFEST_URL))
        .expect("an answer")
        .expect("a manifest");
    let mut reader = ManifestReader::new();
    reader.feed(MANIFEST).unwrap();
    assert_eq!(got, reader.finish().unwrap());
    assert_eq!(wire.urls(), [MANIFEST_URL, FILES_URL]);
    assert_eq!(wire.header(1, "User-Agent"), Some("microNOTA"));
}

#[test]
fn a_manifest_without_a_usable_answer_is_ignored_and_a_busy_host_stops_the_look() {
    let ignored: [Box<dyn Fn(Script) -> Script>; 7] = [
        // The redirect's target is not https, too long, or itself a redirect.
        Box::new(|s| s.route(MANIFEST_URL, Answer::redirect("http://files.example/m"))),
        Box::new(|s| {
            s.route(
                MANIFEST_URL,
                Answer::redirect(&format!("https://f.example/{}", "a".repeat(LOCATION_MAX))),
            )
        }),
        Box::new(|s| s.route(FILES_URL, Answer::redirect("https://third.example/m"))),
        Box::new(|s| {
            s.route(
                MANIFEST_URL,
                Answer {
                    status: 302,
                    ..Answer::default()
                },
            )
        }),
        Box::new(|s| s.route(FILES_URL, Answer::status(404))),
        Box::new(|s| s.route(FILES_URL, Answer::ok(b"not json"))),
        // Announced bigger than 64 KiB, and a body that grows past it without saying so.
        Box::new(|s| {
            s.route(
                FILES_URL,
                Answer {
                    length: Some(70_000),
                    ..Answer::ok(MANIFEST)
                },
            )
        }),
    ];
    for (i, edit) in ignored.into_iter().enumerate() {
        let clk = clock();
        let mut wire = edit(manifest_script(&clk));
        let got = Releases::new(&mut wire, &clk, API_BASE).manifest(&release(MANIFEST_URL));
        assert_eq!(got, Ok(None), "case {i}");
    }
    let clk = clock();
    let mut long = vec![b' '; 70_000];
    long.extend_from_slice(MANIFEST);
    let mut wire = manifest_script(&clk).route(
        FILES_URL,
        Answer {
            announce: false,
            ..Answer::ok(&long)
        },
    );
    assert_eq!(
        Releases::new(&mut wire, &clk, API_BASE).manifest(&release(MANIFEST_URL)),
        Ok(None)
    );

    for status in [403, 429, 500, 503] {
        let clk = clock();
        let mut wire = manifest_script(&clk).route(FILES_URL, Answer::status(status));
        let got = Releases::new(&mut wire, &clk, API_BASE).manifest(&release(MANIFEST_URL));
        assert_eq!(got, Err(Unreachable), "status {status}");
    }
    let clk = clock();
    let mut wire = manifest_script(&clk);
    wire.fail_get = true;
    assert_eq!(
        Releases::new(&mut wire, &clk, API_BASE).manifest(&release(MANIFEST_URL)),
        Err(Unreachable)
    );
    let clk = clock();
    let mut cut = Answer::ok(MANIFEST);
    cut.cut_after = Some(100);
    let mut wire = manifest_script(&clk).route(FILES_URL, cut);
    assert_eq!(
        Releases::new(&mut wire, &clk, API_BASE).manifest(&release(MANIFEST_URL)),
        Err(Unreachable)
    );
}

#[test]
fn a_manifest_served_in_chunks_without_a_length_is_read_to_its_end() {
    let clk = clock();
    let mut wire = manifest_script(&clk).route(
        FILES_URL,
        Answer {
            announce: false,
            ..Answer::ok(MANIFEST)
        },
    );
    wire.piece = 97;
    let got = Releases::new(&mut wire, &clk, API_BASE).manifest(&release(MANIFEST_URL));
    assert!(matches!(got, Ok(Some(_))));
}

#[test]
fn only_the_first_manifest_is_certain_more_wait_for_the_radio_budget() {
    let clk = clock();
    let mut wire = manifest_script(&clk);
    wire.get_ms = 8_000;
    let mut source = Releases::new(&mut wire, &clk, API_BASE);
    assert!(matches!(
        source.manifest(&release(MANIFEST_URL)),
        Ok(Some(_))
    ));
    assert!(source.spent() > P_UPD_LOOK, "{:?}", source.spent());
    assert_eq!(source.manifest(&release(MANIFEST_URL)), Err(Unreachable));

    let clk = clock();
    let mut wire = manifest_script(&clk);
    let mut source = Releases::new(&mut wire, &clk, API_BASE);
    assert!(matches!(
        source.manifest(&release(MANIFEST_URL)),
        Ok(Some(_))
    ));
    assert!(source.spent() < P_UPD_LOOK);
    assert!(
        matches!(source.manifest(&release(MANIFEST_URL)), Ok(Some(_))),
        "inside the budget"
    );
}

// --- the image ---------------------------------------------------------------------------------

fn body(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i * 7 % 251) as u8).collect()
}

fn image_script(clk: &Clk, answer: Answer) -> Script {
    Script::new(clk)
        .route(IMAGE_URL, Answer::redirect(IMAGE_FILES))
        .route(IMAGE_FILES, answer)
}

fn drain(image: &mut Image<'_>) -> Result<Vec<u8>, FetchError> {
    let mut out = Vec::new();
    let mut buf = vec![0u8; 4096];
    loop {
        match image.read(&mut buf)? {
            0 => return Ok(out),
            n => out.extend_from_slice(&buf[..n]),
        }
    }
}

#[test]
fn a_fresh_download_asks_without_range_follows_the_redirect_and_reads_the_whole_image() {
    let clk = clock();
    let data = body(10_000);
    let mut wire = image_script(&clk, Answer::ok(&data));
    let mut image = Image::new(&mut wire, &clk, IMAGE_URL, data.len() as u64);
    assert_eq!(image.open(0), Ok(Reply::Resumed));
    assert_eq!(drain(&mut image), Ok(data));
    image.close();
    assert_eq!(wire.urls(), [IMAGE_URL, IMAGE_FILES]);
    assert!(wire
        .log
        .iter()
        .all(|(_, h)| h.iter().all(|(n, _)| n != "Range")));
}

#[test]
fn a_resume_asks_from_the_length_of_the_part_and_gets_the_rest() {
    let clk = clock();
    let data = body(10_000);
    for from in [1, 4_096, 9_999] {
        let mut wire = image_script(&clk, Answer::ok(&data));
        let mut image = Image::new(&mut wire, &clk, IMAGE_URL, data.len() as u64);
        assert_eq!(image.open(from), Ok(Reply::Resumed), "from {from}");
        assert_eq!(
            drain(&mut image).unwrap(),
            data[from as usize..],
            "from {from}"
        );
        let range = format!("bytes={from}-");
        assert_eq!(
            wire.header(1, "Range"),
            Some(range.as_str()),
            "the final hop carries it"
        );
    }
}

#[test]
fn a_server_that_answers_the_whole_body_makes_the_part_start_again() {
    let clk = clock();
    let data = body(5_000);
    let mut wire = image_script(
        &clk,
        Answer {
            ranges: false,
            ..Answer::ok(&data)
        },
    );
    let mut image = Image::new(&mut wire, &clk, IMAGE_URL, data.len() as u64);
    assert_eq!(image.open(2_000), Ok(Reply::Whole));
    assert_eq!(drain(&mut image), Ok(data));
}

#[test]
fn a_part_longer_than_the_file_is_asked_again_whole() {
    let clk = clock();
    let data = body(5_000);
    let mut wire = image_script(&clk, Answer::ok(&data));
    let mut image = Image::new(&mut wire, &clk, IMAGE_URL, data.len() as u64);
    assert_eq!(image.open(5_000), Ok(Reply::Whole));
    assert_eq!(drain(&mut image), Ok(data));
    let ranged = wire
        .log
        .iter()
        .filter(|(_, h)| h.iter().any(|(n, _)| n == "Range"))
        .count();
    assert_eq!(ranged, 2, "the first try, both hops");
    assert_eq!(wire.log.len(), 4, "then the whole file, both hops");
}

#[test]
fn an_answer_that_is_not_the_part_asked_for_is_refused() {
    let data = body(5_000);
    let cases: [(&str, Answer); 7] = [
        (
            "wrong start",
            Answer {
                content_range: Some("bytes 0-4999/5000".into()),
                ..Answer::ok(&data)
            },
        ),
        (
            "wrong total",
            Answer {
                content_range: Some("bytes 1000-4999/6000".into()),
                ..Answer::ok(&data)
            },
        ),
        (
            "ends early",
            Answer {
                content_range: Some("bytes 1000-3999/5000".into()),
                ..Answer::ok(&data)
            },
        ),
        (
            "unparsable",
            Answer {
                content_range: Some("items 1000-4999/5000".into()),
                ..Answer::ok(&data)
            },
        ),
        (
            "wrong length",
            Answer {
                length: Some(3_999),
                ..Answer::ok(&data)
            },
        ),
        ("not found", Answer::status(404)),
        ("busy", Answer::status(503)),
    ];
    for (name, answer) in cases {
        let clk = clock();
        let mut wire = image_script(&clk, answer);
        let mut image = Image::new(&mut wire, &clk, IMAGE_URL, 5_000);
        assert_eq!(image.open(1_000), Err(FetchError::Refused), "{name}");
        assert!(wire.closes > 0, "{name}: the body is dropped");
    }
    // A whole body that announces another size than the manifest's is refused too.
    let clk = clock();
    let mut wire = image_script(&clk, Answer::ok(&data));
    let mut image = Image::new(&mut wire, &clk, IMAGE_URL, 4_999);
    assert_eq!(image.open(0), Err(FetchError::Refused));
}

#[test]
fn redirects_that_cannot_be_followed_are_refused_and_a_dead_network_is_unreachable() {
    let data = body(100);
    let clk = clock();
    let mut wire = Script::new(&clk)
        .route(IMAGE_URL, Answer::redirect(IMAGE_FILES))
        .route(IMAGE_FILES, Answer::redirect("https://third.example/x"))
        .route("https://third.example/x", Answer::ok(&data));
    assert_eq!(
        Image::new(&mut wire, &clk, IMAGE_URL, 100).open(0),
        Err(FetchError::Refused)
    );
    assert_eq!(
        wire.urls(),
        [IMAGE_URL, IMAGE_FILES],
        "a third address is never asked"
    );
    let mut wire = Script::new(&clk).route(IMAGE_URL, Answer::redirect("http://plain.example/x"));
    assert_eq!(
        Image::new(&mut wire, &clk, IMAGE_URL, 100).open(0),
        Err(FetchError::Refused)
    );
    assert_eq!(wire.urls(), [IMAGE_URL], "a plain address is never asked");
    let mut wire = image_script(&clk, Answer::ok(&data));
    wire.fail_get = true;
    assert_eq!(
        Image::new(&mut wire, &clk, IMAGE_URL, 100).open(0),
        Err(FetchError::Unreachable)
    );
}

#[test]
fn a_body_that_breaks_off_is_a_cut_after_the_bytes_that_came() {
    let clk = clock();
    let data = body(10_000);
    let mut wire = image_script(
        &clk,
        Answer {
            cut_after: Some(2_500),
            ..Answer::ok(&data)
        },
    );
    let mut image = Image::new(&mut wire, &clk, IMAGE_URL, 10_000);
    assert_eq!(image.open(0), Ok(Reply::Resumed));
    let mut got = Vec::new();
    let mut buf = vec![0u8; 4096];
    let end = loop {
        match image.read(&mut buf) {
            Ok(n) => got.extend_from_slice(&buf[..n]),
            Err(e) => break e,
        }
    };
    assert_eq!(end, FetchError::Cut);
    assert_eq!(got, data[..2_500]);
}

#[test]
fn content_ranges_parse_only_when_they_are_whole_and_consistent() {
    assert_eq!(
        parse_content_range("bytes 100-199/594371476"),
        Some((100, 199, 594_371_476))
    );
    assert_eq!(parse_content_range("Bytes 0-0/1"), Some((0, 0, 1)));
    for bad in [
        "",
        "bytes 100-199/*",
        "bytes 200-100/300",
        "bytes 100-300/300",
        "bytes -5/10",
        "100-199/300",
        "bytes 1-2",
        "bytes a-b/c",
    ] {
        assert_eq!(parse_content_range(bad), None, "{bad:?}");
    }
}
