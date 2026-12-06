// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The file a capture writes.
//!
//! A recording is created with `create_new` under the next free number, so an existing file is
//! never opened for writing, and its header (length 0) is synced before the first sample: from
//! the first instant the file is a valid, empty WAV. Audio is appended in blocks; at every
//! checkpoint the header is made valid for everything written so far and synced, so a power loss
//! leaves a playable file that lacks only the audio since the last checkpoint. `finish` writes
//! the final header, closes the file and stamps it with the time the capture started (a plain
//! close would stamp the end); a capture shorter than `P_MIN_KEEP` is removed.

use std::fmt;
use std::io::{self, SeekFrom};

use nota_core::params::min_keep_samples;
use nota_core::recording::{CaptureSink, FileLimitReached, WAV_HEADER_LEN};
use nota_core::wav::encode_header;
use nota_core::{RecordingId, UnixSecs};

use crate::library::{recording_path, Library, RECORDINGS_DIR};
use crate::vfs::{FileOps, Vfs};

/// Audio bytes after which a capture ends as if the card were full: FAT32 cannot hold more.
pub const DATA_LIMIT: u64 = 0xFFF0_0000;

/// How many numbers `create` tries when names are taken behind the library's back.
const MAX_CLASHES: u32 = 64;

#[derive(Debug)]
pub enum CaptureError {
    /// The last number is taken (`R9999999`) or every number tried was: the card counts as full.
    NumbersExhausted,
    Io(io::Error),
}

impl fmt::Display for CaptureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CaptureError::NumbersExhausted => f.write_str("no free recording number"),
            CaptureError::Io(e) => write!(f, "card error: {e}"),
        }
    }
}

impl std::error::Error for CaptureError {}

impl From<io::Error> for CaptureError {
    fn from(e: io::Error) -> Self {
        CaptureError::Io(e)
    }
}

/// What became of a capture file (`finish`).
#[derive(Debug)]
pub struct Finished {
    pub id: RecordingId,
    /// Whole samples written.
    pub samples: u64,
    /// The file is on the card (a capture below `P_MIN_KEEP` is removed). When an error stopped
    /// the removal this is `true`: the file is there, and the list ignores or repairs it.
    pub kept: bool,
    /// The first step that failed, if any. The audio that reached the card is kept anyway: the
    /// next scan and repair make the file playable.
    pub error: Option<io::Error>,
}

/// A recording being written.
#[derive(Debug)]
pub struct CaptureFile<F: FileOps> {
    file: F,
    id: RecordingId,
    path: String,
    started_at: Option<UnixSecs>,
    /// Audio bytes written, counted as they are accepted.
    data_len: u64,
    failed: bool,
}

