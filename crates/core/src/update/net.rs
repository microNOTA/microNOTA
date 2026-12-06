// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The release source and the image fetch over a [`Wire`], one HTTPS GET at a time (the platform's `release` module is the wire; the sim and the
//! tests script one). [`Releases`] is the `ReleaseSource`: the list (`?per_page=10`, GitHub's `Accept` and a `User-Agent`, fed to the list reader in
//! pieces) and a release's manifest (64 KiB at most). [`Image`] is the `Fetch` for one release: `Range` from the part's length, the answer's
//! `Content-Range` checked against what was asked and the manifest's size. **One redirect is followed** (the files host of GitHub's asset URLs), to an
//! `https://` target of visible ASCII only; a second one, or a target that is not `https`, ends the request. A wire never follows redirects itself,
//! and the code does not rely on `Content-Length` or on a connection that closes after its answer (GitHub's file host sends chunked bodies and keeps
//! connections). Every request has `P_UPD_TIMEOUT`; the look's extra manifests wait for the radio-time budget.

use super::flow::ports::{Fetch, FetchError, Reply};
use super::flow::store::LookFailure;
use super::flow::ReleaseSource;
use super::manifest::releases::{ListReader, Release, MAX_MANIFEST_BYTES};
use super::manifest::{Manifest, ManifestReader, Unreachable};
use crate::params::{P_UPD_LOOK, P_UPD_TIMEOUT};
use crate::ports::Clock;
use crate::time::Millis;

/// The API host of the release list; a developer build's `release_url` replaces it.
pub const API_BASE: &str = "https://api.github.com";
/// The repository whose releases the device offers.
pub const REPO: &str = "microNOTA/microNOTA";
/// Releases one look asks for. About 27 KB of JSON each with the twelve assets of a release (1.9 KB per asset, measured on GitHub's answer for
/// another repository): 10 are about 270 KB, 30 would pass the reader's 512 KiB limit and fail every look.
pub const LIST_PER_PAGE: usize = 10;
/// GitHub refuses a request without one.
pub const USER_AGENT: &str = "microNOTA";
const ACCEPT_LIST: &str = "application/vnd.github+json";
/// The longest redirect target followed (GitHub's is about 1 KB).
pub const LOCATION_MAX: usize = 2048;
/// Read size into the readers.
const PIECE: usize = 2048;

/// What a wire says of an answer's head.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Head {
    pub status: u16,
    /// The `Location` header, at most [`LOCATION_MAX`] bytes (a longer one is not kept).
    pub location: Option<String>,
    /// The `Content-Range` header.
    pub content_range: Option<String>,
    /// The body's length when the answer announces one.
    pub length: Option<u64>,
}

/// A request that gave no answer or a body that broke off (the wire has logged why).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WireError;

/// One GET at a time over TLS; redirects are not followed.
pub trait Wire {
    /// Sends the request and reads the answer's head; its body follows through [`Wire::read`]. `wait` bounds the whole wait for the head.
    /// A body still open from an earlier request is dropped. `https://` URLs only.
    fn get(&mut self, url: &str, headers: &[(&str, &str)], wait: Millis)
        -> Result<Head, WireError>;
    /// The next piece of the body into `buf`, `Ok(0)` at its end. Gives up after `wait` without a byte; a read is short (a piece of at most a few
    /// KiB) or abortable, so the caller can stop in good time.
    fn read(&mut self, buf: &mut [u8], wait: Millis) -> Result<usize, WireError>;
    /// Ends the request; the rest of the body is dropped.
    fn close(&mut self);
}

/// The API host: a developer build's `release_url`, else GitHub's.
pub fn base(release_url: Option<&str>) -> &str {
    release_url.unwrap_or(API_BASE)
}

/// The list's URL on `base` (no trailing slash needed).
pub fn list_url(base: &str) -> String {
    format!(
        "{}/repos/{REPO}/releases?per_page={LIST_PER_PAGE}",
        base.trim_end_matches('/')
    )
}

/// `bytes first-last/total` of a `206` answer.
pub fn parse_content_range(text: &str) -> Option<(u64, u64, u64)> {
    let (unit, rest) = text.trim().split_once(' ')?;
    if !unit.eq_ignore_ascii_case("bytes") {
        return None;
    }
    let (span, total) = rest.trim().split_once('/')?;
    let (first, last) = span.split_once('-')?;
    let first: u64 = first.parse().ok()?;
    let last: u64 = last.parse().ok()?;
    let total: u64 = total.parse().ok()?;
    (first <= last && last < total).then_some((first, last, total))
}

