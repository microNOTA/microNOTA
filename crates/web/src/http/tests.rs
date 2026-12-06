// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

use std::io::Cursor;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use proptest::prelude::*;

use super::*;

fn request(text: &str) -> Result<Request<'_>, Reject> {
    parse(text.as_bytes())
}

fn ok(text: &str) -> Request<'_> {
    match request(text) {
        Ok(request) => request,
        Err(e) => panic!("{text:?}: {e}"),
    }
}

/// A connection for [`Request::read`]: the bytes after the head, and what the server wrote.
struct Pipe {
    input: Cursor<Vec<u8>>,
    output: Vec<u8>,
}

impl Read for Pipe {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.input.read(buf)
    }
}

impl Write for Pipe {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.output.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn parses_the_request_line_and_headers() {
    let head = Head::parse("GET /r/12.wav?dl=1 HTTP/1.1\r\nHost: nota.local\r\nRange:  bytes=0-1 ")
        .expect("valid head");
    assert_eq!(head.method(), "GET");
    assert_eq!(head.target(), "/r/12.wav?dl=1");
    assert_eq!(head.header("host"), Some("nota.local"));
    assert_eq!(head.header("RANGE"), Some("bytes=0-1"));
    assert_eq!(head.header("Origin"), None);
    assert_eq!(head.headers().count(), 2);
}

#[test]
fn a_request_line_alone_is_a_head() {
    let head = Head::parse("POST /clock HTTP/1.0").expect("valid head");
    assert_eq!(head.method(), "POST");
    assert_eq!(head.headers().count(), 0);
}

#[test]
fn rejects_malformed_heads() {
    for text in [
        "",
        "GET",
        "GET /",
        "GET / HTTP/2",
        "GET  / HTTP/1.1",
        "GET / HTTP/1.1 extra",
        "G(T / HTTP/1.1",
        "GET / HTTP/1.1\r\nno colon here",
        "GET / HTTP/1.1\r\nBad Name: x",
    ] {
        assert_eq!(Head::parse(text), None, "{text:?}");
    }
}

#[test]
fn finds_the_end_of_the_head() {
    assert_eq!(find(b"ab\r\n\r\ncd", END_OF_HEAD), Some(2));
    assert_eq!(find(b"ab\r\n\r", END_OF_HEAD), None);
    assert_eq!(find(b"", END_OF_HEAD), None);
}

#[test]
fn a_request_has_method_decoded_path_and_query() {
    let r = ok("GET /r/%31%32.wav?dl=1&x=a+b%26c HTTP/1.1\r\nHost: nota.local\r\n\r\n");
    assert_eq!(r.method(), Method::Get);
    assert_eq!(r.path(), "/r/12.wav");
    assert_eq!(r.query().get("dl"), Some("1"));
    assert_eq!(r.query().get("x"), Some("a b&c"));
    assert_eq!(r.query().get("y"), None);
    assert_eq!(r.header("HOST"), Some("nota.local"));
    assert!(r.body().is_empty());
    assert_eq!(ok("HEAD / HTTP/1.1\r\n\r\n").method(), Method::Head);
    assert_eq!(ok("POST / HTTP/1.1\r\n\r\n").method(), Method::Post);
    assert_eq!(ok("PUT / HTTP/1.1\r\n\r\n").method(), Method::Other);
    assert_eq!(ok("get / HTTP/1.1\r\n\r\n").method(), Method::Other);
}

#[test]
fn a_plus_in_the_path_stays_a_plus() {
    assert_eq!(ok("GET /a+b HTTP/1.1\r\n\r\n").path(), "/a+b");
}

#[test]
fn malformed_targets_are_bad_requests() {
    for target in [
        "*",
        "http://nota.local/",
        "r/1.wav",
        "/%",
        "/%4",
        "/%zz",
        "/%ff",
        "/a%00b",
        "/a%0d%0aSet-Cookie:%20x",
        "/?a=%",
        "/?a=%C3",
    ] {
        let text = format!("GET {target} HTTP/1.1\r\n\r\n");
        assert_eq!(request(&text), Err(Reject::BadRequest), "{target}");
    }
}

#[test]
fn utf8_paths_decode() {
    assert_eq!(ok("GET /%C3%A4 HTTP/1.1\r\n\r\n").path(), "/ä");
}

#[test]
fn a_form_body_is_read_by_its_length() {
    let r = ok("POST /r/3/delete HTTP/1.1\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: 6\r\n\r\npage=2");
    assert_eq!(r.body(), b"page=2");
    assert_eq!(r.form().expect("form").get("page"), Some("2"));
}

#[test]
fn bytes_beyond_the_length_are_not_part_of_the_body() {
    let r = ok("POST / HTTP/1.1\r\nContent-Length: 3\r\n\r\na=1extra");
    assert_eq!(r.body(), b"a=1");
}

#[test]
fn form_types() {
    let with =
        |ct: &str| format!("POST / HTTP/1.1\r\nContent-Type: {ct}\r\nContent-Length: 3\r\n\r\na=1");
    let charset = with("application/x-www-form-urlencoded; charset=UTF-8");
    assert_eq!(ok(&charset).form().expect("form").get("a"), Some("1"));
    let upper = with("Application/X-WWW-Form-Urlencoded");
    assert!(ok(&upper).form().is_ok());
    let json = with("application/json");
    assert_eq!(ok(&json).form(), Err(Reject::UnsupportedMedia));
    let none = ok("POST / HTTP/1.1\r\nContent-Length: 3\r\n\r\na=1");
    assert_eq!(none.form().expect("form").get("a"), Some("1"));
    let empty = ok("POST / HTTP/1.1\r\nContent-Type: text/plain\r\n\r\n");
    assert_eq!(empty.form(), Ok(Form::default()));
}

#[test]
fn form_pairs() {
    let form = Form::parse(b"a=1&&b&c=&a=2&d=x%3Dy").expect("form");
    let pairs: Vec<_> = form.pairs().collect();
    assert_eq!(
        pairs,
        [("a", "1"), ("b", ""), ("c", ""), ("a", "2"), ("d", "x=y")]
    );
    assert_eq!(form.get("a"), Some("1"));
    assert_eq!(Form::parse(b"a=%G1"), Err(Reject::BadRequest));
    assert_eq!(Form::parse(b"a=%FF"), Err(Reject::BadRequest));
    assert_eq!(Form::parse(b""), Ok(Form::default()));
}

#[test]
fn the_head_limit_is_431() {
    let head_of = |len: usize| {
        let start = "GET / HTTP/1.1\r\nX: ";
        let pad = len - start.len() - END_OF_HEAD.len();
        format!("{start}{}\r\n\r\n", "a".repeat(pad))
    };
    let fits = head_of(HEAD_MAX);
    assert_eq!(fits.len(), HEAD_MAX);
    assert!(request(&fits).is_ok());
    let over = head_of(HEAD_MAX + 1);
    assert_eq!(request(&over), Err(Reject::HeadTooLarge));
    let endless = "a".repeat(HEAD_MAX);
    assert_eq!(request(&endless), Err(Reject::HeadTooLarge));
    assert_eq!(request("GET / HTTP/1.1\r\n"), Err(Reject::Incomplete));
    assert_eq!(Reject::HeadTooLarge.status().code(), 431);
}

#[test]
fn the_body_limit_is_413() {
    assert_eq!(BODY_MAX, 8 * 1024, "K_WEB_BODY_MAX is 8 KiB");
    let body = "a".repeat(BODY_MAX + 1);
    let with = |len: usize| format!("POST / HTTP/1.1\r\nContent-Length: {len}\r\n\r\n{body}");
    let fits = with(BODY_MAX);
    assert_eq!(ok(&fits).body().len(), BODY_MAX);
    assert_eq!(request(&with(BODY_MAX + 1)), Err(Reject::BodyTooLarge));
    let huge = "POST / HTTP/1.1\r\nContent-Length: 99999999999999999999999\r\n\r\n";
    assert_eq!(request(huge), Err(Reject::BadRequest));
    assert_eq!(Reject::BodyTooLarge.status().code(), 413);
}

#[test]
fn bad_lengths_are_400() {
    for header in [
        "Content-Length: -1",
        "Content-Length: +1",
        "Content-Length: 1 2",
        "Content-Length: 0x10",
        "Content-Length:",
        "Content-Length: 1\r\nContent-Length: 2",
        "Transfer-Encoding: chunked",
    ] {
        let text = format!("POST / HTTP/1.1\r\n{header}\r\n\r\n12");
        assert_eq!(request(&text), Err(Reject::BadRequest), "{header}");
    }
    let same = "POST / HTTP/1.1\r\nContent-Length: 2\r\ncontent-length: 2\r\n\r\n12";
    assert_eq!(ok(same).body(), b"12");
}

#[test]
fn a_short_body_is_incomplete() {
    let text = "POST / HTTP/1.1\r\nContent-Length: 10\r\n\r\nabc";
    assert_eq!(request(text), Err(Reject::Incomplete));
    assert_eq!(Reject::Incomplete.status().code(), 400);
}

#[test]
fn read_takes_the_body_from_the_connection() {
    let head = Head::parse("POST /x HTTP/1.1\r\nContent-Length: 5").expect("head");
    let mut pipe = Pipe {
        input: Cursor::new(b"a=b&cmore".to_vec()),
        output: Vec::new(),
    };
    let r = Request::read(head, &mut pipe).expect("request");
    assert_eq!(r.body(), b"a=b&c");
    assert!(pipe.output.is_empty());
    let mut short = Pipe {
        input: Cursor::new(b"a=".to_vec()),
        output: Vec::new(),
    };
    assert_eq!(
        Request::read(head, &mut short).map(|_| ()),
        Err(Reject::Incomplete)
    );
}

#[test]
fn read_answers_expect_continue_before_the_body() {
    let head =
        Head::parse("POST /x HTTP/1.1\r\nExpect: 100-continue\r\nContent-Length: 3").expect("head");
    let mut pipe = Pipe {
        input: Cursor::new(b"a=1".to_vec()),
        output: Vec::new(),
    };
    let r = Request::read(head, &mut pipe).expect("request");
    assert_eq!(r.body(), b"a=1");
    assert_eq!(pipe.output, b"HTTP/1.1 100 Continue\r\n\r\n");
    let too_big = Head::parse("POST /x HTTP/1.1\r\nExpect: 100-continue\r\nContent-Length: 8193")
        .expect("head");
    let mut quiet = Pipe {
        input: Cursor::new(Vec::new()),
        output: Vec::new(),
    };
    assert_eq!(
        Request::read(too_big, &mut quiet).map(|_| ()),
        Err(Reject::BodyTooLarge)
    );
    assert!(quiet.output.is_empty(), "no 100 for a body that is refused");
}

#[test]
fn ranges() {
    let size = 1000;
    let cases = [
        (None, Ranged::Whole),
        (Some("bytes=0-1"), Ranged::Part { start: 0, end: 1 }),
        (Some("bytes=0-0"), Ranged::Part { start: 0, end: 0 }),
        (
            Some("bytes=100-199"),
            Ranged::Part {
                start: 100,
                end: 199,
            },
        ),
        (
            Some("bytes=100-"),
            Ranged::Part {
                start: 100,
                end: 999,
            },
        ),
        (
            Some("bytes=-100"),
            Ranged::Part {
                start: 900,
                end: 999,
            },
        ),
        (Some("bytes=-5000"), Ranged::Part { start: 0, end: 999 }),
        (
            Some("bytes=990-5000"),
            Ranged::Part {
                start: 990,
                end: 999,
            },
        ),
        (Some(" Bytes = 5 - 6 "), Ranged::Part { start: 5, end: 6 }),
        (
            Some("bytes=999-"),
            Ranged::Part {
                start: 999,
                end: 999,
            },
        ),
        (Some("bytes=1000-"), Ranged::Unsatisfiable),
        (Some("bytes=1000-1001"), Ranged::Unsatisfiable),
        (Some("bytes=-0"), Ranged::Unsatisfiable),
        (Some("bytes=0-1,5-6"), Ranged::Whole),
        (Some("bytes=0-1, 1000-"), Ranged::Whole),
        (Some("bytes=5-4"), Ranged::Whole),
        (Some("bytes=-"), Ranged::Whole),
        (Some("bytes=a-b"), Ranged::Whole),
        (Some("bytes=1"), Ranged::Whole),
        (Some("items=0-1"), Ranged::Whole),
        (Some("bytes 0-1"), Ranged::Whole),
        (Some("bytes=99999999999999999999-"), Ranged::Whole),
        (Some(""), Ranged::Whole),
    ];
    for (header, expected) in cases {
        assert_eq!(range(header, size), expected, "{header:?}");
    }
    assert_eq!(range(Some("bytes=0-1"), 0), Ranged::Unsatisfiable);
    assert_eq!(range(Some("bytes=-1"), 0), Ranged::Unsatisfiable);
}

#[test]
fn safari_probes_two_bytes() {
    assert_eq!(
        range(Some("bytes=0-1"), 44),
        Ranged::Part { start: 0, end: 1 }
    );
}

/// A file of `size` bytes whose byte n is n mod 251; `fail_at` fails the read that reaches it.
struct Pattern {
    size: u64,
    fail_at: Option<u64>,
    reads: usize,
}

impl ReadAt for Pattern {
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        self.reads += 1;
        let n = buf.len().min(self.size.saturating_sub(offset) as usize);
        if self.fail_at.is_some_and(|at| at < offset + n as u64) {
            return Err(io::Error::from(io::ErrorKind::NotFound));
        }
        for (i, b) in buf[..n].iter_mut().enumerate() {
            *b = ((offset + i as u64) % 251) as u8;
        }
        Ok(n)
    }
}