impl<F: FileOps> CaptureFile<F> {
    /// Creates `NOTA/Rnnnnnnn.WAV` under the library's next number (and the folder, the first
    /// time) and syncs the empty header. A name that is already taken (the library's list is
    /// stale) bumps the number and tries again; nothing is ever overwritten.
    /// `started_at` is the UTC time to stamp the file with, `None` when the clock is not set.
    pub fn create<V: Vfs<File = F>>(
        library: &mut Library<V>,
        started_at: Option<UnixSecs>,
    ) -> Result<CaptureFile<F>, CaptureError> {
        let mut id = library.next_id().ok_or(CaptureError::NumbersExhausted)?;
        let vfs = library.vfs_mut();
        match vfs.create_dir(RECORDINGS_DIR) {
            Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e.into()),
            _ => {}
        }
        for _ in 0..MAX_CLASHES {
            let path = recording_path(id);
            match vfs.create_new(&path) {
                Ok(file) => return Self::start(vfs, file, id, path, started_at),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                    id = id.next().ok_or(CaptureError::NumbersExhausted)?;
                }
                Err(e) => return Err(e.into()),
            }
        }
        Err(CaptureError::NumbersExhausted)
    }

    fn start<V: Vfs<File = F>>(
        vfs: &mut V,
        file: F,
        id: RecordingId,
        path: String,
        started_at: Option<UnixSecs>,
    ) -> Result<CaptureFile<F>, CaptureError> {
        let mut capture = CaptureFile {
            file,
            id,
            path,
            started_at,
            data_len: 0,
            failed: false,
        };
        if let Err(e) = capture.write_header() {
            let _ = vfs.remove(&capture.path);
            return Err(e.into());
        }
        Ok(capture)
    }

    pub fn id(&self) -> RecordingId {
        self.id
    }

    pub fn started_at(&self) -> Option<UnixSecs> {
        self.started_at
    }

    /// Whole samples written so far.
    pub fn samples(&self) -> u64 {
        self.data_len / 2
    }

    /// Appends audio (whole 16-bit samples). Refuses to grow past [`DATA_LIMIT`] with
    /// [`FileLimitReached`], which the capture treats like a full card. After a failed write the file
    /// takes no more audio; `finish` still makes what reached it playable.
    pub fn append(&mut self, pcm: &[u8]) -> io::Result<()> {
        if self.failed {
            return Err(io::Error::other("capture file failed earlier"));
        }
        if pcm.len() % 2 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "audio must be whole 16-bit samples",
            ));
        }
        if self.data_len + pcm.len() as u64 > DATA_LIMIT {
            return Err(io::Error::other(FileLimitReached));
        }
        let mut rest = pcm;
        while !rest.is_empty() {
            match self.file.write(rest) {
                Ok(0) => {
                    self.failed = true;
                    return Err(io::Error::from(io::ErrorKind::WriteZero));
                }
                Ok(n) => {
                    self.data_len += n as u64;
                    rest = &rest[n..];
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => {
                    self.failed = true;
                    return Err(e);
                }
            }
        }
        Ok(())
    }

    /// Makes the header valid for the audio written so far and syncs: rewrites the 44 header
    /// bytes at the start, returns to the end, `sync` (FatFs also writes the size and the FAT).
    pub fn checkpoint(&mut self) -> io::Result<()> {
        self.write_header()
    }

    fn write_header(&mut self) -> io::Result<()> {
        let len = u32::try_from(self.data_len).unwrap_or(u32::MAX);
        self.file.seek(SeekFrom::Start(0))?;
        io::Write::write_all(&mut self.file, &encode_header(len))?;
        self.file
            .seek(SeekFrom::Start(WAV_HEADER_LEN + self.data_len))?;
        self.file.sync()
    }

    /// Ends the capture: final header and `sync`, close, then the start time is put on the file;
    /// a capture of fewer than `P_MIN_KEEP` samples is removed instead. Every step
    /// runs even if an earlier one failed, and the first failure is reported.
    pub fn finish<V: Vfs<File = F>>(self, vfs: &mut V) -> Finished {
        let mut capture = self;
        let mut error = capture.write_header().err();
        let CaptureFile {
            file,
            id,
            path,
            started_at,
            data_len,
            ..
        } = capture;
        drop(file);
        let samples = data_len / 2;
        let kept = if samples < min_keep_samples() {
            match vfs.remove(&path) {
                Ok(()) => false,
                Err(e) => {
                    error.get_or_insert(e);
                    true
                }
            }
        } else {
            if let Some(t) = started_at {
                if let Err(e) = vfs.set_modified(&path, t) {
                    error.get_or_insert(e);
                }
            }
            true
        };
        Finished {
            id,
            samples,
            kept,
            error,
        }
    }

    /// Throws the capture away: closes and removes the file (a capture that could not start).
    pub fn discard<V: Vfs<File = F>>(self, vfs: &mut V) -> io::Result<()> {
        let CaptureFile { file, path, .. } = self;
        drop(file);
        vfs.remove(&path)
    }
}

impl<F: FileOps> CaptureSink for CaptureFile<F> {
    fn append(&mut self, pcm: &[u8]) -> io::Result<()> {
        CaptureFile::append(self, pcm)
    }

    fn checkpoint(&mut self) -> io::Result<()> {
        CaptureFile::checkpoint(self)
    }

