// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! **Export everything** as a sized body: a ustar archive of `DATA.JSON` and then `NOTA/R…WAV` for
//! every memo in id order, with a `Content-Length` worked out before the first byte.
//!
//! The length needs `DATA.JSON`'s size, and only the escaped transcripts tell it, so [`open`] makes a
//! **first pass** that reads the memos exactly as the stream will and adds up `MemoPart::total_len`
//! (the card's `.TXT` files are read twice, the WAVs never for the size: their sizes come from the
//! list). The source is then sent back to the first memo and the archive streams the file from the
//! same front, which was made once. A memo that changed between the two passes cannot be written
//! at a length the head did not promise: a file that came out **shorter** is padded with spaces
//! (trailing white space is valid JSON), a longer one ends the stream with an error, as does a
//! recording that is gone or has another size than the list said. Nothing is ever cut or padded
//! silently inside a recording.
//!
//! `GET /data/export.tar`: `archive::open` does the size pass `json_len` with
//! `ExportSource::{restart, recordings, recording}`, then a `Body::Sized` ustar of `DATA.JSON` and
//! `NOTA/R….WAV`; a shorter `DATA.JSON` is padded with spaces, a longer one or a changed recording
//! ends the stream; `backend::{archive_size, ArchiveSize}` is the page's estimate, the second card
//! of `/data`.

use std::io;

use nota_core::data::export::{tail, MemoPart};
use nota_core::data::tar::{archive_len, header, padding, BLOCK};
use nota_core::recording::Meta;
use nota_core::time::UnixSecs;

use super::file::{File, BATCH};
use crate::backend::{ExportSource, RecordingBody, WebBackend};
use crate::http::{Body, Producer, ReadAt};

/// The name of the data file inside the archive.
const DATA_NAME: &str = "DATA.JSON";

/// The archive as a body; `None` when the device cannot export now (no agenda, no card, a read
/// that does not answer in time).
pub(super) fn open(backend: &dyn WebBackend, now: Option<UnixSecs>) -> Option<Body> {
    let export = backend.export()?;
    let mut source = export.source;
    let json_len = json_len(export.front.len(), &mut *source)?;
    let recordings: Vec<Meta> = source.recordings().to_vec();
    let len = archive_len(std::iter::once(json_len).chain(recordings.iter().map(Meta::size_bytes)));
    source.restart();
    let mtime = now.map_or(0, |at| u64::try_from(at.get()).unwrap_or(0));
    let archive =
        Archive::new(File::new(export.front, source), json_len, mtime, recordings).ok()?;
    Some(Body::Sized {
        len,
        source: Box::new(archive),
    })
}

/// The size of `DATA.JSON`: the front, every memo's part as the stream will write it and the tail.
fn json_len(front: usize, source: &mut dyn ExportSource) -> Option<u64> {
    let mut total = front as u64;
    let mut first = true;
    loop {
        let batch = source.memos(BATCH)?;
        if batch.is_empty() {
            break;
        }
        for memo in batch {
            let part = MemoPart::new(memo.record, memo.transcript, first).ok()?;
            first = false;
            total += part.total_len();
        }
    }
    let usage = source.usage()?;
    Some(total + tail(&usage).ok()?.len() as u64)
}

/// Where the archive is.
enum Stage {
    /// The header block (`Archive::block`) on its way out, `at` bytes of it gone.
    Header {
        at: usize,
    },
    /// `DATA.JSON` through its producer.
    Json,
    /// One recording's bytes.
    Wav {
        reader: RecordingBody,
        offset: u64,
        size: u64,
    },
    /// `left` bytes of `byte`, then `zeros` zero bytes.
    Fill {
        byte: u8,
        left: u64,
        zeros: usize,
    },
    Done,
}

struct Archive {
    stage: Stage,
    /// The header of the entry being started.
    block: [u8; BLOCK],
    /// `DATA.JSON` until it has been written; then the source goes on to the recordings.
    file: Option<File>,
    source: Option<Box<dyn ExportSource>>,
    json_len: u64,
    json_sent: u64,
    recordings: Vec<Meta>,
    /// 0 is `DATA.JSON`, `n` is `recordings[n - 1]`.
    entry: usize,
}

