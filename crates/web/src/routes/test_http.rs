// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Requests through the routes and their answers as a browser receives them (route tests).

use std::io;

use crate::fake::FakeBackend;
use crate::http::{self, Response, END_OF_HEAD};
use crate::routes::respond;

/// A response as the browser receives it.
pub(crate) struct Answer {
    pub code: u16,
    pub head: String,
    pub body: Vec<u8>,
}

impl Answer {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.head.lines().skip(1).find_map(|line| {
            let (n, v) = line.split_once(": ")?;
            n.eq_ignore_ascii_case(name).then_some(v)
        })
    }

    pub fn text(&self) -> String {
        String::from_utf8(self.body.clone()).expect("UTF-8 page")
    }
}

pub(crate) fn written(response: Response) -> (Vec<u8>, io::Result<()>) {
    let mut out = Vec::new();
    let mut scratch = [0u8; 8192];
    let outcome = response.write_to(&mut out, &mut scratch, false);
    (out, outcome)
}

pub(crate) fn split(bytes: &[u8]) -> Answer {
    let at = http::find(bytes, END_OF_HEAD).expect("head") + END_OF_HEAD.len();
    let head = String::from_utf8(bytes[..at].to_vec()).expect("text head");
    let code = head[9..12].parse().expect("status code");
    Answer {
        code,
        head,
        body: bytes[at..].to_vec(),
    }
}

pub(crate) fn request(fake: &FakeBackend, text: &str) -> Answer {
    let request = http::parse(text.as_bytes()).expect("valid request");
    let (bytes, outcome) = written(respond(&request, fake));
    outcome.expect("response written");
    split(&bytes)
}

pub(crate) fn get(fake: &FakeBackend, target: &str) -> Answer {
    request(
        fake,
        &format!("GET {target} HTTP/1.1\r\nHost: nota.local\r\n\r\n"),
    )
}

pub(crate) fn get_with(fake: &FakeBackend, target: &str, header: &str) -> Answer {
    request(
        fake,
        &format!("GET {target} HTTP/1.1\r\nHost: nota.local\r\n{header}\r\n\r\n"),
    )
}

pub(crate) fn post(fake: &FakeBackend, target: &str, headers: &str, body: &str) -> Answer {
    request(
        fake,
        &format!(
            "POST {target} HTTP/1.1\r\nHost: nota.local\r\n{headers}Content-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        ),
    )
}

/// The body of a chunked answer, put together; the final chunk must end it.
pub(crate) fn dechunk(mut rest: &[u8]) -> Vec<u8> {
    let mut body = Vec::new();
    loop {
        let end = rest
            .windows(2)
            .position(|w| w == b"\r\n")
            .expect("a chunk size");
        let size = usize::from_str_radix(std::str::from_utf8(&rest[..end]).unwrap(), 16)
            .expect("a hex size");
        if size == 0 {
            assert_eq!(&rest[end..], b"\r\n\r\n", "the final chunk ends the body");
            return body;
        }
        body.extend_from_slice(&rest[end + 2..end + 2 + size]);
        assert_eq!(&rest[end + 2 + size..end + 4 + size], b"\r\n");
        rest = &rest[end + 4 + size..];
    }
}
