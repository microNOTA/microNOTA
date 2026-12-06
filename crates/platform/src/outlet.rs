// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The outlet's requests: a delivery or a pull to the user's n8n over [`https::Client`].
//!
//! `https://` only, no redirects, the image's certificate bundle (the `fake-service` build adds
//! the LAN fake's test CA, never less), `K_TX_STALL` per wait and `P_OUT_TIMEOUT` for the whole
//! request, the five headers of [`nota_core::outlet::http::headers`], the store's body as one
//! piece list, and the answer kept up to `K_OUT_ANSWER_MAX`. A network failure is not an HTTP
//! answer: it is classified as a [`Transport`], a certificate that does not verify apart from a
//! TLS error and a clock that is wrong. The URL and the token reach the client and nothing else;
//! the only line logged is [`LogLine`] (numbers and class words).
//!
//! An audio request is the same call with a `multipart/form-data` body that
//! streams the recording's file from the card in pieces (`nota_core::outlet::audio`): the file is
//! never in memory, the deadline is `P_OUT_TIMEOUT` plus the size over `K_OUT_AUDIO_RATE`, and its
//! answer is classified by its status alone.
//!
//! The client belongs to the `tx` thread and holds the one TLS connection of the outlet's phase;
//! the thread closes it before the transcription's service opens its own.
//!
//! `Outlet::send(&Target, Sent, &Body, events, &stop) -> Option<Reply>` runs over its own `https::Client`
//! (`Trust::Bundle`, answer cap `K_OUT_ANSWER_MAX`); `transport(Kind) -> Transport`;
//! `https::Kind::CertVerify`, `Client::set_answer_cap` and `radio::has_run` serve it.
//! Audio: `Outlet::send_audio(&Target, &AudioRequest, size, &mut dyn PartSource, &stop)`
//! is the same exchange (`exchange`, `Replay`) over the multipart body, deadline `P_OUT_TIMEOUT` plus size ÷
//! `K_OUT_AUDIO_RATE`, answer classified by `classify_audio`; a repeat on a fresh connection only before a
//! byte of the file went out.

use esp_idf_svc::sys::EspError;
use nota_core::outlet::answer::{
    classify, classify_audio, classify_failure, Answer, Headers, LogLine, Problem, Transport,
};
use nota_core::outlet::audio::{deadline_after, AudioBody, AudioStream};
use nota_core::outlet::http::{headers, Req, JSON};
use nota_core::outlet::phase::{AudioRequest, Body, Reply, Sent};
use nota_core::params::{K_OUT_ANSWER_MAX, P_OUT_TIMEOUT};
use nota_core::transcribe::request::{Boundary, PartSource, SourceFailed as PartFailed};
use nota_core::{Clock, Millis};

use crate::clock::UptimeClock;
use crate::https::{BodySource, Client, Control, Error, Kind, SourceFailed, Trust};
use crate::openai::{emit, is_stale, wanted, Pieces};
use crate::sysinfo;

/// Where a request goes: the user's URL and token, both secrets, read when the request starts.
pub struct Target<'a> {
    pub url: &'a str,
    pub token: &'a str,
}

/// The longest line [`LogLine`] can make is about 90 characters; a longer or non-ASCII one holds
/// something it should not.
const LINE_MAX: usize = 120;

pub struct Outlet {
    client: Client,
}

impl Outlet {
    pub fn new(trust: Trust) -> Result<Outlet, EspError> {
        let mut client = Client::new(trust)?;
        client.set_answer_cap(K_OUT_ANSWER_MAX.get());
        Ok(Outlet { client })
    }

    /// Drops the connection (and with it the TLS session).
    pub fn close(&mut self) {
        self.client.close();
    }

    /// Sends `body` (`events` entries) and classifies what came back. `None`: `stopped` said so
    /// and the upload ended at its next piece; the request is neither delivered nor failed. A
    /// request that fails on a kept connection before its whole body was written is repeated
    /// once on a fresh one (the server cannot have acted on half a request).
    pub fn send(
        &mut self,
        to: &Target<'_>,
        sent: Sent,
        body: &Body,
        events: u32,
        stopped: &dyn Fn() -> bool,
    ) -> Option<Reply> {
        let mut source = Plain(Pieces {
            body: body.as_bytes(),
            at: 0,
        });
        let wire = Wire {
            content_type: JSON,
            length: body.len() as u64,
            timeout: P_OUT_TIMEOUT,
            repeat_below: body.len() as u64,
        };
        self.exchange(to, sent, &wire, events, &mut source, stopped)
    }

    /// Sends the audio request of `request`: the `meta` part and the recording read from `file`
    /// (`size` bytes, the whole file as it lies on the card) as `multipart/form-data`. Returns as
    /// [`Outlet::send`] does; a repeat on a fresh connection rewinds `file`.
    pub fn send_audio(
        &mut self,
        to: &Target<'_>,
        request: &AudioRequest,
        size: u64,
        file: &mut dyn PartSource,
        stopped: &dyn Fn() -> bool,
    ) -> Option<Reply> {
        let boundary = Boundary::from_random(sysinfo::random_u64());
        let body = AudioBody::new(
            &boundary,
            request.meta.as_bytes(),
            &request.id.file_name(),
            size,
        );
        let content_type = body.content_type().to_owned();
        let wire = Wire {
            content_type: &content_type,
            length: body.content_length(),
            timeout: deadline_after(size),
            repeat_below: body.head_len() + 1,
        };
        let mut source = Audio {
            stream: AudioStream::new(body),
            file,
        };
        self.exchange(to, Sent::Audio(request.id), &wire, 0, &mut source, stopped)
    }

