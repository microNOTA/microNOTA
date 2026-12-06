// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The whole page over real sockets on the loopback interface.

use std::io::{Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use nota_core::recording::RecordingId;
use nota_core::settings::Secret;
use nota_core::web::ApInfo;

use super::*;
use crate::fake::FakeBackend;
use crate::http::Body;
use crate::server::std_spawn;

const WAIT: Duration = Duration::from_secs(10);

/// A 12-minute recording of the fake (23 MB).
const LONG: u32 = 50;

pub(crate) struct Running {
    pub(crate) fake: FakeBackend,
    pub(crate) activity: Arc<Activity>,
    pub(crate) handle: ServerHandle,
}

impl Running {
    pub(crate) fn addr(&self) -> SocketAddr {
        self.handle.local_addr()
    }

    pub(crate) fn host(&self) -> String {
        format!("127.0.0.1:{}", self.addr().port())
    }
}

pub(crate) fn run(fake: FakeBackend, configure: impl FnOnce(Service) -> Service) -> Running {
    run_with(fake, Options::default(), configure)
}

/// [`run`] with the gate open for transport tests: setup mode and a password, so no login stands
/// in the way of what the test is about (the gate has its own tests).
pub(crate) fn run_open(fake: FakeBackend, configure: impl FnOnce(Service) -> Service) -> Running {
    run_open_with(fake, Options::default(), configure)
}

pub(crate) fn run_open_with(
    fake: FakeBackend,
    options: Options,
    configure: impl FnOnce(Service) -> Service,
) -> Running {
    fake.set_password("a password for tests")
        .expect("password set");
    fake.set_hotspot(
        ApInfo {
            ssid: "NOTA-3F2A".to_string(),
            pass: Secret::new("hotspotpass1".to_string()),
            addr: std::net::Ipv4Addr::new(192, 168, 4, 1),
        },
        true,
    );
    run_with(fake, options, configure)
}

/// [`run`] with the server's options (a test shortens the I/O timeout).
pub(crate) fn run_with(
    fake: FakeBackend,
    options: Options,
    configure: impl FnOnce(Service) -> Service,
) -> Running {
    let activity = Arc::new(Activity::new());
    let service = configure(Service::new(Arc::new(fake.clone()), Arc::clone(&activity)));
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let handle = start_with(listener, options, service, std_spawn).expect("server started");
    Running {
        fake,
        activity,
        handle,
    }
}

pub(crate) fn connect(addr: SocketAddr, request: &[u8]) -> TcpStream {
    let mut stream = TcpStream::connect(addr).expect("connect");
    stream.set_read_timeout(Some(WAIT)).expect("timeout");
    stream.write_all(request).expect("request sent");
    stream
}

/// Status code, head and body of a whole answer.
pub(crate) fn answer(mut stream: TcpStream) -> (u16, String, Vec<u8>) {
    let mut bytes = Vec::new();
    stream.read_to_end(&mut bytes).expect("answer read");
    let at = bytes
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .map(|at| at + 4)
        .expect("head");
    let head = String::from_utf8(bytes[..at].to_vec()).expect("head text");
    let code = head[9..12].parse().expect("code");
    (code, head, bytes[at..].to_vec())
}

pub(crate) fn get(running: &Running, target: &str) -> (u16, String, Vec<u8>) {
    let request = format!("GET {target} HTTP/1.1\r\nHost: {}\r\n\r\n", running.host());
    answer(connect(running.addr(), request.as_bytes()))
}

pub(crate) fn header<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    head.lines().skip(1).find_map(|line| {
        let (n, v) = line.split_once(": ")?;
        n.eq_ignore_ascii_case(name).then_some(v)
    })
}

fn id(n: u32) -> RecordingId {
    RecordingId::new(n).expect("id")
}

