// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![forbid(unsafe_code)]

//! FAT/WAV storage library: Vfs, Library, capture files.

pub mod agenda;
pub mod capture;
pub mod card;
pub mod conn;
pub mod fat;
pub mod fault;
pub mod fieldlog;
pub mod library;
pub mod memvfs;
pub mod outbox;
pub mod playback;
pub mod readers;
pub mod repair;
pub mod runlog;
pub mod stats;
pub mod telemetry;
#[cfg(test)]
pub(crate) mod test_support;
pub mod transcript;
pub mod updfiles;
pub mod vfs;
pub mod wipe;

pub use capture::{CaptureError, CaptureFile, DATA_LIMIT};
pub use card::{Card, CardError};
pub use fat::local_time_from_fat;
pub use fault::{FaultControl, FaultFile, FaultVfs};
pub use library::{recording_path, Fetched, Library, Page, Pick, RECORDINGS_DIR};
pub use memvfs::{CardSnapshot, MemFile, MemVfs, Persistence};
pub use playback::{PlaybackError, PlaybackReader};
pub use readers::{OpenError, ReadError, Reader, Readers};
pub use repair::{Repair, RepairReport};
pub use vfs::{DirEntry, DirItem, FileOps, FileStat, StdVfs, Vfs};
pub use wipe::{wipe_tree, wipe_tree_counted, WipeReport};