fn is_redirect(status: u16) -> bool {
    matches!(status, 301 | 302 | 303 | 307 | 308)
}

fn usable_target(location: &str) -> bool {
    location.len() <= LOCATION_MAX
        && location
            .strip_prefix("https://")
            .is_some_and(|rest| !rest.is_empty())
        && location.bytes().all(|b| b.is_ascii_graphic())
}

/// Why a request ended without a usable answer.
enum Failed {
    /// No answer (the wire's error).
    Net,
    /// A redirect that is not followed: a second one, or a target that is no `https` address.
    Redirect,
}

struct Request<'a> {
    wire: &'a mut dyn Wire,
    clock: &'a dyn Clock,
    started: Millis,
}

impl Request<'_> {
    /// What is left of the request's `P_UPD_TIMEOUT`.
    fn left(&self) -> Millis {
        P_UPD_TIMEOUT.saturating_since(self.clock.now().saturating_since(self.started))
    }

    /// The final head after at most one redirect. Its body is still open.
    fn head(&mut self, url: &str, headers: &[(&str, &str)]) -> Result<Head, Failed> {
        let head = self.hop(url, headers)?;
        if !is_redirect(head.status) {
            return Ok(head);
        }
        let target = head
            .location
            .filter(|l| usable_target(l))
            .ok_or(Failed::Redirect)?;
        let head = self.hop(&target, headers)?;
        if is_redirect(head.status) {
            self.wire.close();
            return Err(Failed::Redirect);
        }
        Ok(head)
    }

    fn hop(&mut self, url: &str, headers: &[(&str, &str)]) -> Result<Head, Failed> {
        let wait = self.left();
        if wait.get() == 0 {
            return Err(Failed::Net);
        }
        self.wire.get(url, headers, wait).map_err(|_| Failed::Net)
    }

    /// Feeds the body to `sink` until its end (`Ok(true)`), a refusal by the sink (`Ok(false)`) or `P_UPD_TIMEOUT`.
    fn body(&mut self, sink: &mut dyn FnMut(&[u8]) -> bool) -> Result<bool, Failed> {
        let mut buf = vec![0u8; PIECE];
        loop {
            let wait = self.left();
            if wait.get() == 0 {
                return Err(Failed::Net);
            }
            let n = self.wire.read(&mut buf, wait).map_err(|_| Failed::Net)?;
            if n == 0 {
                return Ok(true);
            }
            if !sink(&buf[..n]) {
                return Ok(false);
            }
            crate::pause::point();
        }
    }
}

/// The release source over a wire.
pub struct Releases<'a> {
    wire: &'a mut dyn Wire,
    clock: &'a dyn Clock,
    list: String,
    spent: Millis,
    manifests: u32,
}

impl<'a> Releases<'a> {
    /// `base`: [`API_BASE`], or a developer build's `release_url`.
    pub fn new(wire: &'a mut dyn Wire, clock: &'a dyn Clock, base: &str) -> Releases<'a> {
        Releases {
            wire,
            clock,
            list: list_url(base),
            spent: Millis::new(0),
            manifests: 0,
        }
    }

    /// The time the look's requests have taken so far (the radio time to measure against `P_UPD_LOOK`).
    pub fn spent(&self) -> Millis {
        self.spent
    }

    fn timed<T>(&mut self, run: impl FnOnce(&mut Request<'_>) -> T) -> T {
        let started = self.clock.now();
        let mut request = Request {
            wire: &mut *self.wire,
            clock: self.clock,
            started,
        };
        let out = run(&mut request);
        self.wire.close();
        self.spent = self
            .spent
            .saturating_add(self.clock.now().saturating_since(started));
        out
    }
}

