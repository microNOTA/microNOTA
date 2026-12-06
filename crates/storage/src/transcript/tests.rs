// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

use std::io::{Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use nota_core::transcribe::state::{derive, MemoState, Reason, StoredState};
use nota_core::UnixSecs;

use super::*;
use crate::fault::FaultVfs;
use crate::memvfs::{MemFile, MemVfs, Persistence};
use crate::test_support::{id, TempCard};

const WAV: [u8; 100] = [0; 100];

fn stored(state: StoredState) -> Stored {
    Stored::new(state, Some(UnixSecs::new(1_760_000_000)), "gpt-transcribe")
}

fn card_with(ids: &[u32]) -> MemVfs {
    let card = MemVfs::new();
    for &n in ids {
        card.put(&format!("{}/R{n:07}.WAV", nota_core::card_root!()), &WAV);
    }
    card
}

fn library(card: &MemVfs) -> io::Result<Library<MemVfs>> {
    let mut lib = Library::new(card.clone());
    lib.scan()?;
    Ok(lib)
}

fn entries(card: &MemVfs) -> io::Result<Vec<Entry>> {
    scan(&mut library(card)?)
}

fn names(card: &mut MemVfs, dir: &str) -> io::Result<Vec<String>> {
    let mut names = card.list_names(dir)?;
    names.sort();
    Ok(names)
}

#[test]
fn the_three_files_share_the_recordings_base_name() {
    assert_eq!(
        transcript_path(id(123)),
        nota_core::card_path!("R0000123.TXT")
    );
    assert_eq!(temp_path(id(123)), nota_core::card_path!("R0000123.TMP"));
    assert_eq!(
        state_path(id(123)),
        nota_core::card_path!("TX/R0000123.TXS")
    );
    assert_eq!(
        state_temp_path(id(123)),
        nota_core::card_path!("TX/R0000123.TMP")
    );
}

#[test]
fn a_transcript_is_written_whole_with_lf_line_ends_and_leaves_no_temp_file() -> io::Result<()> {
    let mut card = card_with(&[7]);
    write_transcript(&mut card, id(7), "Grüße.\r\n\r\nZweiter Teil.\n")?;
    assert_eq!(
        card.contents(nota_core::card_path!("R0000007.TXT"))
            .as_deref(),
        Some("Grüße.\n\nZweiter Teil.\n".as_bytes())
    );
    assert_eq!(
        card.synced_contents(nota_core::card_path!("R0000007.TXT")),
        card.contents(nota_core::card_path!("R0000007.TXT")),
        "durable before the name appears"
    );
    assert_eq!(
        names(&mut card, nota_core::card_root!())?,
        ["R0000007.TXT", "R0000007.WAV"],
        "next to the recording, no temp file"
    );
    Ok(())
}

#[test]
fn an_empty_transcript_is_refused_and_writes_nothing() {
    let mut card = card_with(&[7]);
    let before = card.snapshot();
    let err = write_transcript(&mut card, id(7), "").unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
    assert_eq!(card.snapshot(), before, "no file for no speech");
}

#[test]
fn a_second_write_replaces_the_first_and_a_leftover_temp_file_is_removed() -> io::Result<()> {
    let mut card = card_with(&[7]);
    card.put(nota_core::card_path!("R0000007.TMP"), b"half");
    write_transcript(&mut card, id(7), "first")?;
    write_transcript(&mut card, id(7), "second")?;
    assert_eq!(
        card.contents(nota_core::card_path!("R0000007.TXT"))
            .as_deref(),
        Some(&b"second"[..])
    );
    assert_eq!(card.contents(nota_core::card_path!("R0000007.TMP")), None);
    Ok(())
}

#[test]
fn a_state_line_is_written_with_its_folder_and_replaced_by_the_next() -> io::Result<()> {
    let mut card = card_with(&[7]);
    write_state(&mut card, id(7), &stored(StoredState::Queued))?;
    assert_eq!(
        card.contents(nota_core::card_path!("TX/R0000007.TXS"))
            .as_deref(),
        Some(&b"1|Q|1760000000|gpt-transcribe|\n"[..])
    );
    write_state(&mut card, id(7), &stored(StoredState::NoSpeech))?;
    assert_eq!(
        card.contents(nota_core::card_path!("TX/R0000007.TXS"))
            .as_deref(),
        Some(&b"1|N|1760000000|gpt-transcribe|\n"[..])
    );
    assert_eq!(
        names(&mut card, nota_core::card_path!("TX"))?,
        ["R0000007.TXS"]
    );
    let reason = Reason::service("rate_limit_exceeded");
    write_state(&mut card, id(7), &stored(StoredState::Failed(reason)))?;
    let entries = entries(&card)?;
    assert_eq!(
        entries[0].state_file,
        StateFile::Present(stored(StoredState::Failed(reason)))
    );
    Ok(())
}

#[test]
fn a_state_line_needs_the_recordings_folder() {
    let mut card = MemVfs::new();
    let err = write_state(&mut card, id(7), &stored(StoredState::Queued)).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::NotFound);
}

