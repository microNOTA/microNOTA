// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::unwrap_used, clippy::expect_used)] // tests

//! `UpdFiles`: the download with resume, promote, `OLD.BIN` with its read-back, `PLAN.TXT` and
//! the card file's move, each swept with a power cut after every state change of the card (torn writes too, both what the card
//! kept synced and what it had written), and the outside bytes read back.

use std::cell::Cell;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::rc::Rc;

use nota_core::card_path;
use nota_core::params::K_DL_CHUNK;
use nota_core::update::flow::card::digest;
use nota_core::update::image::{ImageError, ImageSource};
use nota_core::update::plan::{Plan, Step, MAX_LINE, NO_OLD};
use nota_core::update::version::Version;

use super::*;
use crate::memvfs::{MemFile, MemVfs, Persistence};
use crate::vfs::{FileStat, Vfs};

const PLAN: &str = card_path!("UPD/PLAN.TXT");
const PLAN_TMP_PATH: &str = card_path!("UPD/PLAN.TMP");
const NEW_TMP_PATH: &str = card_path!("UPD/NEW.TMP");
const NEW_BIN_PATH: &str = card_path!("UPD/NEW.BIN");
const OLD_BIN_PATH: &str = card_path!("UPD/OLD.BIN");
const FIRMWARE_PATH: &str = card_path!("FIRMWARE.BIN");

fn bytes(len: usize, seed: u8) -> Vec<u8> {
    (0..len)
        .map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed))
        .collect()
}

fn files() -> (UpdFiles<MemVfs>, MemVfs) {
    let vfs = MemVfs::new();
    (UpdFiles::new(vfs.clone()), vfs)
}

fn plan_line(step: Step, tries: u32) -> Vec<u8> {
    Plan::new(
        step,
        Version::parse("0.2.0").unwrap(),
        [7; 32],
        Version::parse("0.1.0").unwrap(),
        [9; 32],
    )
    .with(step, tries)
    .encode()
}

/// Runs `act` on a card made by `setup` once uncut to count its state changes, then again with the power cut before every one of them
/// (a write that hits the cut torn or whole; a reboot that keeps what was synced or what was written). `act` says whether it
/// reported success; `check` sees the rebooted card.
fn sweep(
    setup: impl Fn(&MemVfs),
    act: impl Fn(&mut UpdFiles<MemVfs>) -> bool,
    check: impl Fn(&MemVfs, bool, &str),
) {
    let (mut uncut, vfs) = files();
    setup(&vfs);
    assert!(act(&mut uncut), "the uncut run succeeds");
    let total = vfs.events();
    check(&vfs.reboot(Persistence::Synced), true, "uncut");
    for n in 0..total {
        for torn in [false, true] {
            for keep in [Persistence::Synced, Persistence::Written] {
                let (mut files, vfs) = files();
                setup(&vfs);
                vfs.cut_power_after(n, torn);
                let ok = act(&mut files);
                let label = format!("cut after {n} of {total}, torn {torn}, {keep:?}");
                check(&vfs.reboot(keep), ok, &label);
            }
        }
    }
}

fn read(vfs: &MemVfs, path: &str) -> Option<Vec<u8>> {
    vfs.contents(path)
}

#[test]
fn the_download_reports_its_length_and_resumes() {
    let (mut files, vfs) = files();
    let data = bytes(40_000, 1);
    assert_eq!(files.tmp_len().unwrap(), None);
    let mut dl = files.download(false).unwrap();
    assert!(dl.is_empty());
    dl.append(&data[..10_000]).unwrap();
    assert_eq!(dl.len(), 10_000);
    drop(dl);
    assert_eq!(files.tmp_len().unwrap(), Some(10_000));
    let mut dl = files.download(false).unwrap();
    assert_eq!(dl.len(), 10_000, "resumed at the file's length");
    dl.append(&data[10_000..]).unwrap();
    assert_eq!(dl.len(), 40_000);
    assert_eq!(
        vfs.synced_contents(NEW_TMP_PATH).unwrap(),
        data,
        "every piece is synced"
    );
}

#[test]
fn a_restart_throws_the_old_download_away() {
    let (mut files, _vfs) = files();
    files
        .download(false)
        .unwrap()
        .append(&bytes(500, 2))
        .unwrap();
    let dl = files.download(true).unwrap();
    assert_eq!(dl.len(), 0);
    assert_eq!(files.tmp_len().unwrap(), Some(0));
}

