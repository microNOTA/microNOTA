// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The card wipe of the reset: everything below a
//! directory goes, files first and folders deepest first, and the card is never formatted.
//!
//! The wipe is **idempotent**: every folder is listed again until it is empty, so a listing that
//! grew meanwhile is handled, an entry that is already gone is not an error, and a run that
//! was cut short (a power cut at any removal) is finished by running it again.
//!
//! `wipe_tree` and `wipe_tree_counted` are the reset's card wipe: power-cut safe, never a format.

use std::io;

use crate::vfs::Vfs;

/// Folders nested deeper than this are counted as failed instead of followed (a FAT card has no
/// loops, but a damaged one can).
const DEPTH_MAX: usize = 12;

/// What a wipe did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WipeReport {
    pub files: u32,
    pub dirs: u32,
    /// Entries that could not be removed (a read-only file, a damaged folder): they are skipped,
    /// the rest is wiped.
    pub failed: u32,
}

/// Removes everything below `root` (`""` is the card's root, which itself stays) and `root`
/// itself when it is a folder. A missing `root` is success. The card going away (`NotConnected`)
/// or a listing that fails ends the wipe with that error; any other failure to remove an entry
/// is counted in the report.
pub fn wipe_tree<V: Vfs>(vfs: &mut V, root: &str) -> io::Result<WipeReport> {
    wipe_tree_counted(vfs, root, u32::MAX, &mut |_| {})
}

/// [`wipe_tree`] that calls `tick` with the running report after every `every` removed files, so
/// a screen can show that a wipe of thousands of files is alive (FatFs removes a file
/// in about 23 ms, so a full card of `P_CAPACITY` memos takes minutes).
pub fn wipe_tree_counted<V: Vfs>(
    vfs: &mut V,
    root: &str,
    every: u32,
    tick: &mut dyn FnMut(&WipeReport),
) -> io::Result<WipeReport> {
    let mut run = Run {
        report: WipeReport::default(),
        every: every.max(1),
        tick,
    };
    if !empty_dir(vfs, root, 0, &mut run)? {
        return Ok(run.report);
    }
    if !root.is_empty() && !remove_folder(vfs, root, &mut run.report)? {
        run.report.failed += 1;
    }
    Ok(run.report)
}

/// The report and the progress call of one wipe.
struct Run<'a> {
    report: WipeReport,
    every: u32,
    tick: &'a mut dyn FnMut(&WipeReport),
}

impl Run<'_> {
    fn file_removed(&mut self) {
        self.report.files += 1;
        if self.report.files % self.every == 0 {
            (self.tick)(&self.report);
        }
    }
}

fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_string()
    } else {
        format!("{dir}/{name}")
    }
}

fn card_gone(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::NotConnected
}

/// A removal that failed: skipped here (the entry stays in its listing and `empty_dir` counts it
/// when a whole pass removes nothing), except when the card is gone.
fn skipped(e: io::Error) -> io::Result<()> {
    if card_gone(&e) {
        return Err(e);
    }
    Ok(())
}

