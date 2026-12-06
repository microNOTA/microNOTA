// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The data file as a chunked body: the front, the memos one
//! after the other (a few records asked at a time, each transcript escaped as the buffer has
//! room), the tail with the usage. It owns its source, so it can be asked for the next piece
//! long after the route returned.

use std::collections::VecDeque;
use std::io;

use nota_core::data::export::{tail, MemoPart};

use crate::backend::{Export, ExportMemo, ExportSource, WebBackend};
use crate::http::{Body, Producer};

/// Memos asked of the device in one round.
pub(super) const BATCH: usize = 8;

pub(super) fn open(backend: &dyn WebBackend) -> Option<Body> {
    let Export { front, source } = backend.export()?;
    Some(Body::Chunked(Box::new(File::new(front, source))))
}

enum Stage {
    Front,
    Memos,
    Tail,
    Done,
}

pub(super) struct File {
    stage: Stage,
    /// The piece being sent: the front, then the tail.
    piece: Vec<u8>,
    sent: usize,
    source: Box<dyn ExportSource>,
    asked: VecDeque<ExportMemo>,
    memo: Option<MemoPart>,
    first: bool,
}

impl File {
    pub(super) fn new(front: Vec<u8>, source: Box<dyn ExportSource>) -> File {
        File {
            stage: Stage::Front,
            piece: front,
            sent: 0,
            source,
            asked: VecDeque::new(),
            memo: None,
            first: true,
        }
    }

    /// The source, to go on with the recordings after the file.
    pub(super) fn into_source(self) -> Box<dyn ExportSource> {
        self.source
    }

    /// Copies what of the piece is left into `buf`.
    fn copy(&mut self, buf: &mut [u8]) -> usize {
        let take = (self.piece.len() - self.sent).min(buf.len());
        buf[..take].copy_from_slice(&self.piece[self.sent..self.sent + take]);
        self.sent += take;
        take
    }

    fn piece_done(&self) -> bool {
        self.sent == self.piece.len()
    }

    /// The next memo's part, asking the device for more memos when none is waiting; the tail
    /// when there are no more.
    fn next_memo(&mut self) -> io::Result<()> {
        if let Some(next) = self.asked.pop_front() {
            self.memo = Some(MemoPart::new(next.record, next.transcript, self.first)?);
            self.first = false;
            return Ok(());
        }
        let batch = self.source.memos(BATCH).ok_or_else(failed)?;
        if batch.is_empty() {
            let usage = self.source.usage().ok_or_else(failed)?;
            self.piece = tail(&usage)?;
            self.sent = 0;
            self.stage = Stage::Tail;
        } else {
            self.asked.extend(batch);
        }
        Ok(())
    }
}

fn failed() -> io::Error {
    io::Error::other("the device could not read what the data file needs")
}

impl Producer for File {
    fn fill(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut n = 0;
        while n < buf.len() {
            match self.stage {
                Stage::Front | Stage::Tail => {
                    n += self.copy(&mut buf[n..]);
                    if self.piece_done() {
                        self.piece = Vec::new();
                        self.sent = 0;
                        self.stage = if matches!(self.stage, Stage::Front) {
                            Stage::Memos
                        } else {
                            Stage::Done
                        };
                    }
                }
                Stage::Memos => match &mut self.memo {
                    Some(part) => match part.fill(&mut buf[n..]) {
                        0 => self.memo = None,
                        got => n += got,
                    },
                    None => self.next_memo()?,
                },
                Stage::Done => break,
            }
        }
        Ok(n)
    }
}