fn pattern(size: u64, fail_at: Option<u64>) -> Box<Pattern> {
    Box::new(Pattern {
        size,
        fail_at,
        reads: 0,
    })
}

fn written(response: Response, head_only: bool) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut scratch = [0u8; 64];
    response.write_to(&mut out, &mut scratch, head_only)?;
    Ok(out)
}

fn split(bytes: &[u8]) -> (String, Vec<u8>) {
    let at = find(bytes, END_OF_HEAD).expect("end of head") + END_OF_HEAD.len();
    (
        String::from_utf8(bytes[..at].to_vec()).expect("text head"),
        bytes[at..].to_vec(),
    )
}

#[test]
fn a_response_has_length_and_closes() {
    let response = Response::new(StatusCode::OK)
        .header("Content-Type", "text/plain")
        .body(Body::Static(b"hello"));
    assert_eq!(response.header_value("content-type"), Some("text/plain"));
    let (head, body) = split(&written(response, false).expect("written"));
    assert_eq!(
        head,
        "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 5\r\nConnection: close\r\n\r\n"
    );
    assert_eq!(body, b"hello");
}

#[test]
fn head_only_sends_the_length_without_the_body() {
    let response = Response::new(StatusCode::OK).body(Body::Bytes(b"hello".to_vec()));
    let (head, body) = split(&written(response, true).expect("written"));
    assert!(head.contains("Content-Length: 5\r\n"), "{head}");
    assert!(body.is_empty());
}