#[test]
fn an_append_is_split_at_the_download_chunk() {
    let (mut files, vfs) = files();
    let mut dl = files.download(false).unwrap();
    let before = vfs.events();
    let chunk = K_DL_CHUNK.get() as usize;
    dl.append(&bytes(chunk * 2 + 5, 3)).unwrap();
    assert_eq!(
        vfs.events() - before,
        6,
        "three pieces: a write and a sync each"
    );
}

#[test]
fn a_cut_download_resumes_to_the_whole_file() {
    let data = bytes(50_000, 4);
    sweep(
        |_| {},
        |files| {
            let Ok(mut dl) = files.download(false) else {
                return false;
            };
            [&data[..10_000], &data[10_000..30_000], &data[30_000..]]
                .iter()
                .all(|part| dl.append(part).is_ok())
        },
        |card, ok, label| {
            if ok {
                assert_eq!(
                    card.contents(NEW_TMP_PATH).as_deref(),
                    Some(&data[..]),
                    "{label}: durable"
                );
            }
            let mut files = UpdFiles::new(card.clone());
            let have = files.tmp_len().unwrap().unwrap_or(0) as usize;
            if have > 0 {
                assert_eq!(
                    card.contents(NEW_TMP_PATH).unwrap(),
                    data[..have],
                    "{label}: the file is a prefix of the download"
                );
            }
            let mut dl = files.download(false).unwrap();
            assert_eq!(dl.len() as usize, have, "{label}");
            dl.append(&data[have..]).unwrap();
            drop(dl);
            files.promote().unwrap();
            assert_eq!(
                card.contents(NEW_BIN_PATH).as_deref(),
                Some(&data[..]),
                "{label}"
            );
            assert_eq!(card.contents(NEW_TMP_PATH), None, "{label}");
        },
    );
}

#[test]
fn promote_moves_the_temp_to_the_new_file() {
    let (mut files, vfs) = files();
    let data = bytes(3000, 5);
    let mut dl = files.download(false).unwrap();
    dl.append(&data).unwrap();
    drop(dl);
    files.promote().unwrap();
    assert_eq!(read(&vfs, NEW_BIN_PATH), Some(data));
    assert_eq!(read(&vfs, NEW_TMP_PATH), None);
    assert!(
        files.promote().is_err(),
        "nothing to promote the second time"
    );
}

#[test]
fn promote_over_an_older_file_never_loses_the_new_image() {
    let (old, new) = (bytes(2000, 6), bytes(2500, 7));
    sweep(
        |vfs| {
            vfs.put(NEW_BIN_PATH, &old);
            vfs.put(NEW_TMP_PATH, &new);
        },
        |files| files.promote().is_ok(),
        |card, ok, label| {
            let bin = card.contents(NEW_BIN_PATH);
            let tmp = card.contents(NEW_TMP_PATH);
            assert!(
                bin.as_ref() == Some(&old)
                    || bin.as_ref() == Some(&new)
                    || tmp.as_ref() == Some(&new),
                "{label}: the old file or the new one, never neither"
            );
            if ok {
                assert_eq!(bin.as_ref(), Some(&new), "{label}: durable");
            }
            let mut files = UpdFiles::new(card.clone());
            if tmp.is_some() {
                files.promote().unwrap();
            }
            assert_eq!(card.contents(NEW_BIN_PATH).as_ref(), Some(&new), "{label}");
        },
    );
}

#[test]
fn a_download_that_fails_its_check_is_deleted() {
    let (mut files, vfs) = files();
    files
        .download(false)
        .unwrap()
        .append(&bytes(100, 8))
        .unwrap();
    files.remove(Part::Tmp).unwrap();
    assert_eq!(read(&vfs, NEW_TMP_PATH), None);
    files.remove(Part::Tmp).unwrap();
    files.remove(Part::New).unwrap();
}

#[test]
fn old_bin_is_copied_and_read_back() {
    let (mut files, vfs) = files();
    let image = bytes(40_000, 9);
    let sha = files.write_old(&image[..]).unwrap();
    assert_eq!(sha, digest(&image[..]).unwrap());
    assert_eq!(vfs.synced_contents(OLD_BIN_PATH).unwrap(), image);
    let again = bytes(5_000, 10);
    files.write_old(&again[..]).unwrap();
    assert_eq!(
        read(&vfs, OLD_BIN_PATH),
        Some(again),
        "an older OLD.BIN is replaced"
    );
}

/// A card that flips a bit of what is written to `OLD.BIN` while `rot` is set.
struct Rot {
    inner: MemVfs,
    rot: Rc<Cell<bool>>,
}

struct RotFile {
    inner: MemFile,
    rot: bool,
}