    fn exchange(
        &mut self,
        to: &Target<'_>,
        sent: Sent,
        wire: &Wire<'_>,
        events: u32,
        source: &mut dyn Replay,
        stopped: &dyn Fn() -> bool,
    ) -> Option<Reply> {
        let began = UptimeClock.now();
        let deadline = began.saturating_add(wire.timeout);
        let set = headers(
            Req::of(sent),
            to.token,
            wire.content_type,
            env!("CARGO_PKG_VERSION"),
        );
        let pairs = set.each_ref().map(|(name, value)| (*name, value.as_str()));
        let length = wire.length;
        let mut kept = self.client.is_kept();
        let result = loop {
            let mut written = 0;
            let result = self.client.post_stream(
                to.url,
                &pairs,
                length,
                source.as_source(),
                deadline,
                &mut |done, _| {
                    written = done;
                    if stopped() {
                        Control::Cancel
                    } else {
                        Control::Continue
                    }
                },
            );
            match &result {
                Err(Error::Transient(kind))
                    if kept && is_stale(*kind) && written < wire.repeat_below =>
                {
                    kept = false;
                    if source.restart().is_err() {
                        break Err(Error::Source);
                    }
                }
                _ => break result,
            }
        };
        let took = UptimeClock.now().saturating_since(began);
        let (answer, status) = match result {
            Err(Error::Cancelled) => return None,
            Ok(response) => {
                let headers = Headers {
                    retry_after: response.retry_after,
                    truncated: response.truncated,
                };
                let answer = match sent {
                    Sent::Audio(_) => classify_audio(response.status, &headers),
                    Sent::Delivery | Sent::Pull | Sent::Test => {
                        classify(response.status, &headers, &response.body)
                    }
                };
                (answer, Some(response.status))
            }
            Err(Error::Transient(kind)) => (classify_failure(transport(kind)), None),
            // the settings refuse a URL that is not https; the URL is not the receiver
            Err(Error::Url) => (Answer::Problem(Problem::NotFound), None),
            Err(Error::Source) => (classify_failure(Transport::Lost), None),
        };
        log_line(&line(sent, events, length, status, &answer, took));
        Some(Reply {
            sent,
            answer,
            status,
        })
    }
}

/// What a request puts on the wire besides its body.
struct Wire<'a> {
    content_type: &'a str,
    length: u64,
    /// The whole request's time.
    timeout: Millis,
    /// A request that failed on a kept connection is repeated on a fresh one only while fewer
    /// bytes than this went out: all of a JSON body, but not a byte of an audio file.
    repeat_below: u64,
}

/// A body the client takes in pieces and that can start over for a repeat.
trait Replay {
    fn as_source(&mut self) -> &mut dyn BodySource;
    fn restart(&mut self) -> Result<(), SourceFailed>;
}

struct Plain<'b>(Pieces<'b>);

impl Replay for Plain<'_> {
    fn as_source(&mut self) -> &mut dyn BodySource {
        &mut self.0
    }

    fn restart(&mut self) -> Result<(), SourceFailed> {
        self.0.at = 0;
        Ok(())
    }
}

/// The audio request's body: the framing around the file, which is read from the card.
struct Audio<'f> {
    stream: AudioStream,
    file: &'f mut dyn PartSource,
}

impl BodySource for Audio<'_> {
    fn next_piece(&mut self) -> Result<Option<&[u8]>, SourceFailed> {
        self.stream
            .next(&mut *self.file)
            .map_err(|PartFailed| SourceFailed)
    }
}

impl Replay for Audio<'_> {
    fn as_source(&mut self) -> &mut dyn BodySource {
        self
    }

    fn restart(&mut self) -> Result<(), SourceFailed> {
        self.stream
            .restart(&mut *self.file)
            .map_err(|PartFailed| SourceFailed)
    }
}

/// How a network failure reads to the outlet a certificate that does not
/// verify is a problem of the setup, a clock that is wrong heals at the next clock sync.
pub fn transport(kind: Kind) -> Transport {
    match kind {
        Kind::Dns => Transport::Dns,
        Kind::Connect => Transport::Connect,
        Kind::Tls => Transport::Tls {
            verify_failed: false,
        },
        Kind::CertVerify => Transport::Tls {
            verify_failed: true,
        },
        Kind::CertTime => Transport::CertTime,
        Kind::Timeout => Transport::Timeout,
        Kind::Lost => Transport::Lost,
        Kind::NoMemory => Transport::NoMemory,
    }
}

fn line(
    sent: Sent,
    events: u32,
    bytes: u64,
    status: Option<u16>,
    answer: &Answer,
    took: Millis,
) -> LogLine {
    let status = status.unwrap_or(0);
    let class = answer.class();
    match sent {
        Sent::Delivery => LogLine::Deliver {
            events,
            bytes,
            status,
            class,
            took,
        },
        Sent::Pull => LogLine::Pull {
            commands: answer.commands().map_or(0, |batch| {
                u32::try_from(batch.items.len()).unwrap_or(u32::MAX)
            }),
        },
        Sent::Test => LogLine::Test { status, class },
        Sent::Audio(memo) => LogLine::Audio {
            memo,
            bytes,
            status,
            class,
            took,
        },
    }
}

fn log_line(line: &LogLine) {
    if !wanted() {
        return;
    }
    let text = line.to_string();
    debug_assert!(text.is_ascii() && text.len() <= LINE_MAX);
    emit(&text);
}