#[test]
fn header_values_cannot_break_the_head() {
    let response = Response::new(StatusCode::SEE_OTHER).header("Location", "/a\r\nSet-Cookie: x");
    assert_eq!(response.header_value("location"), Some("/aSet-Cookie: x"));
    let (head, _) = split(&written(response, false).expect("written"));
    assert_eq!(head.matches("\r\n").count(), 5, "{head}");
}

#[test]
fn a_stream_is_sent_piece_by_piece() {
    let source = pattern(1000, None);
    let response = Response::new(StatusCode::PARTIAL_CONTENT).body(Body::Stream {
        source,
        start: 100,
        len: 300,
    });
    let (head, body) = split(&written(response, false).expect("written"));
    assert!(head.starts_with("HTTP/1.1 206 Partial Content\r\n"));
    assert!(head.contains("Content-Length: 300\r\n"));
    let expected: Vec<u8> = (100..400u64).map(|n| (n % 251) as u8).collect();
    assert_eq!(body, expected);
}

#[test]
fn a_stream_that_fails_or_ends_early_is_an_error_after_the_head() {
    for source in [pattern(1000, Some(200)), pattern(150, None)] {
        let response = Response::new(StatusCode::OK).body(Body::Stream {
            source,
            start: 0,
            len: 1000,
        });
        let mut out = Vec::new();
        let mut scratch = [0u8; 64];
        assert!(response.write_to(&mut out, &mut scratch, false).is_err());
        let (head, body) = split(&out);
        assert!(head.contains("Content-Length: 1000\r\n"));
        assert!(body.len() < 1000, "{} bytes sent", body.len());
    }
}