impl Read for RotFile {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.inner.read(buf)
    }
}

impl Seek for RotFile {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.inner.seek(pos)
    }
}

impl Write for RotFile {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.rot && !buf.is_empty() {
            let mut copy = buf.to_vec();
            copy[0] ^= 1;
            return self.inner.write(&copy);
        }
        self.inner.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

impl FileOps for RotFile {
    fn sync(&mut self) -> io::Result<()> {
        self.inner.sync()
    }
}

impl Vfs for Rot {
    type File = RotFile;

    fn list_names(&mut self, dir: &str) -> io::Result<Vec<String>> {
        self.inner.list_names(dir)
    }

    fn stat(&mut self, path: &str) -> io::Result<FileStat> {
        self.inner.stat(path)
    }

    fn create_dir(&mut self, dir: &str) -> io::Result<()> {
        self.inner.create_dir(dir)
    }

    fn create_new(&mut self, path: &str) -> io::Result<RotFile> {
        let rot = self.rot.get() && path == OLD_BIN_PATH;
        Ok(RotFile {
            inner: self.inner.create_new(path)?,
            rot,
        })
    }

    fn open_read(&mut self, path: &str) -> io::Result<RotFile> {
        Ok(RotFile {
            inner: self.inner.open_read(path)?,
            rot: false,
        })
    }

    fn open_rw(&mut self, path: &str) -> io::Result<RotFile> {
        Ok(RotFile {
            inner: self.inner.open_rw(path)?,
            rot: false,
        })
    }

    fn remove(&mut self, path: &str) -> io::Result<()> {
        self.inner.remove(path)
    }

    fn rename(&mut self, from: &str, to: &str) -> io::Result<()> {
        self.inner.rename(from, to)
    }

