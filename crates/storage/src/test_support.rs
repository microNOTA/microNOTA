// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Helpers of the storage tests: a temp-dir card and files of known content.

use std::fs;
use std::io::{self, Write};
use std::path::PathBuf;

use nota_core::wav::encode_header;
use nota_core::RecordingId;

use crate::library::{recording_path, RECORDINGS_DIR};
use crate::vfs::{StdVfs, Vfs};

/// A card in a temp directory, removed on drop.
pub struct TempCard {
    dir: PathBuf,
}

impl TempCard {
    pub fn new(test: &str) -> io::Result<TempCard> {
        let dir = std::env::temp_dir().join(format!("nota-lib-{test}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("card"))?;
        Ok(TempCard { dir })
    }

    pub fn vfs(&self) -> StdVfs {
        StdVfs::new(self.dir.join("card"))
    }

    /// The real path of a card path, for checks that look behind the `Vfs`.
    pub fn path(&self, card_path: &str) -> PathBuf {
        self.dir.join("card").join(card_path)
    }
}

impl Drop for TempCard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

pub fn id(n: u32) -> RecordingId {
    RecordingId::new(n).unwrap_or_else(|| unreachable!("test number in range"))
}

/// Creates the recordings folder if it is missing.
pub fn ensure_dir(vfs: &mut StdVfs) -> io::Result<()> {
    match vfs.create_dir(RECORDINGS_DIR) {
        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => Err(e),
        _ => Ok(()),
    }
}

/// A file of `len` bytes (a counter pattern) under the recordings folder, no header.
pub fn write_plain(vfs: &mut StdVfs, name: &str, len: usize) -> io::Result<()> {
    ensure_dir(vfs)?;
    let mut f = vfs.create_new(&format!("{RECORDINGS_DIR}/{name}"))?;
    f.write_all(&(0..len).map(|i| i as u8).collect::<Vec<_>>())
}

/// A recording of `pcm_bytes` bytes of audio with a header that says `header_len` (a counter
/// pattern as audio).
pub fn write_recording(
    vfs: &mut StdVfs,
    n: u32,
    pcm_bytes: usize,
    header_len: u32,
) -> io::Result<()> {
    ensure_dir(vfs)?;
    let mut f = vfs.create_new(&recording_path(id(n)))?;
    f.write_all(&encode_header(header_len))?;
    f.write_all(&(0..pcm_bytes).map(|i| (i % 251) as u8).collect::<Vec<_>>())
}