/// Pieces of a generated body; `fail_after` pieces are followed by an error. `dropped` is set
/// when the producer is dropped (the response is gone).
struct Pieces {
    pieces: std::vec::IntoIter<Vec<u8>>,
    fail_after: Option<usize>,
    given: usize,
    dropped: Arc<AtomicBool>,
}

impl Producer for Pieces {
    fn fill(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        assert!(!buf.is_empty());
        if self.fail_after == Some(self.given) {
            return Err(io::Error::from(io::ErrorKind::Other));
        }
        self.given += 1;
        let Some(piece) = self.pieces.next() else {
            return Ok(0);
        };
        assert!(piece.len() <= buf.len(), "a test piece must fit");
        buf[..piece.len()].copy_from_slice(&piece);
        Ok(piece.len())
    }
}

impl Drop for Pieces {
    fn drop(&mut self) {
        self.dropped.store(true, Ordering::SeqCst);
    }
}

fn pieces(parts: &[&[u8]], fail_after: Option<usize>) -> (Body, Arc<AtomicBool>) {
    let dropped = Arc::new(AtomicBool::new(false));
    let body = Body::Chunked(Box::new(Pieces {
        pieces: parts
            .iter()
            .map(|p| p.to_vec())
            .collect::<Vec<_>>()
            .into_iter(),
        fail_after,
        given: 0,
        dropped: Arc::clone(&dropped),
    }));
    (body, dropped)
}

/// The data chunks of a chunked body, or `None` unless it is well formed and ends with the final
/// `0` chunk (what a browser takes for a whole download).
fn dechunk(mut body: &[u8]) -> Option<Vec<Vec<u8>>> {
    let mut chunks = Vec::new();
    loop {
        let at = find(body, b"\r\n")?;
        let size = usize::from_str_radix(std::str::from_utf8(&body[..at]).ok()?, 16).ok()?;
        body = &body[at + 2..];
        if size == 0 {
            return (body == b"\r\n").then_some(chunks);
        }
        if body.len() < size + 2 || &body[size..size + 2] != b"\r\n" {
            return None;
        }
        chunks.push(body[..size].to_vec());
        body = &body[size + 2..];
    }
}

fn chunked_with(
    body: Body,
    scratch: &mut [u8],
    head_only: bool,
) -> (io::Result<()>, String, Vec<u8>) {
    let response = Response::new(StatusCode::OK).body(body);
    let mut out = Vec::new();
    let outcome = response.write_to(&mut out, scratch, head_only);
    let (head, body) = split(&out);
    (outcome, head, body)
}