    fn set_modified(&mut self, path: &str, t: nota_core::UnixSecs) -> io::Result<()> {
        self.inner.set_modified(path, t)
    }
}

#[test]
fn a_read_back_that_differs_keeps_nothing() {
    let vfs = MemVfs::new();
    let rot = Rc::new(Cell::new(true));
    let mut files = UpdFiles::new(Rot {
        inner: vfs.clone(),
        rot: Rc::clone(&rot),
    });
    let image = bytes(10_000, 11);
    assert!(matches!(
        files.write_old(&image[..]),
        Err(UpdError::Mismatch)
    ));
    assert_eq!(
        read(&vfs, OLD_BIN_PATH),
        None,
        "the damaged copy is removed"
    );
    rot.set(false);
    files.write_old(&image[..]).unwrap();
    assert_eq!(read(&vfs, OLD_BIN_PATH), Some(image));
}

/// An image whose reads work `ok_reads` times and fail after that.
struct Glitch {
    data: Vec<u8>,
    reads: Cell<usize>,
    ok_reads: usize,
}

impl ImageSource for Glitch {
    fn len(&self) -> u64 {
        self.data.len() as u64
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ImageError> {
        let n = self.reads.get();
        self.reads.set(n + 1);
        if n >= self.ok_reads {
            return Err(ImageError::Read);
        }
        let start = offset as usize;
        buf.copy_from_slice(&self.data[start..start + buf.len()]);
        Ok(())
    }
}

#[test]
fn an_unreadable_source_leaves_no_old_bin() {
    let (mut files, vfs) = files();
    // The hash pass reads 30 pieces of 1 KiB; the copy then fails in its second piece of 16 KiB, with a first one already written.
    for ok_reads in [0, 15, 30, 31] {
        let image = Glitch {
            data: bytes(30_000, 12),
            reads: Cell::new(0),
            ok_reads,
        };
        assert!(matches!(files.write_old(&image), Err(UpdError::Source)));
        assert_eq!(read(&vfs, OLD_BIN_PATH), None, "{ok_reads}");
    }
    let empty: &[u8] = &[];
    assert!(matches!(files.write_old(empty), Err(UpdError::Source)));
}

#[test]
fn a_cut_old_copy_is_written_again_whole() {
    let image = bytes(20_000, 13);
    sweep(
        |vfs| vfs.put(OLD_BIN_PATH, &bytes(900, 14)),
        |files| files.write_old(&image[..]).is_ok(),
        |card, ok, label| {
            if ok {
                assert_eq!(
                    card.contents(OLD_BIN_PATH).as_ref(),
                    Some(&image),
                    "{label}: durable"
                );
            }
            let mut files = UpdFiles::new(card.clone());
            let sha = files.write_old(&image[..]).unwrap();
            assert_eq!(sha, digest(&image[..]).unwrap(), "{label}");
            assert_eq!(
                card.contents(OLD_BIN_PATH).as_ref(),
                Some(&image),
                "{label}"
            );
        },
    );
}

#[test]
fn the_plan_is_read_back_as_written() {
    let (mut files, vfs) = files();
    assert_eq!(files.read_plan().unwrap(), None);
    let line = plan_line(Step::CopyNew, 0);
    files.write_plan(&line).unwrap();
    assert_eq!(files.read_plan().unwrap(), Some(line.clone()));
    assert_eq!(vfs.synced_contents(PLAN).unwrap(), line);
    assert_eq!(read(&vfs, PLAN_TMP_PATH), None, "the temp is renamed away");
    let next = plan_line(Step::TrialNew, 1);
    files.write_plan(&next).unwrap();
    assert_eq!(files.read_plan().unwrap(), Some(next));
    files.remove_plan().unwrap();
    assert_eq!(files.read_plan().unwrap(), None);
}

#[test]
fn a_cut_plan_write_leaves_the_old_line_or_the_new_one() {
    let (first, second) = (plan_line(Step::CopyNew, 0), plan_line(Step::TrialNew, 1));
    let third = plan_line(Step::Done, 0);
    sweep(
        |vfs| vfs.put(PLAN, &first),
        |files| files.write_plan(&second).is_ok(),
        |card, ok, label| {
            let files = UpdFiles::new(card.clone());
            let got = files.read_plan().unwrap();
            assert!(
                got.as_ref() == Some(&first) || got.as_ref() == Some(&second),
                "{label}: {got:?}"
            );
            if ok {
                assert_eq!(got.as_ref(), Some(&second), "{label}: durable");
            }
            let mut files = files;
            files.write_plan(&third).unwrap();
            assert_eq!(files.read_plan().unwrap().as_ref(), Some(&third), "{label}");
        },
    );
}

#[test]
fn a_cut_first_plan_write_is_no_plan_or_the_plan() {
    let line = plan_line(Step::CopyNew, 0);
    sweep(
        |_| {},
        |files| files.write_plan(&line).is_ok(),
        |card, ok, label| {
            let got = UpdFiles::new(card.clone()).read_plan().unwrap();
            assert!(
                got.is_none() || got.as_ref() == Some(&line),
                "{label}: {got:?}"
            );
            if ok {
                assert_eq!(got.as_ref(), Some(&line), "{label}: durable");
            }
        },
    );
}

#[test]
fn a_torn_temp_beside_a_plan_is_ignored_and_a_torn_one_alone_is_no_plan() {
    let line = plan_line(Step::CopyNew, 0);
    let vfs = MemVfs::new();
    let files = UpdFiles::new(vfs.clone());
    // `failed:0.2.10` cut to `failed:0.2.1` is still a valid line: only the closing newline tells a whole one.
    let failed = Plan::new(
        Step::Done,
        Version::parse("0.2.0").unwrap(),
        [1; 32],
        Version::parse("0.1.0").unwrap(),
        NO_OLD,
    );
    let failed = Plan {
        outcome: nota_core::update::plan::Outcome::Failed(Version::parse("0.2.10").unwrap()),
        ..failed
    }
    .encode();
    let torn = &failed[..failed.len() - 2];
    assert!(
        Plan::decode(torn).is_ok(),
        "the premise: a shortened line decodes"
    );
    vfs.put(PLAN_TMP_PATH, torn);
    assert_eq!(files.read_plan().unwrap(), None);
    vfs.put(PLAN, &line);
    assert_eq!(files.read_plan().unwrap(), Some(line));
}

#[test]
fn a_whole_temp_without_a_plan_becomes_the_plan() {
    let line = plan_line(Step::CopyOld, 2);
    let vfs = MemVfs::new();
    vfs.put(PLAN_TMP_PATH, &line);
    let files = UpdFiles::new(vfs.clone());
    assert_eq!(files.read_plan().unwrap(), Some(line.clone()));
    assert_eq!(read(&vfs, PLAN), Some(line));
    assert_eq!(read(&vfs, PLAN_TMP_PATH), None);
}

#[test]
fn the_owners_file_moves_in_over_an_older_new_file() {
    let (fw, stale) = (bytes(4000, 15), bytes(3000, 16));
    sweep(
        |vfs| {
            vfs.put(FIRMWARE_PATH, &fw);
            vfs.put(NEW_BIN_PATH, &stale);
        },
        |files| files.adopt_firmware().is_ok(),
        |card, ok, label| {
            let new = card.contents(NEW_BIN_PATH);
            let owner = card.contents(FIRMWARE_PATH);
            assert!(
                new.as_ref() == Some(&fw) || owner.as_ref() == Some(&fw),
                "{label}: the owner's file is in one of the two places"
            );
            if ok {
                assert_eq!(new.as_ref(), Some(&fw), "{label}");
                assert_eq!(owner, None, "{label}: moved, not copied");
            }
            let mut files = UpdFiles::new(card.clone());
            if owner.is_some() {
                files.adopt_firmware().unwrap();
            }
            assert_eq!(card.contents(NEW_BIN_PATH).as_ref(), Some(&fw), "{label}");
        },
    );
}

#[test]
fn adopting_without_the_owners_file_is_an_error() {
    let (mut files, _vfs) = files();
    assert!(files.adopt_firmware().is_err());
}

#[test]
fn lengths_and_reads_follow_the_card() {
    let (mut files, vfs) = files();
    assert_eq!(files.len(File::New).unwrap(), None);
    let data = bytes(10_000, 17);
    vfs.put(NEW_BIN_PATH, &data);
    vfs.put(FIRMWARE_PATH, b"owner");
    assert_eq!(files.len(File::New).unwrap(), Some(10_000));
    assert_eq!(files.len(File::Firmware).unwrap(), Some(5));
    let mut buf = [0u8; 100];
    files.read_at(File::New, 9_900, &mut buf).unwrap();
    assert_eq!(buf[..], data[9_900..]);
    assert_eq!(
        files.read_at(File::New, 9_901, &mut buf),
        Err(CardError::Io)
    );
    assert_eq!(files.read_at(File::Old, 0, &mut buf), Err(CardError::Io));
    let view = files.source(Part::New).unwrap().unwrap();
    assert_eq!(view.len(), 10_000);
    assert_eq!(digest(&view).unwrap(), digest(&data[..]).unwrap());
    assert!(files.source(Part::Old).unwrap().is_none());
    files.remove(Part::New).unwrap();
    assert_eq!(files.len(File::New).unwrap(), None);
    assert_eq!(
        files.read_at(File::New, 0, &mut buf),
        Err(CardError::Io),
        "a removed file is not served from an open handle"
    );
}

#[test]
fn a_dead_card_is_not_present() {
    let (files, vfs) = files();
    assert!(files.present());
    vfs.cut_power();
    assert!(!files.present());
    assert_eq!(files.read_plan(), Err(CardError::NoCard));
    assert_eq!(files.len(File::New), Err(CardError::NoCard));
}

mod outside_bytes {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(128))]