/// True when the folder is gone (removed now or never there).
fn remove_folder<V: Vfs>(vfs: &mut V, dir: &str, report: &mut WipeReport) -> io::Result<bool> {
    match vfs.remove_dir(dir) {
        Ok(()) => {
            report.dirs += 1;
            Ok(true)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(true),
        Err(e) => skipped(e).map(|()| false),
    }
}

/// Removes every entry of `dir`; true when `dir` is empty at the end (or was missing).
fn empty_dir<V: Vfs>(vfs: &mut V, dir: &str, depth: usize, run: &mut Run<'_>) -> io::Result<bool> {
    loop {
        let names = match vfs.list_names(dir) {
            Ok(names) => names,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(true),
            Err(e) => return Err(e),
        };
        if names.is_empty() {
            return Ok(true);
        }
        let before = (run.report.files, run.report.dirs);
        for name in &names {
            remove_entry(vfs, &join(dir, name), depth, run)?;
        }
        if before == (run.report.files, run.report.dirs) {
            // nothing came off in a whole pass: what is left cannot be removed
            run.report.failed += u32::try_from(names.len()).unwrap_or(u32::MAX);
            return Ok(false);
        }
    }
}

fn remove_entry<V: Vfs>(
    vfs: &mut V,
    path: &str,
    depth: usize,
    run: &mut Run<'_>,
) -> io::Result<()> {
    let is_dir = match vfs.stat(path) {
        Ok(stat) => stat.is_dir,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return skipped(e),
    };
    if !is_dir {
        return match vfs.remove(path) {
            Ok(()) => {
                run.file_removed();
                Ok(())
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => skipped(e),
        };
    }
    if depth < DEPTH_MAX && empty_dir(vfs, path, depth + 1, run)? {
        remove_folder(vfs, path, &mut run.report)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};

    use nota_core::UnixSecs;

    use super::*;
    use crate::memvfs::{MemVfs, Persistence};
    use crate::vfs::{FileStat, Vfs};

    /// A card with the layout of a used device and a few files that are not ours.
    fn used_card() -> MemVfs {
        let card = MemVfs::new();
        for path in [
            nota_core::card_path!("R0000001.WAV"),
            nota_core::card_path!("R0000002.WAV"),
            nota_core::card_path!("DATA/AGENDA.SNP"),
            nota_core::card_path!("DATA/AGENDA.JNL"),
            nota_core::card_path!("TX/R0000001.TXS"),
            nota_core::card_path!("ORG/R0000001.ORG"),
            nota_core::card_path!("LOG/X16_0001.LOG"),
            "NOTES.TXT",
            "MUSIC/A.MP3",
            "MUSIC/LIVE/B.MP3",
        ] {
            card.put(path, b"x");
        }
        for dir in [
            nota_core::card_path!("DATA"),
            nota_core::card_path!("TX"),
            nota_core::card_path!("ORG"),
            nota_core::card_path!("LOG"),
            "MUSIC/LIVE",
        ] {
            let mut vfs = card.clone();
            let _ = vfs.create_dir(dir);
        }
        card
    }

    fn is_empty(card: &MemVfs) -> bool {
        let snapshot = card.snapshot();
        snapshot.dirs.is_empty() && snapshot.files.is_empty()
    }

    #[test]
    fn the_whole_card_goes_and_the_root_stays() -> io::Result<()> {
        let mut card = used_card();
        let report = wipe_tree(&mut card, "")?;
        assert!(is_empty(&card), "{:?}", card.snapshot());
        assert_eq!((report.files, report.failed), (10, 0));
        assert_eq!(report.dirs, 7);
        assert_eq!(card.list_names("")?, Vec::<String>::new());
        Ok(())
    }

    #[test]
    fn a_folder_alone_leaves_the_rest_of_the_card() -> io::Result<()> {
        let mut card = used_card();
        let report = wipe_tree(&mut card, nota_core::card_root!())?;
        assert_eq!(report.failed, 0);
        let snapshot = card.snapshot();
        let names: Vec<&str> = snapshot.files.iter().map(|f| f.0.as_str()).collect();
        assert_eq!(names, ["MUSIC/A.MP3", "MUSIC/LIVE/B.MP3", "NOTES.TXT"]);
        assert!(!snapshot
            .dirs
            .iter()
            .any(|d| d.starts_with(nota_core::card_root!())));
        Ok(())
    }

    #[test]
    fn the_progress_call_comes_every_n_files_with_the_running_count() -> io::Result<()> {
        let mut card = used_card();
        let mut seen = Vec::new();
        let report = wipe_tree_counted(&mut card, "", 4, &mut |r| seen.push(r.files))?;
        assert_eq!(
            seen,
            [4, 8],
            "ten files, a call at the fourth and the eighth"
        );
        assert_eq!(report.files, 10);
        Ok(())
    }

    #[test]
    fn a_missing_folder_and_an_empty_card_are_success() -> io::Result<()> {
        let mut card = MemVfs::new();
        assert_eq!(
            wipe_tree(&mut card, nota_core::card_root!())?,
            WipeReport::default()
        );
        assert_eq!(wipe_tree(&mut card, "")?, WipeReport::default());
        Ok(())
    }

    #[test]
    fn a_power_cut_at_every_removal_is_finished_by_the_next_run() -> io::Result<()> {
        let total = {
            let mut card = used_card();
            let before = card.events();
            wipe_tree(&mut card, "")?;
            card.events() - before
        };
        assert!(total >= 17, "{total}");
        for cut in 0..=total {
            for keep in [Persistence::Synced, Persistence::Written] {
                let mut card = used_card();
                card.cut_power_after(cut, false);
                let first = wipe_tree(&mut card, "");
                assert_eq!(first.is_err(), cut < total, "cut after {cut}");
                let mut again = card.reboot(keep);
                let second = wipe_tree(&mut again, "")?;
                assert_eq!(second.failed, 0, "cut after {cut}");
                assert!(is_empty(&again), "cut after {cut}: {:?}", again.snapshot());
            }
        }
        Ok(())
    }

    #[test]
    fn a_cut_wipe_of_one_folder_touches_nothing_outside_it() -> io::Result<()> {
        let keep = {
            let mut card = used_card();
            wipe_tree(&mut card, nota_core::card_root!())?;
            card.snapshot()
        };
        let mut card = used_card();
        card.cut_power_after(6, false);
        assert!(wipe_tree(&mut card, nota_core::card_root!()).is_err());
        let mut again = card.reboot(Persistence::Written);
        wipe_tree(&mut again, nota_core::card_root!())?;
        assert_eq!(again.snapshot(), keep);
        Ok(())
    }

    /// A card that refuses to remove one name and adds a file when the first removal happens.
    struct Stubborn {
        inner: MemVfs,
        refuse: &'static str,
        grow_with: Option<&'static str>,
    }

    impl Vfs for Stubborn {
        type File = <MemVfs as Vfs>::File;

        fn list_names(&mut self, dir: &str) -> io::Result<Vec<String>> {
            self.inner.list_names(dir)
        }
        fn stat(&mut self, path: &str) -> io::Result<FileStat> {
            self.inner.stat(path)
        }
        fn create_dir(&mut self, dir: &str) -> io::Result<()> {
            self.inner.create_dir(dir)
        }
        fn create_new(&mut self, path: &str) -> io::Result<Self::File> {
            self.inner.create_new(path)
        }
        fn open_read(&mut self, path: &str) -> io::Result<Self::File> {
            self.inner.open_read(path)
        }
        fn open_rw(&mut self, path: &str) -> io::Result<Self::File> {
            self.inner.open_rw(path)
        }
        fn remove(&mut self, path: &str) -> io::Result<()> {
            if let Some(path) = self.grow_with.take() {
                self.inner.put(path, b"late");
            }
            if path.ends_with(self.refuse) {
                return Err(io::Error::from(io::ErrorKind::PermissionDenied));
            }
            self.inner.remove(path)
        }
        fn remove_dir(&mut self, dir: &str) -> io::Result<()> {
            self.inner.remove_dir(dir)
        }
        fn rename(&mut self, from: &str, to: &str) -> io::Result<()> {
            self.inner.rename(from, to)
        }
        fn set_modified(&mut self, path: &str, t: UnixSecs) -> io::Result<()> {
            self.inner.set_modified(path, t)
        }
    }

    #[test]
    fn an_entry_that_cannot_go_is_counted_and_the_rest_is_wiped() -> io::Result<()> {
        let mut card = Stubborn {
            inner: used_card(),
            refuse: "NOTES.TXT",
            grow_with: None,
        };
        let report = wipe_tree(&mut card, "")?;
        assert_eq!(report.failed, 1);
        let snapshot = card.inner.snapshot();
        let names: Vec<&str> = snapshot.files.iter().map(|f| f.0.as_str()).collect();
        assert_eq!(names, ["NOTES.TXT"]);
        Ok(())
    }

    #[test]
    fn a_folder_that_grows_during_the_wipe_is_listed_again() -> io::Result<()> {
        let mut card = Stubborn {
            inner: used_card(),
            refuse: "no such name",
            grow_with: Some(nota_core::card_path!("LATE.TXT")),
        };
        let report = wipe_tree(&mut card, "")?;
        assert_eq!(report.failed, 0);
        assert!(is_empty(&card.inner), "{:?}", card.inner.snapshot());
        Ok(())
    }

    #[test]
    fn a_dead_card_is_an_error_not_a_count() {
        let mut card = used_card();
        card.cut_power();
        let err = wipe_tree(&mut card, "").expect_err("dead card");
        assert_eq!(err.kind(), io::ErrorKind::NotConnected);
    }

    #[test]
    fn files_written_by_the_card_api_are_wiped_too() -> io::Result<()> {
        let mut card = MemVfs::new();
        card.create_dir(nota_core::card_root!())?;
        let mut file = card.create_new(nota_core::card_path!("A.WAV"))?;
        file.write_all(b"data")?;
        drop(file);
        let mut read = String::new();
        card.open_read(nota_core::card_path!("A.WAV"))?
            .read_to_string(&mut read)?;
        wipe_tree(&mut card, "")?;
        assert!(is_empty(&card));
        Ok(())
    }
}
