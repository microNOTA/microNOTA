// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Header repair: a recording whose header length
//! disagrees with the file size (after a power loss) is repaired from the real size.
//!
//! The decision is `nota_core::wav::repair_plan`. This module reads the first bytes, asks it and
//! applies a `Patch`: one write of bytes 4 to 44 that differs from what is there only in the
//! two length fields (the parse proved every other byte canonical), so a failing write leaves
//! the file as it was and a power cut leaves a header of one sector write, old or new. Audio is
//! never written, shortened or deleted (an odd trailing byte stays; the player ignores it), and
//! the file's date is put back after the patch, because closing a written file stamps it with
//! the time of the repair.

use std::io::{self, Read, Seek, SeekFrom, Write};

use nota_core::recording::WAV_HEADER_LEN;
use nota_core::wav::{encode_header, parse_header, repair_plan, Plan, RIFF_SIZE_OFFSET};
use nota_core::{params::K_REPAIR_NEWEST, RecordingId};

use crate::library::{recording_path, Library};
use crate::vfs::{FileOps, Vfs};

/// What a repair found and did for one file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Repair {
    /// The header already described the file.
    Intact,
    /// Both length fields were rewritten for this many bytes of audio.
    Patched { data_len: u32 },
    /// Not a recording of ours, or nothing to play: not touched.
    NotARecording,
    /// A WAV of another format: not touched; playback says it cannot be played.
    Unsupported,
}

/// The outcome for each file of a [`Library::repair_newest`] pass, newest first.
pub type RepairReport = Vec<(RecordingId, io::Result<Repair>)>;

impl<V: Vfs> Library<V> {
    /// Checks the headers of the `n` newest recordings and repairs them (mount time:
    /// an interrupted capture is always among the newest because numbers only grow;
    /// `n` is `K_REPAIR_NEWEST` in the product). A file that fails does not stop the others.
    pub fn repair_newest(&mut self, n: usize) -> RepairReport {
        let newest: Vec<RecordingId> = self.ids.iter().copied().take(n).collect();
        newest
            .into_iter()
            .map(|id| (id, self.repair_on_open(id)))
            .collect()
    }

    /// [`Library::repair_newest`] with the product's `K_REPAIR_NEWEST`.
    pub fn repair_mount(&mut self) -> RepairReport {
        self.repair_newest(K_REPAIR_NEWEST)
    }

    /// Checks and, if needed, repairs one recording, e.g. when it is opened for playback. Reading
    /// is all it does for a good file; a patch rewrites the length fields only.
    pub fn repair_on_open(&mut self, id: RecordingId) -> io::Result<Repair> {
        let path = recording_path(id);
        let plan = {
            let mut file = self.vfs.open_read(&path)?;
            let file_len = file.seek(SeekFrom::End(0))?;
            file.seek(SeekFrom::Start(0))?;
            let mut head = Vec::with_capacity(WAV_HEADER_LEN as usize);
            Read::take(&mut file, WAV_HEADER_LEN).read_to_end(&mut head)?;
            repair_plan(parse_header(&head), file_len)
        };
        match plan {
            Plan::Ok => Ok(Repair::Intact),
            Plan::Ignore => Ok(Repair::NotARecording),
            Plan::Unsupported => Ok(Repair::Unsupported),
            Plan::Patch { data_len } => {
                self.patch(&path, data_len)?;
                Ok(Repair::Patched { data_len })
            }
        }
    }