        /// A `PLAN.TXT` or `PLAN.TMP` of any bytes: read back without a panic, at most one line's room, and `Plan::decode` judges it.
        #[test]
        fn any_plan_file_reads_back_without_a_panic(
            data in proptest::collection::vec(any::<u8>(), 0..3000),
            as_temp in any::<bool>(),
        ) {
            let vfs = MemVfs::new();
            vfs.put(if as_temp { PLAN_TMP_PATH } else { PLAN }, &data);
            let files = UpdFiles::new(vfs);
            let got = files.read_plan().unwrap();
            if let Some(got) = got {
                prop_assert!(got.len() <= MAX_LINE + 1);
                let _ = Plan::decode(&got);
            }
        }

        /// Any offset and length: `Ok` carries exactly the file's bytes, anything else is an error.
        #[test]
        fn any_read_is_exact_or_an_error(
            data in proptest::collection::vec(any::<u8>(), 0..2000),
            offset in 0u64..4000,
            len in 0usize..300,
        ) {
            let vfs = MemVfs::new();
            vfs.put(NEW_BIN_PATH, &data);
            let files = UpdFiles::new(vfs);
            let mut buf = vec![0u8; len];
            let got = files.read_at(File::New, offset, &mut buf);
            let end = offset as usize + len;
            if len == 0 {
                prop_assert_eq!(got, Ok(()));
            } else if end <= data.len() {
                prop_assert_eq!(got, Ok(()));
                prop_assert_eq!(&buf[..], &data[offset as usize..end]);
            } else {
                prop_assert_eq!(got, Err(CardError::Io));
            }
        }
    }
}

#[test]
fn an_oversize_plan_file_is_cut_to_a_refused_line() {
    let vfs = MemVfs::new();
    vfs.put(PLAN, &vec![b'a'; 200_000]);
    let got = UpdFiles::new(vfs).read_plan().unwrap().unwrap();
    assert_eq!(got.len(), MAX_LINE + 1);
    assert!(Plan::decode(&got).is_err());
}