#[test]
fn remove_all_takes_the_three_files_and_nothing_else() -> io::Result<()> {
    let mut card = card_with(&[7, 8]);
    for n in [7, 8] {
        write_transcript(&mut card, id(n), "text")?;
        write_state(&mut card, id(n), &stored(StoredState::Done))?;
    }
    card.put(nota_core::card_path!("R0000007.TMP"), b"x");
    card.put(nota_core::card_path!("TX/R0000007.TMP"), b"x");
    remove_all(&mut card, id(7))?;
    assert_eq!(
        names(&mut card, nota_core::card_root!())?,
        ["R0000007.WAV", "R0000008.TXT", "R0000008.WAV", "TX"]
    );
    assert_eq!(
        names(&mut card, nota_core::card_path!("TX"))?,
        ["R0000008.TXS"]
    );
    remove_all(&mut card, id(7))?;
    Ok(())
}

#[test]
fn remove_all_tries_every_file_and_reports_the_first_error() -> io::Result<()> {
    let card = TempCard::new("tx-remove")?;
    let mut vfs = FaultVfs::new(card.vfs());
    let mut inner = card.vfs();
    inner.create_dir(nota_core::card_root!())?;
    inner.create_dir(nota_core::card_path!("TX"))?;
    inner.create_new(nota_core::card_path!("TX/R0000007.TXS"))?;
    inner.create_new(nota_core::card_path!("R0000007.TXT"))?;
    vfs.control().vanish();
    assert!(remove_all(&mut vfs, id(7)).is_err());
    vfs.control().clear();
    remove_all(&mut vfs, id(7))?;
    assert!(inner.list_names(nota_core::card_path!("TX"))?.is_empty());
    Ok(())
}

