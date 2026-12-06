// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The audio request's body:
//! `multipart/form-data` with a `meta` part (the JSON `store` built) and an `audio` part, the
//! recording's file as it lies on the card. Pure: the file reaches it in pieces through
//! the transcription request's [`PartSource`], so the recording is never held in memory, and the
//! framing words are its [`Boundary`].
//!
//! [`AudioStream`] is the body in pieces of at most `K_TX_CHUNK` bytes, like the transcription request's
//! `BodyStream`, with the same restart for a repeat on a fresh connection. [`deadline_after`]
//! is the request's time: `P_OUT_TIMEOUT` plus the size over `K_OUT_AUDIO_RATE`.
//!
//! `AudioBody` and `AudioStream` are the audio request's `multipart/form-data`: the `meta` part, the file in
//! `PartSource` pieces, `restart`; `deadline_after(bytes)`.
//!
//! `built_audio(Some(AudioRequest))` turns into `TxCmd::Audio`; a failure or a hold asks again.

use crate::params::{K_OUT_AUDIO_RATE, K_TX_CHUNK, P_OUT_TIMEOUT};
use crate::time::Millis;
use crate::transcribe::request::{piece_of, Boundary, PartSource, SourceFailed};

/// How long the whole request may take for a file of `bytes`: `P_OUT_TIMEOUT` and the time the
/// file needs at `K_OUT_AUDIO_RATE`. Stalls still end a request at `K_TX_STALL`.
pub fn deadline_after(bytes: u64) -> Millis {
    let rate = K_OUT_AUDIO_RATE.get().max(1);
    let secs = bytes.div_ceil(rate);
    P_OUT_TIMEOUT.saturating_add(Millis::from_secs(secs))
}

/// The fixed parts of the body around the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioBody {
    head: Vec<u8>,
    tail: Vec<u8>,
    audio_len: u64,
    content_type: String,
}

impl AudioBody {
    /// `meta` is the JSON of the `meta` part, `file_name` the recording's (`R0000123.WAV`, cut to
    /// letters, digits, `.`, `_` and `-` so it cannot break the framing) and `audio_len` the
    /// file's size.
    pub fn new(boundary: &Boundary, meta: &[u8], file_name: &str, audio_len: u64) -> AudioBody {
        let b = boundary.as_str();
        let mut head = format!(
            "--{b}\r\nContent-Disposition: form-data; name=\"meta\"\r\n\
             Content-Type: application/json\r\n\r\n"
        )
        .into_bytes();
        head.extend_from_slice(meta);
        head.extend_from_slice(
            format!(
                "\r\n--{b}\r\nContent-Disposition: form-data; name=\"audio\"; filename=\"{}\"\r\n\
                 Content-Type: audio/wav\r\n\r\n",
                token(file_name)
            )
            .as_bytes(),
        );
        AudioBody {
            head,
            tail: format!("\r\n--{b}--\r\n").into_bytes(),
            audio_len,
            content_type: format!("multipart/form-data; boundary={b}"),
        }
    }

    /// The `Content-Type` header value.
    pub fn content_type(&self) -> &str {
        &self.content_type
    }

    /// The `Content-Length` header value.
    pub fn content_length(&self) -> u64 {
        self.head.len() as u64 + self.audio_len + self.tail.len() as u64
    }

    /// Bytes before the file: nothing of the recording has been sent while no more than this has.
    pub fn head_len(&self) -> u64 {
        self.head.len() as u64
    }

    pub fn head(&self) -> &[u8] {
        &self.head
    }

    pub fn tail(&self) -> &[u8] {
        &self.tail
    }

    pub fn audio_len(&self) -> u64 {
        self.audio_len
    }
}

fn token(text: &str) -> String {
    text.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Head,
    Audio,
    Tail,
    Done,
}

/// The body in pieces: head, the file, tail.
#[derive(Debug)]
pub struct AudioStream {
    body: AudioBody,
    phase: Phase,
    at: usize,
    touched: bool,
    sent: u64,
}

impl AudioStream {
    pub fn new(body: AudioBody) -> AudioStream {
        AudioStream {
            body,
            phase: Phase::Head,
            at: 0,
            touched: false,
            sent: 0,
        }
    }

    pub fn body(&self) -> &AudioBody {
        &self.body
    }

    /// The next piece of the body, `None` after the tail. Fails when `source` fails, hands over
    /// an empty or oversized piece, or does not deliver exactly the file's size.
    pub fn next<'a>(
        &'a mut self,
        source: &'a mut dyn PartSource,
    ) -> Result<Option<&'a [u8]>, SourceFailed> {
        if self.phase == Phase::Head {
            if let Some(piece) = piece_of(&self.body.head, &mut self.at) {
                return Ok(Some(piece));
            }
            self.phase = Phase::Audio;
            self.at = 0;
        }
        if self.phase == Phase::Audio {
            self.touched = true;
            match source.next_piece()? {
                Some(piece) => {
                    let size = piece.len() as u64;
                    let left = self.body.audio_len - self.sent;
                    if size == 0 || size > K_TX_CHUNK.get() || size > left {
                        return Err(SourceFailed);
                    }
                    self.sent += size;
                    return Ok(Some(piece));
                }
                None if self.sent != self.body.audio_len => return Err(SourceFailed),
                None => {
                    self.phase = Phase::Tail;
                    self.at = 0;
                }
            }
        }
        if self.phase == Phase::Tail {
            if let Some(piece) = piece_of(&self.body.tail, &mut self.at) {
                return Ok(Some(piece));
            }
            self.phase = Phase::Done;
        }
        Ok(None)
    }

    /// Whether the file has been read from since the start (or the last restart).
    pub fn touched(&self) -> bool {
        self.touched
    }

    /// Back to the first byte, for the repeat of a request on a fresh connection; the source is
    /// rewound when it has been read.
    pub fn restart(&mut self, source: &mut dyn PartSource) -> Result<(), SourceFailed> {
        if self.touched {
            source.rewind()?;
        }
        self.phase = Phase::Head;
        self.at = 0;
        self.sent = 0;
        self.touched = false;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