impl ReleaseSource for Releases<'_> {
    fn list(&mut self) -> Result<Vec<Release>, LookFailure> {
        let url = self.list.clone();
        let headers = [("Accept", ACCEPT_LIST), ("User-Agent", USER_AGENT)];
        self.timed(|request| {
            let head = request.head(&url, &headers).map_err(|e| match e {
                Failed::Net => LookFailure::NoAnswer,
                Failed::Redirect => LookFailure::BadAnswer,
            })?;
            match head.status {
                200 => {}
                // A busy or rate-limiting host answers later (GitHub says 403 or 429 when the allowance is spent).
                403 | 429 | 500..=599 => return Err(LookFailure::NoAnswer),
                _ => return Err(LookFailure::BadAnswer),
            }
            let mut reader = ListReader::new();
            let mut broken = false;
            request
                .body(&mut |piece| {
                    broken = reader.feed(piece).is_err();
                    !broken
                })
                .map_err(|_| LookFailure::NoAnswer)?;
            if broken {
                return Err(LookFailure::BadAnswer);
            }
            reader.finish().map_err(|_| LookFailure::BadAnswer)
        })
    }

    fn manifest(&mut self, release: &Release) -> Result<Option<Manifest>, Unreachable> {
        // The list and the first manifest always run (a look that failed its own budget would never offer anything); more candidates wait for it.
        if self.manifests > 0 && self.spent >= P_UPD_LOOK {
            return Err(Unreachable);
        }
        self.manifests += 1;
        let url = release.manifest.url.clone();
        let headers = [("User-Agent", USER_AGENT)];
        self.timed(|request| {
            let head = request.head(&url, &headers).map_err(|e| match e {
                Failed::Net => Some(Unreachable),
                Failed::Redirect => None,
            });
            let head = match head {
                Ok(head) => head,
                Err(Some(unreachable)) => return Err(unreachable),
                Err(None) => return Ok(None),
            };
            match head.status {
                200 => {}
                // An answer that says "later" is no judgement of this release: the look stops instead of offering an older one.
                403 | 429 | 500..=599 => return Err(Unreachable),
                _ => return Ok(None),
            }
            if head.length.is_some_and(|len| len > MAX_MANIFEST_BYTES) {
                return Ok(None);
            }
            let mut reader = ManifestReader::new();
            let mut seen: u64 = 0;
            let mut broken = false;
            let ended = request
                .body(&mut |piece| {
                    seen += piece.len() as u64;
                    broken = seen > MAX_MANIFEST_BYTES || reader.feed(piece).is_err();
                    !broken
                })
                .map_err(|_| Unreachable)?;
            if broken || !ended {
                return Ok(None);
            }
            Ok(reader.finish().ok())
        })
    }
}

/// The image of one release over a wire: `size` is the manifest's `ota.size`, which `Manifest::fit` has matched to GitHub's asset.
pub struct Image<'a> {
    wire: &'a mut dyn Wire,
    clock: &'a dyn Clock,
    url: &'a str,
    size: u64,
}

impl<'a> Image<'a> {
    pub fn new(wire: &'a mut dyn Wire, clock: &'a dyn Clock, url: &'a str, size: u64) -> Image<'a> {
        Image {
            wire,
            clock,
            url,
            size,
        }
    }

    fn ask(&mut self, from: u64) -> Result<Head, FetchError> {
        let range = format!("bytes={from}-");
        let mut headers = vec![("User-Agent", USER_AGENT)];
        if from > 0 {
            headers.push(("Range", &range));
        }
        let mut request = Request {
            wire: &mut *self.wire,
            clock: self.clock,
            started: self.clock.now(),
        };
        request.head(self.url, &headers).map_err(|e| match e {
            Failed::Net => FetchError::Unreachable,
            Failed::Redirect => FetchError::Refused,
        })
    }

    /// Whether the head of a `206` is the part asked for: it starts at `from`, runs to the end of the file of the manifest's size, and
    /// the announced length (if any) is that span.
    fn partial_is(&self, head: &Head, from: u64) -> bool {
        let Some((first, last, total)) =
            head.content_range.as_deref().and_then(parse_content_range)
        else {
            return false;
        };
        first == from
            && total == self.size
            && last + 1 == total
            && head.length.is_none_or(|len| len == total - first)
    }
}

impl Fetch for Image<'_> {
    fn open(&mut self, from: u64) -> Result<Reply, FetchError> {
        let head = self.ask(from)?;
        let outcome = match head.status {
            200 if head.length.is_none_or(|len| len == self.size) => Ok(if from == 0 {
                Reply::Resumed
            } else {
                Reply::Whole
            }),
            206 if self.partial_is(&head, from) => Ok(Reply::Resumed),
            // The part is longer than the file: nothing of it can be kept, ask for the whole.
            416 if from > 0 => {
                self.wire.close();
                return self.open(0).map(|_| Reply::Whole);
            }
            _ => Err(FetchError::Refused),
        };
        if outcome.is_err() {
            self.wire.close();
        }
        outcome
    }

    fn read(&mut self, buf: &mut [u8]) -> Result<usize, FetchError> {
        self.wire
            .read(buf, P_UPD_TIMEOUT)
            .map_err(|_| FetchError::Cut)
    }

    fn close(&mut self) {
        self.wire.close();
    }
}