#[test]
fn the_preview_is_the_start_of_the_text_in_whole_characters() -> io::Result<()> {
    let mut card = card_with(&[7]);
    write_transcript(&mut card, id(7), "äöü abc")?;
    // "äöü" is six bytes: a limit inside the third letter drops it.
    let cut = read_preview(&mut card, id(7), 5)?;
    assert_eq!(
        cut,
        Excerpt {
            text: "äö".into(),
            cut: true
        }
    );
    let cut = read_preview(&mut card, id(7), 6)?;
    assert_eq!(
        cut,
        Excerpt {
            text: "äöü".into(),
            cut: true
        }
    );
    let all = read_preview(&mut card, id(7), 10)?;
    assert_eq!(
        all,
        Excerpt {
            text: "äöü abc".into(),
            cut: false
        }
    );
    let more = read_preview(&mut card, id(7), 512)?;
    assert_eq!(more, all);
    assert_eq!(
        read_preview(&mut card, id(8), 512).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
    Ok(())
}

#[test]
fn a_preview_of_bytes_that_are_not_utf8_shows_replacement_characters() -> io::Result<()> {
    let mut card = card_with(&[7]);
    card.put(nota_core::card_path!("R0000007.TXT"), b"ab\xFFcd");
    assert_eq!(read_preview(&mut card, id(7), 512)?.text, "ab\u{FFFD}cd");
    assert_eq!(read_transcript(&mut card, id(7))?, "ab\u{FFFD}cd");
    Ok(())
}

#[test]
fn the_page_reads_the_whole_transcript_up_to_its_limit() -> io::Result<()> {
    let mut card = card_with(&[7]);
    let text = "wort ".repeat(10_000);
    write_transcript(&mut card, id(7), &text)?;
    assert_eq!(read_transcript(&mut card, id(7))?, text);
    card.put(
        nota_core::card_path!("R0000007.TXT"),
        &vec![b'x'; usize::try_from(TRANSCRIPT_READ_MAX).unwrap_or(0) + 1],
    );
    assert_eq!(
        read_transcript(&mut card, id(7)).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert_eq!(
        read_transcript(&mut card, id(8)).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
    Ok(())
}

#[test]
fn the_library_scan_notes_transcripts_and_leftovers_but_lists_only_recordings() -> io::Result<()> {
    let card = card_with(&[3, 5, 9]);
    card.put(nota_core::card_path!("R0000005.TXT"), b"text");
    card.put(nota_core::card_path!("r0000009.txt"), b"text");
    card.put(
        nota_core::card_path!("R0000002.TXT"),
        b"a transcript whose recording is gone",
    );
    card.put(nota_core::card_path!("R0000004.TXT"), b"");
    card.put(nota_core::card_path!("R0000003.TMP"), b"half");
    card.put(nota_core::card_path!("NOTES.TXT"), b"mine");
    card.put(nota_core::card_path!("R000005.TXT"), b"short number");
    let lib = library(&card)?;
    let ids: Vec<u32> = lib.ids().iter().map(|i| i.number()).collect();
    assert_eq!(ids, [9, 5, 3]);
    let with: Vec<u32> = lib.transcript_ids().iter().map(|i| i.number()).collect();
    assert_eq!(with, [9, 5, 2], "an empty file is no transcript");
    assert!(lib.has_transcript(id(5)) && !lib.has_transcript(id(3)));
    assert!(!lib.has_transcript(id(4)));
    assert_eq!(lib.temp_ids(), [id(3)]);
    assert_eq!(lib.next_id(), Some(id(10)));
    Ok(())
}

#[test]
fn the_scan_reports_each_memo_with_a_transcript_or_a_state_line() -> io::Result<()> {
    let mut card = card_with(&[1, 2, 3, 4, 5, 6]);
    write_state(&mut card, id(1), &stored(StoredState::Queued))?;
    let reason = Reason::service("insufficient_quota");
    write_state(&mut card, id(2), &stored(StoredState::Failed(reason)))?;
    write_transcript(&mut card, id(3), "done text")?;
    write_state(&mut card, id(3), &stored(StoredState::Done))?;
    write_transcript(&mut card, id(4), "no state line")?;
    card.put(nota_core::card_path!("TX/R0000005.TXS"), b"garbage");
    card.put(nota_core::card_path!("TX/R0000099.TXS"), b"1|Q|0||\n");
    card.put(nota_core::card_path!("R0000098.TXT"), b"recording is gone");
    let found: Vec<(u32, MemoState)> = entries(&card)?
        .iter()
        .map(|e| (e.id.number(), derive(&e.state_file, e.has_transcript)))
        .collect();
    assert_eq!(
        found,
        [
            (5, MemoState::Queued),
            (4, MemoState::Done),
            (3, MemoState::Done),
            (2, MemoState::Failed(reason)),
            (1, MemoState::Queued),
        ],
        "newest first; memo 6 has nothing, 98 and 99 have no recording"
    );
    Ok(())
}

#[test]
fn a_scan_of_many_memos_lists_each_once_newest_first() -> io::Result<()> {
    let numbers: Vec<u32> = (1..=30).collect();
    let mut card = card_with(&numbers);
    for &n in &numbers {
        write_state(&mut card, id(n), &stored(StoredState::Queued))?;
        if n % 2 == 1 {
            write_transcript(&mut card, id(n), "words")?;
        }
    }
    let found: Vec<u32> = entries(&card)?.iter().map(|e| e.id.number()).collect();
    let newest_first: Vec<u32> = numbers.iter().rev().copied().collect();
    assert_eq!(found, newest_first, "a memo with both files is listed once");
    Ok(())
}

#[test]
fn a_transcript_wins_and_its_state_line_is_not_even_read() -> io::Result<()> {
    let mut card = card_with(&[3]);
    write_transcript(&mut card, id(3), "text")?;
    card.put(nota_core::card_path!("TX/R0000003.TXS"), b"garbage");
    let found = entries(&card)?;
    assert_eq!(found.len(), 1);
    assert!(found[0].has_transcript);
    assert_eq!(found[0].state_file, StateFile::Absent);
    Ok(())
}

#[test]
fn a_long_or_non_utf8_state_file_is_damaged_and_the_memo_is_queued() -> io::Result<()> {
    let card = card_with(&[1, 2]);
    card.put(nota_core::card_path!("TX/R0000001.TXS"), &[b'Q'; 4000]);
    card.put(nota_core::card_path!("TX/R0000002.TXS"), b"1|Q|0|\xFF|\n");
    for e in entries(&card)? {
        assert_eq!(e.state_file, StateFile::Damaged);
        assert_eq!(derive(&e.state_file, false), MemoState::Queued);
    }
    Ok(())
}

#[test]
fn without_the_state_folder_nothing_is_marked() -> io::Result<()> {
    let card = card_with(&[1, 2]);
    assert!(entries(&card)?.is_empty());
    Ok(())
}

#[test]
fn the_scan_removes_leftover_transcript_temp_files() -> io::Result<()> {
    let mut card = card_with(&[1, 2]);
    card.put(nota_core::card_path!("R0000001.TMP"), b"half a transcript");
    write_state(&mut card, id(1), &stored(StoredState::Queued))?;
    let found = entries(&card)?;
    assert_eq!(found.len(), 1);
    assert_eq!(card.contents(nota_core::card_path!("R0000001.TMP")), None);
    assert!(card
        .contents(nota_core::card_path!("R0000001.TXT"))
        .is_none());
    Ok(())
}

#[test]
fn the_scan_promotes_a_complete_state_temp_file_whose_state_line_is_missing() -> io::Result<()> {
    let mut card = card_with(&[1, 2, 3, 4]);
    let failed = stored(StoredState::NoSpeech);
    card.put(
        nota_core::card_path!("TX/R0000001.TMP"),
        format!("{}\n", failed.print()).as_bytes(),
    );
    card.put(nota_core::card_path!("TX/R0000002.TMP"), b"1|N|17");
    write_state(&mut card, id(3), &stored(StoredState::Queued))?;
    card.put(
        nota_core::card_path!("TX/R0000003.TMP"),
        format!("{}\n", failed.print()).as_bytes(),
    );
    card.put(nota_core::card_path!("TX/R0000004.TMP"), b"");
    let found: Vec<(u32, StateFile)> = entries(&card)?
        .into_iter()
        .map(|e| (e.id.number(), e.state_file))
        .collect();
    assert_eq!(
        found,
        [
            (3, StateFile::Present(stored(StoredState::Queued))),
            (1, StateFile::Present(failed)),
        ],
        "1 promoted; 2 cut short and 4 empty removed; 3 keeps the line that is there"
    );
    assert_eq!(
        names(&mut card, nota_core::card_path!("TX"))?,
        ["R0000001.TXS", "R0000003.TXS"]
    );
    Ok(())
}

#[test]
fn a_failed_rename_keeps_the_complete_temp_file_for_the_scan() -> io::Result<()> {
    let card = TempCard::new("tx-rename-fails")?;
    let mut setup = card.vfs();
    setup.create_dir(nota_core::card_root!())?;
    setup
        .create_new(nota_core::card_path!("R0000007.WAV"))?
        .write_all(&WAV)?;
    let mut vfs = FaultVfs::new(card.vfs());
    write_state(&mut vfs, id(7), &stored(StoredState::Queued))?;
    // The next state line writes once and renames once: the rename is the second write.
    vfs.control().fail_nth_write(2);
    let new = stored(StoredState::NoSpeech);
    assert!(write_state(&mut vfs, id(7), &new).is_err());
    assert!(setup.stat(nota_core::card_path!("TX/R0000007.TMP")).is_ok());
    assert!(setup
        .stat(nota_core::card_path!("TX/R0000007.TXS"))
        .is_err());
    let mut lib = Library::new(card.vfs());
    lib.scan()?;
    let found = scan(&mut lib)?;
    assert_eq!(found[0].state_file, StateFile::Present(new));
    Ok(())
}

#[test]
fn a_failed_temp_write_removes_the_temp_file_and_keeps_the_old_state() -> io::Result<()> {
    let card = TempCard::new("tx-write-fails")?;
    let mut setup = card.vfs();
    setup.create_dir(nota_core::card_root!())?;
    let mut vfs = FaultVfs::new(card.vfs());
    write_state(&mut vfs, id(7), &stored(StoredState::Queued))?;
    vfs.control().fail_nth_write(1);
    assert!(write_state(&mut vfs, id(7), &stored(StoredState::NoSpeech)).is_err());
    assert_eq!(
        setup.list_names(nota_core::card_path!("TX"))?,
        ["R0000007.TXS"]
    );
    let mut line = String::new();
    setup
        .open_read(nota_core::card_path!("TX/R0000007.TXS"))?
        .read_to_string(&mut line)?;
    assert_eq!(line, "1|Q|1760000000|gpt-transcribe|\n");
    Ok(())
}

/// A card that, like FatFs, corrupts a file that is renamed or removed while a handle is open.
struct StrictVfs {
    inner: MemVfs,
    open: Arc<AtomicUsize>,
}

struct StrictFile {
    inner: MemFile,
    open: Arc<AtomicUsize>,
}

impl Drop for StrictFile {
    fn drop(&mut self) {
        self.open.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Read for StrictFile {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.inner.read(buf)
    }
}

impl Write for StrictFile {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.inner.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

impl Seek for StrictFile {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.inner.seek(pos)
    }
}

impl FileOps for StrictFile {
    fn sync(&mut self) -> io::Result<()> {
        self.inner.sync()
    }
}

impl StrictVfs {
    fn closed(&self, what: &str) -> io::Result<()> {
        if self.open.load(Ordering::SeqCst) > 0 {
            Err(io::Error::other(format!("{what} with a file open")))
        } else {
            Ok(())
        }
    }

    fn wrap(&self, inner: MemFile) -> StrictFile {
        self.open.fetch_add(1, Ordering::SeqCst);
        StrictFile {
            inner,
            open: Arc::clone(&self.open),
        }
    }
}

impl Vfs for StrictVfs {
    type File = StrictFile;

    fn list_names(&mut self, dir: &str) -> io::Result<Vec<String>> {
        self.inner.list_names(dir)
    }
    fn stat(&mut self, path: &str) -> io::Result<crate::vfs::FileStat> {
        self.inner.stat(path)
    }
    fn create_dir(&mut self, dir: &str) -> io::Result<()> {
        self.inner.create_dir(dir)
    }
    fn create_new(&mut self, path: &str) -> io::Result<StrictFile> {
        self.inner.create_new(path).map(|f| self.wrap(f))
    }
    fn open_read(&mut self, path: &str) -> io::Result<StrictFile> {
        self.inner.open_read(path).map(|f| self.wrap(f))
    }
    fn open_rw(&mut self, path: &str) -> io::Result<StrictFile> {
        self.inner.open_rw(path).map(|f| self.wrap(f))
    }
    fn remove(&mut self, path: &str) -> io::Result<()> {
        self.closed("remove")?;
        self.inner.remove(path)
    }
    fn rename(&mut self, from: &str, to: &str) -> io::Result<()> {
        self.closed("rename")?;
        self.inner.rename(from, to)
    }
    fn set_modified(&mut self, path: &str, t: UnixSecs) -> io::Result<()> {
        self.inner.set_modified(path, t)
    }
}

#[test]
fn no_file_is_open_while_a_file_is_renamed_or_removed() -> io::Result<()> {
    let mut vfs = StrictVfs {
        inner: card_with(&[7]),
        open: Arc::new(AtomicUsize::new(0)),
    };
    for text in ["first", "second"] {
        write_transcript(&mut vfs, id(7), text)?;
    }
    write_state(&mut vfs, id(7), &stored(StoredState::Queued))?;
    write_state(&mut vfs, id(7), &stored(StoredState::Done))?;
    read_preview(&mut vfs, id(7), 512)?;
    remove_all(&mut vfs, id(7))?;
    assert_eq!(vfs.open.load(Ordering::SeqCst), 0);
    Ok(())
}

/// What a memo may look like after a power loss, for one sequence of writes.
struct Sweep {
    /// The card before the sequence.
    before: MemVfs,
    /// Runs the sequence (errors are the power cut).
    run: fn(&mut MemVfs),
    /// The states a restart may derive.
    allowed: Vec<MemoState>,
    /// The transcript, if one may exist.
    text: Option<&'static str>,
}

/// Cuts the power after every number of state changes, with and without torn writes, reboots with
/// what was synced and with everything written, and checks the invariant. Returns the states seen.
fn sweep(case: &Sweep) -> io::Result<Vec<MemoState>> {
    let mut seen = Vec::new();
    for torn in [false, true] {
        for cut in 0.. {
            let mut card = case.before.reboot(Persistence::Written);
            card.cut_power_after(cut, torn);
            (case.run)(&mut card);
            let finished = !card.is_dead();
            for keep in [Persistence::Synced, Persistence::Written] {
                let after = card.reboot(keep);
                let first = entries(&after)?;
                let second = entries(&after)?;
                assert_eq!(first, second, "the scan is idempotent (cut {cut})");
                let state = first.first().map_or(MemoState::NotQueued, |e| {
                    derive(&e.state_file, e.has_transcript)
                });
                assert!(
                    case.allowed.contains(&state),
                    "cut {cut} torn {torn} {keep:?}: {state:?}"
                );
                let text = after.contents(nota_core::card_path!("R0000007.TXT"));
                match (text, case.text) {
                    (Some(found), Some(whole)) => assert_eq!(found, whole.as_bytes(), "cut {cut}"),
                    (Some(_), None) => panic!("a transcript appeared at cut {cut}"),
                    (None, _) => assert_ne!(state, MemoState::Done, "cut {cut}"),
                }
                let mut after = after;
                let left = after.list_names(nota_core::card_root!())?;
                assert!(left.iter().all(|n| !n.ends_with(".TMP")), "{left:?}");
                if !seen.contains(&state) {
                    seen.push(state);
                }
            }
            if finished {
                break;
            }
        }
    }
    Ok(seen)
}

fn run_transcript(card: &mut MemVfs) {
    if write_transcript(card, id(7), "Erster Satz.\n\nZweiter Satz.").is_ok() {
        let _ = write_state(card, id(7), &stored(StoredState::Done));
    }
}

fn run_failed(card: &mut MemVfs) {
    let reason = Reason::service("insufficient_quota");
    let _ = write_state(card, id(7), &stored(StoredState::Failed(reason)));
}

fn run_no_speech(card: &mut MemVfs) {
    let _ = write_state(card, id(7), &stored(StoredState::NoSpeech));
}

fn run_queue(card: &mut MemVfs) {
    let _ = write_state(card, id(7), &stored(StoredState::Queued));
}

fn queued_card() -> io::Result<MemVfs> {
    let mut card = card_with(&[7]);
    write_state(&mut card, id(7), &stored(StoredState::Queued))?;
    Ok(card)
}

#[test]
fn a_power_loss_during_the_transcript_and_its_state_leaves_queued_or_done() -> io::Result<()> {
    let seen = sweep(&Sweep {
        before: queued_card()?,
        run: run_transcript,
        allowed: vec![MemoState::Queued, MemoState::Done],
        text: Some("Erster Satz.\n\nZweiter Satz."),
    })?;
    assert!(seen.contains(&MemoState::Queued) && seen.contains(&MemoState::Done));
    Ok(())
}

#[test]
fn a_power_loss_while_the_state_line_is_replaced_never_loses_the_memo() -> io::Result<()> {
    let reason = Reason::service("insufficient_quota");
    for (run, outcome) in [
        (run_failed as fn(&mut MemVfs), MemoState::Failed(reason)),
        (run_no_speech, MemoState::NoSpeech),
    ] {
        let seen = sweep(&Sweep {
            before: queued_card()?,
            run,
            allowed: vec![MemoState::Queued, outcome],
            text: None,
        })?;
        assert!(seen.contains(&MemoState::Queued) && seen.contains(&outcome));
    }
    Ok(())
}

#[test]
fn a_power_loss_while_the_first_state_line_is_written_leaves_none_or_queued() -> io::Result<()> {
    let seen = sweep(&Sweep {
        before: card_with(&[7]),
        run: run_queue,
        allowed: vec![MemoState::NotQueued, MemoState::Queued],
        text: None,
    })?;
    assert!(seen.contains(&MemoState::NotQueued) && seen.contains(&MemoState::Queued));
    Ok(())
}

#[test]
fn a_power_loss_after_a_leftover_temp_file_still_ends_clean() -> io::Result<()> {
    let before = queued_card()?;
    before.put(
        nota_core::card_path!("R0000007.TMP"),
        b"half of an old transcript",
    );
    before.put(nota_core::card_path!("TX/R0000007.TMP"), b"1|N|1");
    sweep(&Sweep {
        before,
        run: run_transcript,
        allowed: vec![MemoState::Queued, MemoState::Done],
        text: Some("Erster Satz.\n\nZweiter Satz."),
    })?;
    Ok(())
}

#[test]
fn the_stored_line_gives_its_time_and_model_and_nothing_when_missing_or_damaged() -> io::Result<()>
{
    let mut card = card_with(&[1, 2, 3]);
    write_state(&mut card, id(1), &stored(StoredState::Done))?;
    card.put(
        nota_core::card_path!("TX/R0000002.TXS"),
        b"not a state line",
    );
    let found = read_stored(&mut card, id(1))?.map(|s| (s.at(), s.model().to_string()));
    assert_eq!(
        found,
        Some((
            Some(UnixSecs::new(1_760_000_000)),
            "gpt-transcribe".to_string()
        ))
    );
    assert!(read_stored(&mut card, id(2))?.is_none(), "damaged");
    assert!(read_stored(&mut card, id(3))?.is_none(), "missing");
    Ok(())
}

#[test]
fn the_view_reads_the_text_and_closes_a_cut_one_with_an_ellipsis() {
    let mut card = card_with(&[7]);
    write_transcript(&mut card, id(7), "äöü abc def").unwrap();
    let whole = read_view(&mut card, id(7), 512).unwrap();
    assert_eq!(whole.as_str(), "äöü abc def");
    // the limit falls on the space after "abc": the space goes, the ellipsis follows the word
    let cut = read_view(&mut card, id(7), 10).unwrap();
    assert_eq!(cut.as_str(), "äöü abc\u{2026}");
    // inside the second letter of "äöü": whole characters only
    assert_eq!(
        read_view(&mut card, id(7), 3).unwrap().as_str(),
        "ä\u{2026}"
    );
    // exactly as long as the limit (14 bytes): nothing is cut, no ellipsis
    assert_eq!(
        read_view(&mut card, id(7), 14).unwrap().as_str(),
        "äöü abc def"
    );
}

#[test]
fn the_view_of_a_transcript_above_the_limit_keeps_the_first_part() {
    let mut card = card_with(&[7]);
    let text = "wort ".repeat(40_000);
    write_transcript(&mut card, id(7), &text).unwrap();
    let max = nota_core::params::K_TRANSCRIPT_VIEW_MAX.get();
    let view = read_view(&mut card, id(7), max).unwrap();
    assert!(view.len() as u64 <= max + 3);
    // the limit falls inside a word: the part of it that was read, then the ellipsis
    assert!(
        view.as_str().ends_with("wo\u{2026}"),
        "{}",
        &view.as_str()[view.len() - 8..]
    );
    assert!(text.starts_with(view.as_str().trim_end_matches('\u{2026}')));
}

#[test]
fn the_view_tells_a_missing_file_from_a_card_that_fails() {
    let inner = card_with(&[7]);
    let mut card = FaultVfs::new(inner.clone());
    assert_eq!(
        read_view(&mut card, id(8), 512).unwrap_err(),
        TranscriptError::Missing
    );
    let mut plain = inner;
    write_transcript(&mut plain, id(7), "abc").unwrap();
    card.control().vanish();
    assert_eq!(
        read_view(&mut card, id(7), 512).unwrap_err(),
        TranscriptError::Card
    );
}

#[test]
fn the_scan_carries_a_count_and_a_set_aside_memo_from_the_card_to_the_queue() -> io::Result<()> {
    use nota_core::transcribe::answer::{Class, NetKind};
    let mut card = card_with(&[1, 2, 3]);
    write_state(&mut card, id(1), &stored(StoredState::queued(2)))?;
    let reason = Reason::Transient(Class::Net(NetKind::Timeout));
    write_state(&mut card, id(2), &stored(StoredState::SetAside(reason)))?;
    write_state(&mut card, id(3), &stored(StoredState::Queued))?;
    let found = entries(&card)?;
    let seen: Vec<(u32, MemoState, u8)> = found
        .iter()
        .map(|e| {
            (
                e.id.number(),
                derive(&e.state_file, e.has_transcript),
                e.fails(),
            )
        })
        .collect();
    assert_eq!(
        seen,
        [
            (3, MemoState::Queued, 0),
            (2, MemoState::SetAside(reason), 0),
            (1, MemoState::Queued, 2),
        ]
    );
    Ok(())
}