fn eventually(what: &str, check: impl Fn() -> bool) {
    let until = Instant::now() + WAIT;
    while !check() {
        assert!(Instant::now() < until, "{what}");
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn two_pages_load_during_a_long_download_and_it_counts_as_a_visitor() {
    let running = run_open(FakeBackend::new(LONG), |s| s);
    let request = format!(
        "GET /r/{LONG}.wav HTTP/1.1\r\nHost: {}\r\n\r\n",
        running.host()
    );
    let mut download = connect(running.addr(), request.as_bytes());
    let mut first = vec![0u8; 64 * 1024];
    download.read_exact(&mut first).expect("download running");
    // The browser reads no further: the worker waits in a write.
    assert_eq!(running.activity.snapshot().transfers, 1);

    let started = Instant::now();
    for _ in 0..2 {
        let (code, _, body) = get(&running, "/");
        assert_eq!(code, 200);
        assert!(String::from_utf8_lossy(&body).contains("memos<small>50</small>"));
    }
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(running.activity.snapshot().transfers, 1, "still a visitor");

    drop(download);
    eventually("the transfer ends with its connection", || {
        running.activity.snapshot().transfers == 0
    });
    assert!(
        running.activity.snapshot().idle_for.get() < 1000,
        "its end counts"
    );
    eventually("the reader is closed", || running.fake.open_readers() == 0);
    let stats = running.handle.stop().expect("stopped");
    assert_eq!((stats.served, stats.failed), (2, 1));
}

#[test]
fn a_whole_download_arrives_byte_for_byte() {
    let running = run_open(FakeBackend::new(5), |s| s);
    let (code, head, body) = get(&running, "/r/5.wav?dl=1");
    assert_eq!(code, 200);
    assert_eq!(Some(body), running.fake.file(id(5)));
    assert!(header(&head, "content-disposition").is_some());
    let (code, head, body) = get(&running, "/r/5.wav");
    assert_eq!(code, 200);
    assert_eq!(header(&head, "connection"), Some("close"));
    assert_eq!(
        body.len().to_string(),
        header(&head, "content-length").unwrap_or_default()
    );
    assert_eq!(running.activity.snapshot().transfers, 0);
    assert_eq!(running.activity.requests(), 2);
}

#[test]
fn a_broken_request_closes_only_its_connection() {
    let running = run_open(FakeBackend::new(LONG), |s| s);
    let host = running.host();
    let request = format!("GET /r/{LONG}.wav HTTP/1.1\r\nHost: {host}\r\n\r\n");
    let mut download = connect(running.addr(), request.as_bytes());
    let mut first = vec![0u8; 16 * 1024];
    download.read_exact(&mut first).expect("download running");

    // A body that never arrives in full.
    let mut cut = connect(
        running.addr(),
        format!("POST /settings/zone HTTP/1.1\r\nHost: {host}\r\nContent-Length: 10\r\n\r\nzone")
            .as_bytes(),
    );
    cut.shutdown(Shutdown::Write).expect("half close");
    let mut rest = Vec::new();
    // The server answers 400 or the connection just ends; either way only this one.
    let _ = cut.read_to_end(&mut rest);
    assert!(rest.is_empty() || rest.starts_with(b"HTTP/1.1 400 "));

    let too_long =
        format!("POST /settings/zone HTTP/1.1\r\nHost: {host}\r\nContent-Length: 8193\r\n\r\n");
    let (code, _, _) = answer(connect(running.addr(), too_long.as_bytes()));
    assert_eq!(code, 413);
    let json = format!(
        "POST /settings/zone HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{{}}"
    );
    assert_eq!(answer(connect(running.addr(), json.as_bytes())).0, 415);
    let garbage = connect(running.addr(), b"\x16\x03\x01 not http\r\n\r\n");
    assert_eq!(answer(garbage).0, 400);
    let mut huge = format!("GET / HTTP/1.1\r\nHost: {host}\r\nX: ").into_bytes();
    huge.resize(crate::http::HEAD_MAX + 10, b'a');
    huge.extend_from_slice(b"\r\n\r\n");
    let mut big = TcpStream::connect(running.addr()).expect("connect");
    big.set_read_timeout(Some(WAIT)).expect("timeout");
    let _ = big.write_all(&huge);
    let _ = big.shutdown(Shutdown::Write);
    let mut text = Vec::new();
    let _ = big.read_to_end(&mut text);
    assert!(text.starts_with(b"HTTP/1.1 431 "));

    assert_eq!(get(&running, "/status").0, 200, "the page still answers");
    let mut more = vec![0u8; 256 * 1024];
    download
        .read_exact(&mut more)
        .expect("the download goes on");
    assert_eq!(
        running.fake.settings().zone.map(|z| z.as_str()),
        Some("Europe/Berlin")
    );
}

#[test]
fn another_host_is_sent_to_the_address() {
    // The gate is closed (no password yet), which is what a name the device accepts shows: the
    // step, not the address.
    let running = run(FakeBackend::new(3), |s| s.with_name("localhost"));
    let port = running.addr().port();
    for host in [
        format!("127.0.0.1:{port}"),
        format!("nota.local:{port}"),
        format!("NOTA.LOCAL.:{port}"),
        format!("localhost:{port}"),
    ] {
        let request = format!("GET / HTTP/1.1\r\nHost: {host}\r\n\r\n");
        assert_eq!(
            answer(connect(running.addr(), request.as_bytes())).0,
            303,
            "{host}"
        );
    }
    for host in [
        format!("evil.example:{port}"),
        format!("nota.local:{}", port.wrapping_add(1)),
        "127.0.0.1".to_string(),
        String::new(),
    ] {
        let request = format!("GET /settings HTTP/1.1\r\nHost: {host}\r\n\r\n");
        let (code, head, _) = answer(connect(running.addr(), request.as_bytes()));
        assert_eq!(code, 302, "{host:?}");
        let home = format!("http://127.0.0.1:{port}/");
        assert_eq!(header(&head, "location"), Some(home.as_str()));
    }
    // On the hotspot the device has no name.
    running.fake.set_mode(
        crate::backend::NetworkMode::Hotspot {
            ssid: "NOTA-3F2A".to_string(),
        },
        std::net::Ipv4Addr::new(192, 168, 4, 1),
        None,
    );
    let request = format!("GET / HTTP/1.1\r\nHost: nota.local:{port}\r\n\r\n");
    assert_eq!(answer(connect(running.addr(), request.as_bytes())).0, 302);
}

#[test]
fn head_sends_the_head_only() {
    let running = run_open(FakeBackend::new(3), |s| s);
    let size = running.fake.file(id(3)).expect("file").len().to_string();
    for (target, length) in [("/r/3.wav", Some(size.as_str())), ("/", None)] {
        let request = format!("HEAD {target} HTTP/1.1\r\nHost: {}\r\n\r\n", running.host());
        let (code, head, body) = answer(connect(running.addr(), request.as_bytes()));
        assert_eq!(code, 200);
        assert!(body.is_empty(), "{target}");
        if let Some(length) = length {
            assert_eq!(header(&head, "content-length"), Some(length));
        }
    }
    assert_eq!(running.fake.open_readers(), 0);
    assert_eq!(running.activity.snapshot().transfers, 0);
}

#[test]
fn no_memory_for_a_transfer_answers_503() {
    let asked = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&asked);
    let running = run_open(FakeBackend::new(3), move |s| {
        s.with_chunks(move || {
            counted.fetch_add(1, Ordering::SeqCst);
            None
        })
    });
    let (code, head, _) = get(&running, "/r/3.wav");
    assert_eq!(code, 503);
    assert_eq!(header(&head, "retry-after"), Some("2"));
    assert_eq!(asked.load(Ordering::SeqCst), 1);
    assert_eq!(running.fake.open_readers(), 0, "the reader is closed");
    assert_eq!(running.activity.snapshot().transfers, 0);
    assert_eq!(get(&running, "/").0, 200, "pages need no chunk");
    assert_eq!(asked.load(Ordering::SeqCst), 1);
}

#[test]
fn a_post_through_the_server() {
    let running = run_open(FakeBackend::new(3), |s| s);
    let body = "zone=America%2FNew_York";
    let request = format!(
        "POST /settings/zone HTTP/1.1\r\nHost: {}\r\nOrigin: http://{}\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\n\r\n{body}",
        running.host(),
        running.host(),
        body.len()
    );
    let (code, head, _) = answer(connect(running.addr(), request.as_bytes()));
    assert_eq!(code, 303);
    assert_eq!(
        header(&head, "location"),
        Some("/settings/wifi?msg=zone-saved")
    );
    assert_eq!(
        running.fake.settings().zone.map(|z| z.as_str()),
        Some("America/New_York")
    );
    // The same from another site.
    let request = request.replace(
        &format!("Origin: http://{}", running.host()),
        "Origin: http://evil.example",
    );
    assert_eq!(answer(connect(running.addr(), request.as_bytes())).0, 403);
}

/// A generated answer of `parts` pieces of `piece` bytes each.
struct Generated {
    parts: usize,
    piece: usize,
    dropped: Arc<AtomicUsize>,
}

impl crate::http::Producer for Generated {
    fn fill(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.parts == 0 {
            return Ok(0);
        }
        self.parts -= 1;
        let n = self.piece.min(buf.len());
        buf[..n].fill(b'g');
        Ok(n)
    }
}

impl Drop for Generated {
    fn drop(&mut self) {
        self.dropped.fetch_add(1, Ordering::SeqCst);
    }
}

fn generated(dropped: &Arc<AtomicUsize>) -> Response {
    Response::new(crate::http::StatusCode::OK).body(Body::Chunked(Box::new(Generated {
        parts: 3,
        piece: 10,
        dropped: Arc::clone(dropped),
    })))
}

#[test]
fn a_chunked_answer_takes_a_transfer_buffer_and_releases_it() {
    let asked = Arc::new(AtomicUsize::new(0));
    let running = run_open(FakeBackend::new(3), |s| s);
    let service = Service::new(
        Arc::new(running.fake.clone()),
        Arc::clone(&running.activity),
    );
    let dropped = Arc::new(AtomicUsize::new(0));
    let mut out = Vec::new();
    service
        .send(generated(&dropped), false, &mut out)
        .expect("sent");
    let at = out.windows(4).position(|w| w == b"\r\n\r\n").expect("head") + 4;
    assert!(String::from_utf8_lossy(&out[..at]).contains("Transfer-Encoding: chunked\r\n"));
    assert_eq!(
        &out[at..],
        b"a\r\ngggggggggg\r\na\r\ngggggggggg\r\na\r\ngggggggggg\r\n0\r\n\r\n"
    );
    assert_eq!(dropped.load(Ordering::SeqCst), 1);
    assert_eq!(running.activity.snapshot().transfers, 0, "released after");

    // Through the hook: one buffer per answer, none for a HEAD request.
    let counted = Arc::clone(&asked);
    let service = service.with_chunks(move || {
        counted.fetch_add(1, Ordering::SeqCst);
        Some(Box::new(vec![0u8; 64]))
    });
    let mut out = Vec::new();
    service
        .send(generated(&dropped), false, &mut out)
        .expect("sent");
    assert_eq!(asked.load(Ordering::SeqCst), 1);
    service
        .send(generated(&dropped), true, &mut Vec::new())
        .expect("head");
    assert_eq!(asked.load(Ordering::SeqCst), 1, "HEAD takes no buffer");
    assert_eq!(dropped.load(Ordering::SeqCst), 3);
}

#[test]
fn a_chunked_answer_without_memory_is_503_and_its_producer_is_dropped() {
    let running = run_open(FakeBackend::new(3), |s| s);
    let service = Service::new(
        Arc::new(running.fake.clone()),
        Arc::clone(&running.activity),
    )
    .with_chunks(|| None);
    let dropped = Arc::new(AtomicUsize::new(0));
    let mut out = Vec::new();
    service
        .send(generated(&dropped), false, &mut out)
        .expect("answered");
    assert!(out.starts_with(b"HTTP/1.1 503 "));
    assert!(!out.windows(8).any(|w| w == b"gggggggg"));
    assert_eq!(dropped.load(Ordering::SeqCst), 1);
    assert_eq!(running.activity.snapshot().transfers, 0);
}