#[test]
fn a_chunked_body_is_sent_as_chunks_and_ends_with_the_final_chunk() {
    let big = vec![b'z'; 300];
    let (body, dropped) = pieces(&[b"hello", b" ", &big, b"!"], None);
    let (outcome, head, bytes) = chunked_with(body, &mut [0u8; 400], false);
    outcome.expect("written");
    assert_eq!(
        head,
        "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n"
    );
    assert!(!head.contains("Content-Length"));
    assert_eq!(&bytes[..9], b"5\r\nhello\r");
    assert!(bytes.ends_with(b"1\r\n!\r\n0\r\n\r\n"));
    let chunks = dechunk(&bytes).expect("well formed");
    assert_eq!(
        chunks,
        [b"hello".to_vec(), b" ".to_vec(), big, b"!".to_vec()]
    );
    assert!(
        dropped.load(Ordering::SeqCst),
        "the producer goes with the response"
    );
}

/// A producer of `total` bytes (`b'a'`, `b'b'`, … by their place), then the end.
struct Counted {
    total: u64,
    at: u64,
}

impl Producer for Counted {
    fn fill(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        assert!(!buf.is_empty());
        let n = usize::try_from(self.total - self.at)
            .unwrap_or(usize::MAX)
            .min(buf.len());
        for slot in &mut buf[..n] {
            *slot = b'a' + (self.at % 26) as u8;
            self.at += 1;
        }
        Ok(n)
    }
}

fn sized_with(
    len: u64,
    total: u64,
    scratch: &mut [u8],
    head_only: bool,
) -> (io::Result<()>, String, Vec<u8>) {
    let body = Body::Sized {
        len,
        source: Box::new(Counted { total, at: 0 }),
    };
    chunked_with(body, scratch, head_only)
}

#[test]
fn a_sized_body_has_its_content_length_and_exactly_those_bytes() {
    for scratch in [1, 7, 64, 1000] {
        let (outcome, head, bytes) = sized_with(1000, 1000, &mut vec![0u8; scratch], false);
        outcome.expect("written");
        assert_eq!(
            head,
            "HTTP/1.1 200 OK\r\nContent-Length: 1000\r\nConnection: close\r\n\r\n"
        );
        assert!(!head.contains("Transfer-Encoding"));
        let want: Vec<u8> = (0..1000u64).map(|i| b'a' + (i % 26) as u8).collect();
        assert_eq!(bytes, want, "a buffer of {scratch} B");
    }
}