impl Archive {
    fn new(file: File, json_len: u64, mtime: u64, recordings: Vec<Meta>) -> io::Result<Archive> {
        let block = header(DATA_NAME, json_len, mtime).map_err(refused)?;
        Ok(Archive {
            stage: Stage::Header { at: 0 },
            block,
            file: Some(file),
            source: None,
            json_len,
            json_sent: 0,
            recordings,
            entry: 0,
        })
    }

    /// The stage after a header: `DATA.JSON` or a recording's bytes.
    fn after_header(&mut self) -> io::Result<Stage> {
        if self.entry == 0 {
            return Ok(Stage::Json);
        }
        let meta = self.recordings[self.entry - 1];
        let source = self.source.as_mut().ok_or_else(gone)?;
        let reader = source.recording(meta.id()).map_err(|_| gone())?;
        if reader.size() != meta.size_bytes() {
            return Err(gone());
        }
        Ok(Stage::Wav {
            reader,
            offset: 0,
            size: meta.size_bytes(),
        })
    }

    /// The stage of the next entry after the one that just ended, or the two closing blocks.
    fn next_entry(&mut self) -> io::Result<Stage> {
        self.entry += 1;
        let Some(meta) = self.recordings.get(self.entry - 1) else {
            return Ok(Stage::Fill {
                byte: 0,
                left: 2 * BLOCK as u64,
                zeros: 0,
            });
        };
        let name = format!(nota_core::card_path!("{}"), meta.id().file_name());
        let mtime = meta
            .recorded_at()
            .map_or(0, |at| u64::try_from(at.get()).unwrap_or(0));
        self.block = header(&name, meta.size_bytes(), mtime).map_err(refused)?;
        Ok(Stage::Header { at: 0 })
    }

    /// `DATA.JSON` ended: spaces up to the promised size, then the block's zeros.
    fn json_ended(&mut self) -> io::Result<Stage> {
        if self.json_sent > self.json_len {
            return Err(changed());
        }
        let source = self.file.take().map(File::into_source);
        self.source = source;
        Ok(Stage::Fill {
            byte: b' ',
            left: self.json_len - self.json_sent,
            zeros: padding(self.json_len),
        })
    }
}

fn refused(_: nota_core::data::tar::Refused) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "the archive refused a name or a size",
    )
}

fn gone() -> io::Error {
    io::Error::other("a recording is gone or changed since the list was read")
}

fn changed() -> io::Error {
    io::Error::other("the data file grew while the archive was being sent")
}

impl Producer for Archive {
    fn fill(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut n = 0;
        while n < buf.len() {
            let out = &mut buf[n..];
            match &mut self.stage {
                Stage::Header { at } => {
                    let take = (BLOCK - *at).min(out.len());
                    out[..take].copy_from_slice(&self.block[*at..*at + take]);
                    *at += take;
                    n += take;
                    if *at == BLOCK {
                        self.stage = self.after_header()?;
                    }
                }
                Stage::Json => {
                    let file = self.file.as_mut().ok_or_else(gone)?;
                    let got = file.fill(out)?;
                    self.json_sent += got as u64;
                    if self.json_sent > self.json_len {
                        return Err(changed());
                    }
                    n += got;
                    if got == 0 {
                        self.stage = self.json_ended()?;
                    }
                }
                Stage::Wav {
                    reader,
                    offset,
                    size,
                } => {
                    let want = usize::try_from(*size - *offset)
                        .unwrap_or(usize::MAX)
                        .min(out.len());
                    let got = if want == 0 {
                        0
                    } else {
                        match reader.read_at(*offset, &mut out[..want])? {
                            0 => return Err(gone()),
                            got => got.min(want),
                        }
                    };
                    *offset += got as u64;
                    n += got;
                    if *offset == *size {
                        let zeros = padding(*size);
                        self.stage = Stage::Fill {
                            byte: 0,
                            left: 0,
                            zeros,
                        };
                    }
                }
                Stage::Fill { byte, left, zeros } => {
                    let take = usize::try_from(*left).unwrap_or(usize::MAX).min(out.len());
                    out[..take].fill(*byte);
                    *left -= take as u64;
                    n += take;
                    if *left == 0 {
                        if *zeros > 0 {
                            *byte = 0;
                            *left = *zeros as u64;
                            *zeros = 0;
                        } else {
                            self.stage = if self.entry > self.recordings.len() {
                                Stage::Done
                            } else {
                                self.next_entry()?
                            };
                        }
                    }
                }
                Stage::Done => break,
            }
        }
        Ok(n)
    }
}

#[cfg(test)]
mod tests;