    fn written(&self) -> u64 {
        self.data_len
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memvfs::{MemVfs, Persistence};
    use nota_core::wav::{parse_header, repair_plan, Plan};

    fn pcm(samples: usize, from: u16) -> Vec<u8> {
        (0..samples)
            .flat_map(|i| from.wrapping_add(i as u16).to_le_bytes())
            .collect()
    }

    fn library(vfs: &MemVfs) -> Library<MemVfs> {
        let mut lib = Library::new(vfs.clone());
        lib.scan().unwrap();
        lib
    }

    fn header_of(bytes: &[u8]) -> nota_core::wav::WavInfo {
        parse_header(bytes).expect("a parseable header")
    }

    #[test]
    fn create_syncs_an_empty_valid_header_first() {
        let vfs = MemVfs::new();
        let mut lib = library(&vfs);
        let file = CaptureFile::create(&mut lib, None).unwrap();
        assert_eq!(file.id().number(), 1);
        let on_card = vfs
            .synced_contents(nota_core::card_path!("R0000001.WAV"))
            .unwrap();
        assert_eq!(on_card.len(), 44);
        let info = header_of(&on_card);
        assert!(info.is_supported_format() && info.is_self_consistent());
        assert_eq!(repair_plan(Some(info), 44), Plan::Ignore);
    }

    #[test]
    fn the_header_is_consistent_after_every_checkpoint() {
        let vfs = MemVfs::new();
        let mut lib = library(&vfs);
        let mut file = CaptureFile::create(&mut lib, None).unwrap();
        for block in 0..5 {
            file.append(&pcm(8192, block * 8192)).unwrap();
            file.checkpoint().unwrap();
            let synced = vfs
                .synced_contents(nota_core::card_path!("R0000001.WAV"))
                .unwrap();
            let want = (block as usize + 1) * 16_384;
            assert_eq!(synced.len(), 44 + want);
            let info = header_of(&synced);
            assert!(info.is_self_consistent());
            assert_eq!(repair_plan(Some(info), synced.len() as u64), Plan::Ok);
        }
    }

    #[test]
    fn appended_audio_lands_after_the_header_unchanged() {
        let vfs = MemVfs::new();
        let mut lib = library(&vfs);
        let mut file = CaptureFile::create(&mut lib, None).unwrap();
        let audio = pcm(1000, 7);
        file.append(&audio[..600]).unwrap();
        file.append(&audio[600..]).unwrap();
        file.checkpoint().unwrap();
        let bytes = vfs.contents(nota_core::card_path!("R0000001.WAV")).unwrap();
        assert_eq!(&bytes[44..], &audio[..]);
        assert_eq!(file.samples(), 1000);
    }

    #[test]
    fn existing_recordings_are_never_touched_and_the_number_goes_up() {
        let vfs = MemVfs::new();
        vfs.put(
            nota_core::card_path!("R0000041.WAV"),
            b"someone else's recording, 45 bytes of it..",
        );
        vfs.put(nota_core::card_path!("NOTES.TXT"), b"foreign");
        let mut lib = library(&vfs);
        let mut file = CaptureFile::create(&mut lib, None).unwrap();
        assert_eq!(file.id().number(), 42);
        file.append(&pcm(100, 0)).unwrap();
        file.checkpoint().unwrap();
        assert_eq!(
            vfs.contents(nota_core::card_path!("R0000041.WAV")).unwrap(),
            b"someone else's recording, 45 bytes of it..".to_vec()
        );
        assert_eq!(
            vfs.contents(nota_core::card_path!("NOTES.TXT")).unwrap(),
            b"foreign".to_vec()
        );
    }

    #[test]
    fn a_name_clash_behind_the_librarys_back_bumps_the_number() {
        let vfs = MemVfs::new();
        let mut lib = library(&vfs);
        vfs.put(
            nota_core::card_path!("R0000001.WAV"),
            b"appeared after the scan",
        );
        vfs.put(nota_core::card_path!("R0000002.WAV"), b"and another one");
        let file = CaptureFile::create(&mut lib, None).unwrap();
        assert_eq!(file.id().number(), 3);
        assert_eq!(
            vfs.contents(nota_core::card_path!("R0000001.WAV")).unwrap(),
            b"appeared after the scan".to_vec()
        );
    }

    #[test]
    fn the_last_number_is_not_handed_out_twice() {
        let vfs = MemVfs::new();
        vfs.put(nota_core::card_path!("R9999999.WAV"), &[0u8; 100]);
        let mut lib = library(&vfs);
        assert!(matches!(
            CaptureFile::create(&mut lib, None),
            Err(CaptureError::NumbersExhausted)
        ));
    }

    #[test]
    fn the_folder_is_created_by_the_first_capture_only() {
        let vfs = MemVfs::new();
        let mut lib = library(&vfs);
        assert!(vfs.clone().stat(nota_core::card_root!()).is_err());
        CaptureFile::create(&mut lib, None).unwrap();
        assert!(vfs.clone().stat(nota_core::card_root!()).unwrap().is_dir);
        lib.scan().unwrap();
        CaptureFile::create(&mut lib, None).unwrap();
    }

    #[test]
    fn a_card_that_dies_while_the_file_is_created_is_an_error() {
        for changes in 0..4 {
            let vfs = MemVfs::new();
            let mut lib = library(&vfs);
            vfs.cut_power_after(changes, false);
            assert!(CaptureFile::create(&mut lib, None).is_err(), "{changes}");
        }
    }

    #[test]
    fn odd_lengths_are_refused() {
        let vfs = MemVfs::new();
        let mut lib = library(&vfs);
        let mut file = CaptureFile::create(&mut lib, None).unwrap();
        let err = file.append(&[1, 2, 3]).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        assert_eq!(file.samples(), 0);
    }

    #[test]
    fn the_file_stops_growing_at_the_fat_limit() {
        let vfs = MemVfs::new();
        let mut lib = library(&vfs);
        let mut file = CaptureFile::create(&mut lib, None).unwrap();
        file.data_len = DATA_LIMIT - 4;
        file.append(&[0; 4]).unwrap();
        assert_eq!(file.data_len, DATA_LIMIT);
        let err = file.append(&[0; 2]).unwrap_err();
        assert!(nota_core::recording::is_storage_full(&err));
        assert_eq!(file.data_len, DATA_LIMIT);
    }

    #[test]
    fn a_failed_write_counts_what_arrived_and_blocks_further_audio() {
        let vfs = MemVfs::new();
        let mut lib = library(&vfs);
        let mut file = CaptureFile::create(&mut lib, None).unwrap();
        file.append(&pcm(100, 0)).unwrap();
        vfs.cut_power_after(0, true);
        assert!(file.append(&pcm(100, 100)).is_err());
        assert_eq!(file.written(), 300);
        vfs.cut_power_after(100, false);
        assert!(file.append(&pcm(1, 0)).is_err());
    }

    const START: UnixSecs = UnixSecs::new(1_760_000_000);
    const BLOCK: usize = 8192;

    fn block(n: usize) -> Vec<u8> {
        pcm(BLOCK, (n * BLOCK) as u16)
    }

    /// A capture of `blocks` blocks, closed with `finish`.
    fn captured(vfs: &MemVfs, blocks: usize, start: Option<UnixSecs>) -> Finished {
        let mut lib = library(vfs);
        let mut file = CaptureFile::create(&mut lib, start).unwrap();
        for n in 0..blocks {
            file.append(&block(n)).unwrap();
        }
        file.finish(&mut vfs.clone())
    }

    #[test]
    fn finish_writes_the_final_header_and_stamps_the_start_time() {
        let mut vfs = MemVfs::new();
        vfs.set_now(Some(UnixSecs::new(1_760_001_000)));
        let done = captured(&vfs, 6, Some(START));
        assert!(done.kept && done.error.is_none());
        assert_eq!((done.id.number(), done.samples), (1, 6 * BLOCK as u64));
        let synced = vfs
            .synced_contents(nota_core::card_path!("R0000001.WAV"))
            .unwrap();
        assert_eq!(
            synced,
            vfs.contents(nota_core::card_path!("R0000001.WAV")).unwrap()
        );
        let info = header_of(&synced);
        assert!(info.is_self_consistent());
        assert_eq!(repair_plan(Some(info), synced.len() as u64), Plan::Ok);
        assert_eq!(
            vfs.stat(nota_core::card_path!("R0000001.WAV"))
                .unwrap()
                .modified,
            Some(START)
        );
    }

    #[test]
    fn without_a_clock_the_file_keeps_the_stamp_the_card_gave_it() {
        let mut vfs = MemVfs::new();
        let done = captured(&vfs, 6, None);
        assert!(done.kept);
        assert_eq!(
            vfs.stat(nota_core::card_path!("R0000001.WAV"))
                .unwrap()
                .modified,
            None
        );
    }

    #[test]
    fn a_capture_below_the_minimum_is_removed_and_one_at_the_minimum_is_kept() {
        use nota_core::params::min_keep_samples;
        let min = min_keep_samples() as usize;
        for (samples, kept) in [(min - 1, false), (min, true), (0, false)] {
            let mut vfs = MemVfs::new();
            let mut lib = library(&vfs);
            let mut file = CaptureFile::create(&mut lib, Some(START)).unwrap();
            file.append(&pcm(samples, 0)).unwrap();
            let done = file.finish(&mut vfs);
            assert_eq!(done.kept, kept, "{samples} samples");
            assert_eq!(done.samples, samples as u64);
            assert!(done.error.is_none());
            assert_eq!(
                vfs.contents(nota_core::card_path!("R0000001.WAV"))
                    .is_some(),
                kept
            );
        }
    }

    #[test]
    fn discard_removes_the_file() {
        let mut vfs = MemVfs::new();
        let mut lib = library(&vfs);
        let mut file = CaptureFile::create(&mut lib, None).unwrap();
        file.append(&block(0)).unwrap();
        file.discard(&mut vfs).unwrap();
        assert!(vfs
            .contents(nota_core::card_path!("R0000001.WAV"))
            .is_none());
    }

    #[test]
    fn a_write_error_keeps_what_was_written_and_the_header_is_made_valid() {
        use crate::fault::FaultVfs;
        let mem = MemVfs::new();
        let faulty = FaultVfs::new(mem.clone());
        let control = faulty.control();
        let mut lib = Library::new(faulty);
        lib.scan().unwrap();
        let mut file = CaptureFile::create(&mut lib, Some(START)).unwrap();
        for n in 0..6 {
            file.append(&block(n)).unwrap();
        }
        control.fail_nth_write(1);
        assert!(file.append(&block(6)).is_err());
        assert!(
            file.append(&block(7)).is_err(),
            "no more audio after a failure"
        );
        let done = file.finish(lib.vfs_mut());
        assert!(done.kept && done.error.is_none());
        assert_eq!(done.samples, 6 * BLOCK as u64);
        let bytes = mem.contents(nota_core::card_path!("R0000001.WAV")).unwrap();
        let info = header_of(&bytes);
        assert_eq!(repair_plan(Some(info), bytes.len() as u64), Plan::Ok);
        assert_eq!(bytes.len(), 44 + 6 * 2 * BLOCK);
    }

    #[test]
    fn a_card_that_is_gone_at_the_end_reports_it_and_the_audio_stays_recoverable() {
        let mut vfs = MemVfs::new();
        let mut lib = library(&vfs);
        let mut file = CaptureFile::create(&mut lib, Some(START)).unwrap();
        for n in 0..4 {
            file.append(&block(n)).unwrap();
        }
        vfs.cut_power();
        let done = file.finish(&mut vfs);
        assert!(done.error.is_some() && done.kept);
        let mut back = Library::new(vfs.reboot(Persistence::Written));
        back.scan().unwrap();
        let report = back.repair_mount();
        assert!(matches!(report[0].1, Ok(crate::Repair::Patched { .. })));
        assert_eq!(
            back.meta(back.ids()).found[0].length_secs(),
            4 * BLOCK as u64 / 16_000
        );
    }

    /// Everything a 30 s capture does to the card, stopping at the first error like the capture
    /// does; returns the audio bytes the file had accepted when it stopped.
    fn thirty_seconds(vfs: &MemVfs) -> u64 {
        use nota_core::params::K_CHECKPOINT_BLOCKS;
        let mut lib = Library::new(vfs.clone());
        if lib.scan().is_err() {
            return 0;
        }
        let Ok(mut file) = CaptureFile::create(&mut lib, Some(START)) else {
            return 0;
        };
        for n in 0..59 {
            if file.append(&block(n)).is_err() {
                return file.written();
            }
            if (n as u32 + 1) % K_CHECKPOINT_BLOCKS == 0 && file.checkpoint().is_err() {
                return file.written();
            }
        }
        let written = file.written();
        file.finish(&mut vfs.clone());
        written
    }

    const OLD: &[u8] = &[7u8; 44 + 96_000];

    fn card_with_an_old_recording() -> MemVfs {
        let vfs = MemVfs::new();
        let mut old = OLD.to_vec();
        old[..44].copy_from_slice(&nota_core::wav::encode_header(96_000));
        vfs.put(nota_core::card_path!("R0000001.WAV"), &old);
        vfs
    }

    #[test]
    fn power_cut_at_every_write_boundary_leaves_a_playable_file_with_all_but_one_checkpoint() {
        use nota_core::params::P_CHECKPOINT;
        let loss_limit = P_CHECKPOINT.get() * 32; // bytes in `P_CHECKPOINT` at 32 000 B/s
        let total = {
            let vfs = card_with_an_old_recording();
            let before = vfs.events();
            thirty_seconds(&vfs);
            vfs.events() - before
        };
        assert!(total > 62, "the script does the writes it should: {total}");
        let mut checked = 0;
        for cut in 0..=total {
            for torn in [false, true] {
                let vfs = card_with_an_old_recording();
                vfs.cut_power_after(cut, torn);
                let written = thirty_seconds(&vfs);
                for keep in [Persistence::Synced, Persistence::Written] {
                    let mut lib = Library::new(vfs.reboot(keep));
                    lib.scan().unwrap();
                    lib.repair_mount();
                    check_card(&mut lib, written, loss_limit, (cut, torn, keep));
                    checked += 1;
                }
            }
        }
        assert_eq!(checked, (total + 1) * 4);
    }

    fn check_card(
        lib: &mut Library<MemVfs>,
        written: u64,
        loss_limit: u64,
        case: (usize, bool, Persistence),
    ) {
        let old = lib
            .vfs_mut()
            .contents(nota_core::card_path!("R0000001.WAV"))
            .unwrap();
        let mut want = OLD.to_vec();
        want[..44].copy_from_slice(&nota_core::wav::encode_header(96_000));
        assert_eq!(old, want, "a finished recording stays as it was {case:?}");
        let Some(id) = lib.ids().iter().copied().find(|id| id.number() == 2) else {
            assert!(
                written <= loss_limit,
                "nothing to play after {written} B {case:?}"
            );
            return;
        };
        let bytes = lib.vfs_mut().contents(&recording_path(id)).unwrap();
        let info = header_of(&bytes);
        assert_eq!(
            repair_plan(Some(info), bytes.len() as u64),
            Plan::Ok,
            "playable {case:?}"
        );
        let audio = &bytes[44..];
        assert!(
            audio.len() as u64 + loss_limit >= written,
            "{} B recovered of {written} B {case:?}",
            audio.len()
        );
        let counter: Vec<u8> = (0..59).flat_map(block).collect();
        assert_eq!(audio, &counter[..audio.len()], "audio unchanged {case:?}");
    }

    #[test]
    fn a_completed_capture_is_never_lost_to_a_later_power_cut() {
        let vfs = card_with_an_old_recording();
        let written = thirty_seconds(&vfs);
        assert_eq!(written, 59 * 2 * BLOCK as u64);
        vfs.cut_power();
        let mut lib = Library::new(vfs.reboot(Persistence::Synced));
        lib.scan().unwrap();
        assert!(lib
            .repair_mount()
            .iter()
            .all(|(_, r)| matches!(r, Ok(crate::Repair::Intact))));
        let id = lib.ids()[0];
        assert_eq!(lib.meta(&[id]).found[0].pcm_bytes(), written);
    }
}