    fn patch(&mut self, path: &str, data_len: u32) -> io::Result<()> {
        let stamped = self.vfs.stat(path)?.modified;
        let header = encode_header(data_len);
        let start = RIFF_SIZE_OFFSET;
        {
            let mut file = self.vfs.open_rw(path)?;
            file.seek(SeekFrom::Start(start))?;
            file.write_all(&header[start as usize..])?;
            file.sync()?;
        }
        if let Some(t) = stamped {
            self.vfs.set_modified(path, t)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fault::FaultVfs;
    use crate::test_support::{ensure_dir, id, write_plain, write_recording, TempCard};
    use nota_core::wav::MAX_DATA_LEN;
    use nota_core::UnixSecs;
    use proptest::prelude::*;
    use std::fs;

    const T2026: i64 = 1_768_478_400; // 2026-01-15 12:00:00 UTC

    fn read(card: &TempCard, n: u32) -> io::Result<Vec<u8>> {
        fs::read(card.path(&recording_path(id(n))))
    }

    fn scanned<V: Vfs>(vfs: V) -> io::Result<Library<V>> {
        let mut lib = Library::new(vfs);
        lib.scan()?;
        Ok(lib)
    }

    fn u32_at(bytes: &[u8], at: usize) -> u32 {
        u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
    }

    /// Only the two length fields may differ between two versions of a file.
    fn assert_only_lengths_differ(before: &[u8], after: &[u8]) {
        assert_eq!(before.len(), after.len(), "the file length is unchanged");
        let changed: Vec<_> = (0..before.len())
            .filter(|&i| before[i] != after[i])
            .collect();
        assert!(
            changed
                .iter()
                .all(|i| (4..8).contains(i) || (40..44).contains(i)),
            "bytes changed outside the length fields: {changed:?}"
        );
    }

    #[test]
    fn a_header_ahead_of_a_truncated_file_is_brought_back_to_the_file() -> io::Result<()> {
        let card = TempCard::new("ahead")?;
        let mut vfs = card.vfs();
        write_recording(&mut vfs, 1, 32_001, 64_000)?;
        let before = read(&card, 1)?;
        let mut lib = scanned(vfs)?;
        assert_eq!(
            lib.repair_on_open(id(1))?,
            Repair::Patched { data_len: 32_000 }
        );
        let after = read(&card, 1)?;
        assert_only_lengths_differ(&before, &after);
        assert_eq!(u32_at(&after, 40), 32_000);
        assert_eq!(u32_at(&after, 4), 32_036);
        assert_eq!(after.len(), 44 + 32_001, "the odd byte is not removed");
        assert_eq!(lib.repair_on_open(id(1))?, Repair::Intact);
        Ok(())
    }

    #[test]
    fn a_header_behind_a_longer_file_catches_up() -> io::Result<()> {
        let card = TempCard::new("behind")?;
        let mut vfs = card.vfs();
        write_recording(&mut vfs, 1, 10_000, 0)?;
        let before = read(&card, 1)?;
        let mut lib = scanned(vfs)?;
        assert_eq!(
            lib.repair_on_open(id(1))?,
            Repair::Patched { data_len: 10_000 }
        );
        let after = read(&card, 1)?;
        assert_only_lengths_differ(&before, &after);
        assert_eq!(before[44..], after[44..], "audio untouched");
        Ok(())
    }

    #[test]
    fn a_good_file_is_only_read() -> io::Result<()> {
        let card = TempCard::new("good")?;
        let mut vfs = card.vfs();
        write_recording(&mut vfs, 1, 4_000, 4_000)?;
        vfs.set_modified(&recording_path(id(1)), UnixSecs::new(T2026))?;
        let before = read(&card, 1)?;
        let mut lib = scanned(FaultVfs::new(vfs))?;
        let control = lib.vfs_mut().control();
        let writes = control.writes();
        assert_eq!(lib.repair_on_open(id(1))?, Repair::Intact);
        assert_eq!(control.writes(), writes);
        assert_eq!(read(&card, 1)?, before);
        Ok(())
    }

    #[test]
    fn files_that_are_not_ours_or_have_nothing_to_play_are_never_touched() -> io::Result<()> {
        let card = TempCard::new("notours")?;
        let mut vfs = card.vfs();
        write_plain(&mut vfs, &id(1).file_name(), 44)?;
        write_plain(&mut vfs, &id(2).file_name(), 45)?;
        write_plain(&mut vfs, &id(3).file_name(), 900)?;
        write_recording(&mut vfs, 4, 0, 500)?;
        let before: Vec<_> = (1..=4).map(|n| read(&card, n)).collect::<io::Result<_>>()?;
        let mut lib = scanned(vfs)?;
        for n in [1, 2, 3, 4] {
            assert_eq!(lib.repair_on_open(id(n))?, Repair::NotARecording, "R{n}");
        }
        let after: Vec<_> = (1..=4).map(|n| read(&card, n)).collect::<io::Result<_>>()?;
        assert_eq!(before, after);
        Ok(())
    }

    #[test]
    fn another_wav_format_is_left_alone() -> io::Result<()> {
        let card = TempCard::new("stereo")?;
        let mut vfs = card.vfs();
        write_recording(&mut vfs, 1, 8_000, 100)?;
        let mut bytes = read(&card, 1)?;
        bytes[22] = 2;
        fs::write(card.path(&recording_path(id(1))), &bytes)?;
        let mut lib = scanned(vfs)?;
        assert_eq!(lib.repair_on_open(id(1))?, Repair::Unsupported);
        assert_eq!(read(&card, 1)?, bytes);
        Ok(())
    }

    #[test]
    fn a_missing_file_is_an_error() -> io::Result<()> {
        let card = TempCard::new("missing")?;
        let mut lib = scanned(card.vfs())?;
        assert_eq!(
            lib.repair_on_open(id(1)).map_err(|e| e.kind()),
            Err(io::ErrorKind::NotFound)
        );
        Ok(())
    }

    #[test]
    fn the_date_of_a_repaired_recording_stays() -> io::Result<()> {
        let card = TempCard::new("date")?;
        let mut vfs = card.vfs();
        write_recording(&mut vfs, 1, 4_000, 0)?;
        vfs.set_modified(&recording_path(id(1)), UnixSecs::new(T2026))?;
        let mut lib = scanned(vfs)?;
        assert!(matches!(lib.repair_on_open(id(1))?, Repair::Patched { .. }));
        let stat = lib.vfs_mut().stat(&recording_path(id(1)))?;
        assert_eq!(stat.modified, Some(UnixSecs::new(T2026)));
        Ok(())
    }

    #[test]
    fn mount_repair_covers_only_the_newest_recordings() -> io::Result<()> {
        let card = TempCard::new("newest")?;
        let mut vfs = card.vfs();
        for n in 1..=4 {
            write_recording(&mut vfs, n, 1_000, 0)?;
        }
        let mut lib = scanned(vfs)?;
        let report = lib.repair_newest(2);
        let outcomes: Vec<_> = report
            .into_iter()
            .map(|(i, r)| (i.number(), r.map_err(|e| e.kind())))
            .collect();
        assert_eq!(
            outcomes,
            [
                (4, Ok(Repair::Patched { data_len: 1_000 })),
                (3, Ok(Repair::Patched { data_len: 1_000 }))
            ]
        );
        assert_eq!(u32_at(&read(&card, 3)?, 40), 1_000);
        assert_eq!(
            u32_at(&read(&card, 2)?, 40),
            0,
            "older files wait until played"
        );
        assert_eq!(u32_at(&read(&card, 1)?, 40), 0);
        let again = lib.repair_mount();
        assert!(again.iter().all(|(_, r)| matches!(r, Ok(Repair::Intact))));
        assert_eq!(again.len(), K_REPAIR_NEWEST);
        Ok(())
    }

    #[test]
    fn repairing_an_empty_or_small_library_is_harmless() -> io::Result<()> {
        let card = TempCard::new("fewfiles")?;
        let mut lib = scanned(card.vfs())?;
        assert!(lib.repair_newest(2).is_empty());
        let mut vfs = card.vfs();
        write_recording(&mut vfs, 1, 1_000, 0)?;
        lib.scan()?;
        assert_eq!(lib.repair_newest(5).len(), 1);
        Ok(())
    }

    #[test]
    fn a_failing_write_leaves_the_file_as_it_was() -> io::Result<()> {
        let card = TempCard::new("failwrite")?;
        let mut vfs = card.vfs();
        write_recording(&mut vfs, 1, 4_000, 0)?;
        vfs.set_modified(&recording_path(id(1)), UnixSecs::new(T2026))?;
        let before = read(&card, 1)?;
        let vfs = FaultVfs::new(vfs);
        let control = vfs.control();
        let mut lib = scanned(vfs)?;
        control.fail_nth_write(1);
        assert!(lib.repair_on_open(id(1)).is_err());
        assert_eq!(read(&card, 1)?, before);
        assert_eq!(
            lib.vfs_mut().stat(&recording_path(id(1)))?.modified,
            Some(UnixSecs::new(T2026))
        );
        control.clear();
        assert_eq!(
            lib.repair_on_open(id(1))?,
            Repair::Patched { data_len: 4_000 }
        );
        Ok(())
    }

    #[test]
    fn one_failing_file_does_not_stop_the_others() -> io::Result<()> {
        let card = TempCard::new("failmany")?;
        let mut vfs = card.vfs();
        write_recording(&mut vfs, 1, 1_000, 0)?;
        write_recording(&mut vfs, 2, 1_000, 0)?;
        let vfs = FaultVfs::new(vfs);
        let control = vfs.control();
        let mut lib = scanned(vfs)?;
        control.fail_nth_write(1);
        let report = lib.repair_newest(2);
        assert!(report[0].1.is_err(), "the first write fails");
        assert!(matches!(report[1].1, Ok(Repair::Patched { .. })));
        assert_eq!(
            u32_at(&read(&card, 2)?, 40),
            0,
            "R2 was the one that failed"
        );
        assert_eq!(u32_at(&read(&card, 1)?, 40), 1_000);
        Ok(())
    }

    #[test]
    fn a_vanished_card_is_an_error_and_nothing_is_written() -> io::Result<()> {
        let card = TempCard::new("vanish")?;
        let mut vfs = card.vfs();
        write_recording(&mut vfs, 1, 1_000, 0)?;
        let before = read(&card, 1)?;
        let vfs = FaultVfs::new(vfs);
        let control = vfs.control();
        let mut lib = scanned(vfs)?;
        control.vanish();
        assert_eq!(
            lib.repair_on_open(id(1)).map_err(|e| e.kind()),
            Err(io::ErrorKind::NotConnected)
        );
        assert_eq!(read(&card, 1)?, before);
        Ok(())
    }

    /// The property: a recording cut at any length, whatever the last
    /// checkpoint wrote, is playable after the repair and keeps every whole sample.
    #[test]
    fn every_cut_point_of_a_recording_is_repaired_without_losing_audio() -> io::Result<()> {
        let card = TempCard::new("cuts")?;
        let mut vfs = card.vfs();
        ensure_dir(&mut vfs)?;
        let audio: Vec<u8> = (0..600).map(|i| (i % 251) as u8).collect();
        for checkpoint in [0u32, 200, 600] {
            for cut in 45..=44 + audio.len() {
                let name = recording_path(id(1));
                let mut f = vfs.create_new(&name)?;
                f.write_all(&encode_header(checkpoint))?;
                f.write_all(&audio[..cut - 44])?;
                drop(f);
                let mut lib = scanned(vfs.clone())?;
                lib.repair_on_open(id(1))?;
                drop(lib);
                let bytes = read(&card, 1)?;
                let whole = ((cut - 44) & !1) as u32;
                if whole > 0 {
                    assert_eq!(
                        u32_at(&bytes, 40),
                        whole,
                        "checkpoint {checkpoint} cut {cut}"
                    );
                    assert_eq!(u32_at(&bytes, 4), 36 + whole);
                }
                assert_eq!(bytes[44..], audio[..cut - 44]);
                vfs.remove(&name)?;
            }
        }
        Ok(())
    }

    proptest! {
        #[test]
        fn repair_changes_only_length_fields_and_leaves_a_consistent_file(
            header_len in prop_oneof![Just(0u32), 0u32..70_000, any::<u32>()],
            audio_len in 0usize..4_000,
        ) {
            let card = TempCard::new("prop").map_err(|e| TestCaseError::fail(e.to_string()))?;
            let mut vfs = card.vfs();
            write_recording(&mut vfs, 1, audio_len, header_len)
                .map_err(|e| TestCaseError::fail(e.to_string()))?;
            let before = read(&card, 1).map_err(|e| TestCaseError::fail(e.to_string()))?;
            let mut lib = Library::new(vfs);
            lib.scan().map_err(|e| TestCaseError::fail(e.to_string()))?;
            let first = lib.repair_on_open(id(1)).map_err(|e| TestCaseError::fail(e.to_string()))?;
            let after = read(&card, 1).map_err(|e| TestCaseError::fail(e.to_string()))?;
            prop_assert_eq!(before.len(), after.len());
            prop_assert_eq!(&before[44..], &after[44..]);
            let whole = (audio_len & !1) as u32;
            match first {
                Repair::NotARecording => {
                    prop_assert_eq!(whole, 0);
                    prop_assert_eq!(&before, &after);
                }
                Repair::Intact => {
                    prop_assert_eq!(&before, &after);
                    prop_assert_eq!(u32_at(&after, 40), whole);
                }
                Repair::Patched { data_len } => {
                    prop_assert_eq!(data_len, whole);
                    prop_assert_eq!(u32_at(&after, 40), whole);
                    prop_assert_eq!(u32_at(&after, 4), 36 + whole);
                    prop_assert!(data_len <= MAX_DATA_LEN);
                }
                Repair::Unsupported => prop_assert!(false, "our own format"),
            }
            let second = lib.repair_on_open(id(1)).map_err(|e| TestCaseError::fail(e.to_string()))?;
            prop_assert!(matches!(second, Repair::Intact | Repair::NotARecording));
        }
    }
}
