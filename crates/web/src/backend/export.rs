// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the data file reads of the device: an [`Export`] is the file's front, made in one read of
//! the agenda, and a [`ExportSource`]
//! that hands out the memos a few at a time, each with its transcript, and then the usage. The
//! source owns what it needs (a clone of the device's shared state): the body is written after the
//! route returned, on the worker, a piece at a time.
//!
//! The words are the user's; nothing here logs them.
//!
//! `WebBackend::{export, export_front, export_records, export_usage}`; `Export` and `ExportSource`
//! are an owned handle, `Export::open(&self)` for a `Clone` backend.

use nota_core::outlet::wire::MemoRecord;
use nota_core::recording::{Meta, RecordingId};
use nota_core::transcribe::state::MemoState;
use nota_core::usage::Months;

use super::{OpenError, RecordingBody, WebBackend};

/// The recordings asked of the list in one round.
const LIST_PAGE: usize = 500;

/// One memo of the file: its record and its transcript's words, which the writer escapes in
/// pieces.
pub struct ExportMemo {
    pub record: MemoRecord,
    pub transcript: Option<String>,
}

impl std::fmt::Debug for ExportMemo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ExportMemo")
    }
}

/// The rest of the file after its front. `None` from either method is a failure of the device (no
/// card, no answer in time): the download ends without its final chunk, never as a short file that
/// looks whole.
pub trait ExportSource: Send {
    /// The next memos in recording order, at most `max`; empty at the end of the list.
    fn memos(&mut self, max: usize) -> Option<Vec<ExportMemo>>;
    /// What the device has used, asked after the last memo.
    fn usage(&mut self) -> Option<Months>;
    /// Goes back to the first memo of the same list: **Export everything** reads the memos
    /// twice, once to measure `DATA.JSON` and once to send it.
    fn restart(&mut self);
    /// The recordings of the list as it was read, oldest first: the archive's WAV files.
    fn recordings(&self) -> &[Meta];
    /// Opens one recording of the list for the archive.
    fn recording(&mut self, id: RecordingId) -> Result<RecordingBody, OpenError>;
}

/// A data file ready to be written.
pub struct Export {
    /// Everything up to the first memo (`export::front`).
    pub front: Vec<u8>,
    pub source: Box<dyn ExportSource>,
}

impl Export {
    /// Opens the export of a device: the front from one read of the agenda, then the list of the
    /// recordings as it is now. `None` when the agenda is not in memory, the card is not there or
    /// the device does not answer.
    pub fn open<B: WebBackend + Clone + 'static>(backend: &B) -> Option<Export> {
        let front = backend.export_front()?;
        let metas = memos_of(backend)?;
        Some(Export {
            front,
            source: Box::new(Collector {
                backend: backend.clone(),
                metas,
                next: 0,
            }),
        })
    }
}

/// Every memo of the list (answer recordings are none), oldest first.
pub(super) fn memos_of(backend: &dyn WebBackend) -> Option<Vec<Meta>> {
    let mut all: Vec<Meta> = Vec::new();
    loop {
        let page = backend.list(all.len(), LIST_PAGE).ok()?;
        let got = page.rows.len();
        all.extend(page.rows);
        if got == 0 || all.len() >= page.total {
            break;
        }
    }
    nota_core::sorted::by_key(&mut all, |meta| meta.id());
    all.dedup_by_key(|meta| meta.id());
    Some(all)
}

struct Collector<B> {
    backend: B,
    metas: Vec<Meta>,
    next: usize,
}

impl<B: WebBackend> ExportSource for Collector<B> {
    fn memos(&mut self, max: usize) -> Option<Vec<ExportMemo>> {
        let mut asked: Vec<(Meta, MemoState)> = Vec::new();
        let mut texts: Vec<Option<String>> = Vec::new();
        while asked.len() < max {
            let Some(&meta) = self.metas.get(self.next) else {
                break;
            };
            self.next += 1;
            match self.backend.transcript(meta.id()) {
                Ok(tx) => {
                    asked.push((meta, tx.state));
                    texts.push(tx.transcript.map(|t| t.text));
                }
                // deleted since the list was read: it is not a memo of the file
                Err(OpenError::NotFound) => {}
                Err(_) => return None,
            }
        }
        if asked.is_empty() {
            return Some(Vec::new());
        }
        let records = self.backend.export_records(&asked)?;
        if records.len() != asked.len() {
            return None;
        }
        Some(
            records
                .into_iter()
                .zip(texts)
                .map(|(record, transcript)| ExportMemo { record, transcript })
                .collect(),
        )
    }

    fn usage(&mut self) -> Option<Months> {
        self.backend.export_usage()
    }

    fn restart(&mut self) {
        self.next = 0;
    }

    fn recordings(&self) -> &[Meta] {
        &self.metas
    }

    fn recording(&mut self, id: RecordingId) -> Result<RecordingBody, OpenError> {
        self.backend.open(id)
    }
}

/// What **Export everything** weighs before anything is read: the recordings' sizes from the list
/// and an allowance for `DATA.JSON`, whose size only the first pass of the download knows. The
/// `Content-Length` of the download itself is exact.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArchiveSize {
    pub memos: usize,
    pub bytes: u64,
}

/// `DATA.JSON` besides the agenda: a memo's record, its result and a transcript of a few minutes.
const JSON_PER_MEMO: u64 = 3 * 1024;
/// A header and half a block of padding, on average; the two closing blocks.
const TAR_PER_FILE: u64 = 768;
const TAR_END: u64 = 1024;
/// The settings, the usage and a small agenda.
const JSON_BASE: u64 = 64 * 1024;

/// The weight of the archive from the list; `None` when the list cannot be read now.
pub fn archive_size(backend: &dyn WebBackend) -> Option<ArchiveSize> {
    let metas = memos_of(backend)?;
    let recordings: u64 = metas.iter().map(Meta::size_bytes).sum();
    let files = metas.len() as u64;
    let bytes = recordings + JSON_BASE + (JSON_PER_MEMO + TAR_PER_FILE) * files + TAR_END;
    Some(ArchiveSize {
        memos: metas.len(),
        bytes,
    })
}