#[test]
fn a_sized_body_that_ends_short_is_an_error_and_one_with_more_is_cut() {
    let (outcome, head, bytes) = sized_with(1000, 900, &mut [0u8; 64], false);
    assert_eq!(outcome.unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
    assert!(head.contains("Content-Length: 1000\r\n"));
    assert_eq!(
        bytes.len(),
        900,
        "what was there went out, the length was not met"
    );
    let (outcome, _, bytes) = sized_with(10, 1_000_000, &mut [0u8; 64], false);
    outcome.expect("written");
    assert_eq!(bytes.len(), 10);
}

#[test]
fn a_sized_body_whose_producer_fails_ends_with_the_error() {
    struct Fails(bool);
    impl Producer for Fails {
        fn fill(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if std::mem::replace(&mut self.0, true) {
                return Err(io::Error::from(io::ErrorKind::Other));
            }
            buf[0] = b'x';
            Ok(1)
        }
    }
    let body = Body::Sized {
        len: 5,
        source: Box::new(Fails(false)),
    };
    let (outcome, _, bytes) = chunked_with(body, &mut [0u8; 64], false);
    assert!(outcome.is_err());
    assert_eq!(bytes, b"x");
}

#[test]
fn a_sized_body_needs_the_buffer_and_a_head_request_reads_none_of_it() {
    let body = Body::Sized {
        len: 5,
        source: Box::new(Counted { total: 5, at: 0 }),
    };
    assert!(body.needs_buffer());
    assert_eq!(body.len(), 5);
    let (outcome, head, bytes) = sized_with(500, 500, &mut [], true);
    outcome.expect("head only");
    assert!(head.contains("Content-Length: 500\r\n"));
    assert!(bytes.is_empty());
    let (outcome, _, _) = sized_with(500, 500, &mut [], false);
    assert_eq!(outcome.unwrap_err().kind(), io::ErrorKind::InvalidInput);
}

#[test]
fn a_chunk_is_written_with_a_single_write() {
    struct Counting(Vec<usize>);
    impl Write for Counting {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.push(buf.len());
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let (body, _) = pieces(&[b"abc", b"defgh"], None);
    let mut out = Counting(Vec::new());
    Response::new(StatusCode::OK)
        .body(body)
        .write_to(&mut out, &mut [0u8; 64], false)
        .expect("written");
    // The head, then "3\r\nabc\r\n", "5\r\ndefgh\r\n" and "0\r\n\r\n".
    assert_eq!(&out.0[1..], [8, 10, 5]);
}

#[test]
fn a_piece_is_cut_to_the_room_of_the_buffer() {
    struct Endless;
    impl Producer for Endless {
        fn fill(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            buf.fill(b'q');
            Ok(buf.len() + 100)
        }
    }
    let response = Response::new(StatusCode::OK).body(Body::Chunked(Box::new(Endless)));
    let mut out = Vec::new();
    let mut scratch = [0u8; 20];
    // The producer never ends: stop it with a writer that gives up after three chunks.
    struct Limited<'a>(&'a mut Vec<u8>, usize);
    impl Write for Limited<'_> {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.1 += 1;
            if self.1 > 4 {
                return Err(io::Error::from(io::ErrorKind::BrokenPipe));
            }
            self.0.extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    assert!(response
        .write_to(&mut Limited(&mut out, 0), &mut scratch, false)
        .is_err());
    let (_, body) = split(&out);
    // 20 bytes of buffer: 2 digits and CRLF ahead, CRLF behind, 14 bytes of room.
    let one = b"e\r\nqqqqqqqqqqqqqq\r\n";
    assert_eq!(body, [one.as_slice(), &one[..], &one[..]].concat());
}

#[test]
fn an_empty_chunked_body_is_only_the_final_chunk() {
    let (body, _) = pieces(&[], None);
    let (outcome, head, bytes) = chunked_with(body, &mut [0u8; 64], false);
    outcome.expect("written");
    assert!(head.contains("Transfer-Encoding: chunked\r\n"));
    assert_eq!(bytes, b"0\r\n\r\n");
    assert_eq!(dechunk(&bytes), Some(Vec::new()));
}

#[test]
fn a_producer_error_ends_the_stream_without_the_final_chunk() {
    let (body, dropped) = pieces(&[b"one", b"two", b"three"], Some(2));
    let (outcome, head, bytes) = chunked_with(body, &mut [0u8; 64], false);
    assert!(outcome.is_err());
    assert!(head.contains("Transfer-Encoding: chunked\r\n"));
    assert_eq!(bytes, b"3\r\none\r\n3\r\ntwo\r\n");
    assert_eq!(dechunk(&bytes), None, "a cut download is visible");
    assert!(dropped.load(Ordering::SeqCst));
    // Failing before the first piece sends the head and nothing else.
    let (body, _) = pieces(&[b"one"], Some(0));
    let (outcome, _, bytes) = chunked_with(body, &mut [0u8; 64], false);
    assert!(outcome.is_err());
    assert!(bytes.is_empty());
}

#[test]
fn a_client_that_closes_early_ends_the_producer() {
    struct Gone(usize);
    impl Write for Gone {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            if self.0 == 0 {
                return Err(io::Error::from(io::ErrorKind::BrokenPipe));
            }
            self.0 -= 1;
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let (body, dropped) = pieces(&[b"one", b"two", b"three", b"four"], None);
    // The head and one chunk go out; the next write fails.
    let outcome =
        Response::new(StatusCode::OK)
            .body(body)
            .write_to(&mut Gone(2), &mut [0u8; 64], false);
    assert!(outcome.is_err());
    assert!(
        dropped.load(Ordering::SeqCst),
        "nothing is produced for nobody"
    );
}

#[test]
fn a_chunked_head_request_sends_the_head_only() {
    let (body, dropped) = pieces(&[b"never"], None);
    let (outcome, head, bytes) = chunked_with(body, &mut [], true);
    outcome.expect("written");
    assert!(head.contains("Transfer-Encoding: chunked\r\n"));
    assert!(bytes.is_empty());
    assert!(dropped.load(Ordering::SeqCst));
}

#[test]
fn a_chunked_body_needs_room_for_the_framing() {
    for size in [0, 1, 2, 5] {
        let (body, _) = pieces(&[b"x"], None);
        let (outcome, _, _) = chunked_with(body, &mut vec![0u8; size], false);
        assert!(outcome.is_err(), "{size} bytes");
    }
    let (body, _) = pieces(&[b"x"], None);
    let (outcome, _, bytes) = chunked_with(body, &mut [0u8; 6], false);
    outcome.expect("one byte of room is enough");
    assert_eq!(dechunk(&bytes), Some(vec![b"x".to_vec()]));
}

#[test]
fn chunk_sizes_are_lower_case_hex_of_any_width() {
    for (size, digits) in [(15, 1), (16, 2), (255, 2), (256, 3), (8192, 4), (65_536, 5)] {
        assert_eq!(hex_digits(size), digits, "{size}");
    }
    let piece = vec![b'a'; 4096];
    let (body, _) = pieces(&[&piece[..]], None);
    let (outcome, _, bytes) = chunked_with(body, &mut vec![0u8; 8192], false);
    outcome.expect("written");
    assert!(bytes.starts_with(b"1000\r\naaa"));
    assert_eq!(dechunk(&bytes), Some(vec![piece]));
}

#[test]
fn a_stream_needs_a_buffer() {
    let response = Response::new(StatusCode::OK).body(Body::Stream {
        source: pattern(10, None),
        start: 0,
        len: 10,
    });
    let mut out = Vec::new();
    assert!(response.write_to(&mut out, &mut [], false).is_err());
}

#[test]
fn percent_decoding() {
    assert_eq!(percent_decode(b"a%20b+c", false), Some(b"a b+c".to_vec()));
    assert_eq!(percent_decode(b"a%20b+c", true), Some(b"a b c".to_vec()));
    assert_eq!(percent_decode(b"%2e%2E", false), Some(b"..".to_vec()));
    assert_eq!(percent_decode(b"%", false), None);
    assert_eq!(percent_decode(b"%a", false), None);
    assert_eq!(percent_decode(b"%ag", false), None);
}

#[test]
fn percent_encoding_keeps_only_unreserved_bytes_and_round_trips() {
    assert_eq!(percent_encode("Home-1_a.b~"), "Home-1_a.b~");
    assert_eq!(
        percent_encode("a b&c=d?e#f/g%"),
        "a%20b%26c%3Dd%3Fe%23f%2Fg%25"
    );
    assert_eq!(percent_encode("Café ☕"), "Caf%C3%A9%20%E2%98%95");
    for text in ["", "plain", "Café ☕ & Co", "a+b", "100%"] {
        let decoded = percent_decode(percent_encode(text).as_bytes(), true);
        assert_eq!(decoded, Some(text.as_bytes().to_vec()), "{text:?}");
    }
}

fn encode(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' => char::from(b).to_string(),
            b' ' => "+".to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

proptest! {
    #[test]
    fn parse_never_panics_and_keeps_the_limits(bytes in proptest::collection::vec(any::<u8>(), 0..6000)) {
        if let Ok(r) = parse(&bytes) {
            let head_len = find(&bytes, END_OF_HEAD).expect("a parsed request has a head");
            prop_assert!(head_len + END_OF_HEAD.len() <= HEAD_MAX);
            prop_assert!(r.body().len() <= BODY_MAX);
            prop_assert!(r.path().starts_with('/'));
            let _ = r.form();
        }
    }

    #[test]
    fn parse_never_panics_on_request_like_text(
        method in "(GET|POST|HEAD|PUT)",
        target in "/[ -~]{0,40}",
        headers in proptest::collection::vec(("[A-Za-z-]{1,16}", "[ -~]{0,30}"), 0..8),
        body in "[ -~]{0,64}",
    ) {
        let mut text = format!("{method} {target} HTTP/1.1\r\n");
        for (name, value) in &headers {
            text.push_str(&format!("{name}: {value}\r\n"));
        }
        text.push_str("\r\n");
        text.push_str(&body);
        if let Ok(r) = parse(text.as_bytes()) {
            prop_assert!(r.body().len() <= body.len());
        }
    }

    #[test]
    fn range_answers_stay_inside_the_file(header in "[ -~]{0,40}", size in 0u64..10_000) {
        if let Ranged::Part { start, end } = range(Some(&header), size) {
            prop_assert!(start <= end && end < size);
        }
    }

    #[test]
    fn numeric_ranges_stay_inside_the_file(a in 0u64..5000, b in 0u64..5000, size in 0u64..4000) {
        for header in [format!("bytes={a}-{b}"), format!("bytes={a}-"), format!("bytes=-{b}")] {
            if let Ranged::Part { start, end } = range(Some(&header), size) {
                prop_assert!(start <= end && end < size, "{header} of {size}");
            }
        }
    }

    #[test]
    fn forms_round_trip(name in "[a-z]{1,8}", value in "\\PC{0,20}") {
        let encoded = format!("{}={}", encode(&name), encode(&value));
        let form = Form::parse(encoded.as_bytes()).expect("encoded form");
        prop_assert_eq!(form.get(&name), Some(value.as_str()));
    }

    #[test]
    fn form_parse_never_panics(bytes in proptest::collection::vec(any::<u8>(), 0..200)) {
        let _ = Form::parse(&bytes);
    }
}

impl Waits for Pipe {
    fn io_timeout(&self) -> Duration {
        Duration::from_secs(1)
    }

    fn wait_at_most(&mut self, _wait: Duration) -> io::Result<()> {
        Ok(())
    }
}

fn pipe(input: Vec<u8>) -> Pipe {
    Pipe {
        input: Cursor::new(input),
        output: Vec::new(),
    }
}

/// Header values that hurt: lengths in every shape, doubled, signed, spaced, huge.
fn length_value() -> impl Strategy<Value = String> {
    prop_oneof![
        (0u64..20_000).prop_map(|n| n.to_string()),
        any::<u64>().prop_map(|n| n.to_string()),
        "[0-9]{15,30}",
        "[ +\\-0-9a-fx]{0,12}",
        Just(String::new()),
    ]
}

fn media_value() -> impl Strategy<Value = String> {
    prop_oneof![
        Just("application/x-www-form-urlencoded".to_string()),
        Just("application/json".to_string()),
        Just("APPLICATION/JSON; charset=utf-8".to_string()),
        "[ -~]{0,40}",
    ]
}

/// The head text a browser sends, with a misbehaving or hostile field set.
fn hostile_head() -> impl Strategy<Value = String> {
    (
        prop_oneof![
            Just("POST"),
            Just("GET"),
            Just("HEAD"),
            Just("PUT"),
            Just("X-1")
        ],
        prop_oneof![
            Just("/data/import".to_string()),
            Just("/x".to_string()),
            "/[ -~]{0,60}",
            "[ -~]{0,20}",
            "/%[0-9A-Fa-fg-z]{0,3}[ -~]{0,10}",
        ],
        proptest::collection::vec(
            prop_oneof![
                length_value().prop_map(|v| ("Content-Length".to_string(), v)),
                media_value().prop_map(|v| ("Content-Type".to_string(), v)),
                Just(("Expect".to_string(), "100-continue".to_string())),
                Just(("Transfer-Encoding".to_string(), "chunked".to_string())),
                ("[A-Za-z-]{1,12}", "[ -~]{0,30}"),
            ],
            0..8,
        ),
    )
        .prop_map(|(method, target, fields)| {
            let mut text = format!("{method} {target} HTTP/1.1");
            for (name, value) in fields {
                text.push_str(&format!("\r\n{name}: {value}"));
            }
            text
        })
}

/// Heads that are nearly right (so that the body paths run): a length near the body, and the types.
fn nearly_right_head() -> impl Strategy<Value = String> {
    (
        0u64..400,
        media_value(),
        any::<bool>(),
        "(/data/import|/x)(\\?[ -~]{0,12})?",
    )
        .prop_map(|(length, media, expect, target)| {
            let more = if expect {
                "\r\nExpect: 100-continue"
            } else {
                ""
            };
            format!(
                "POST {target} HTTP/1.1\r\nContent-Type: {media}\r\nContent-Length: {length}{more}"
            )
        })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]

    #[test]
    fn a_head_of_any_text_is_a_head_or_none(text in "\\PC{0,300}", ctl in "[\\x00-\\x7f]{0,300}") {
        for text in [text.as_str(), ctl.as_str()] {
            if let Some(head) = Head::parse(text) {
                prop_assert!(!head.method().is_empty() && head.target().starts_with(|c: char| c != ' '));
                for (name, value) in head.headers() {
                    prop_assert!(head.header(name).is_some());
                    prop_assert!(!name.is_empty() && value == value.trim());
                }
            }
        }
    }

    #[test]
    fn a_body_read_from_the_connection_is_as_long_as_it_was_announced(
        text in prop_oneof![hostile_head(), nearly_right_head()],
        body in proptest::collection::vec(any::<u8>(), 0..300),
    ) {
        let Some(head) = Head::parse(&text) else { return Ok(()); };
        let mut connection = pipe(body.clone());
        if let Ok(request) = Request::read(head, &mut connection) {
            prop_assert!(request.body().len() <= BODY_MAX && request.body().len() <= body.len());
            prop_assert_eq!(request.body(), &body[..request.body().len()]);
            let _ = request.form();
            let _ = request.query().pairs().count();
        }
    }

    #[test]
    fn an_upload_head_is_refused_or_has_a_body_in_bounds_that_ends(
        text in prop_oneof![hostile_head(), nearly_right_head()],
        body in proptest::collection::vec(any::<u8>(), 0..300),
    ) {
        let Some(head) = Head::parse(&text) else { return Ok(()); };
        let _ = is_upload(&head);
        let mut connection = pipe(body.clone());
        if let Ok((request, mut upload)) = Request::read_upload(head, &mut connection) {
            prop_assert!(request.body().is_empty());
            prop_assert!((1..=UPLOAD_MAX).contains(&upload.remaining()));
            let mut seen = Vec::new();
            let read = upload.reader(&mut connection).read_to_end(&mut seen);
            prop_assert!(seen.len() <= body.len());
            // The body is read to its announced end or to the connection's; a drain then ends too.
            if read.is_ok() && upload.remaining() > 0 {
                prop_assert!(upload.drain(&mut connection).is_err());
            }
        }
    }

    #[test]
    fn percent_decoding_and_forms_of_any_bytes_never_panic(
        bytes in proptest::collection::vec(any::<u8>(), 0..300),
        plus in any::<bool>(),
        media in media_value(),
    ) {
        if let Some(decoded) = percent_decode(&bytes, plus) {
            prop_assert!(decoded.len() <= bytes.len());
        }
        let _ = Form::parse(&bytes);
        let head_text = format!("POST /x?{} HTTP/1.1\r\nContent-Type: {media}\r\nContent-Length: {}",
            String::from_utf8_lossy(&bytes).replace(['\r', '\n', ' '], ""), bytes.len());
        if let Some(head) = Head::parse(&head_text) {
            let mut connection = pipe(bytes.clone());
            if let Ok(request) = Request::read(head, &mut connection) {
                let _ = request.form();
            }
        }
    }
}
