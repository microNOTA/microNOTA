// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The run log of a device check: one `<TAG>_<NNNN>.LOG` file per run, never
//! overwritten, written in sections that are flushed and synced, ending with `RESULT key=value`
//! lines for machine reading.
//!
//! Text is buffered in memory; only [`RunLog::flush`] and [`RunLog::finish`] touch the card, so
//! the caller chooses a moment outside any real-time work. A failed write keeps the text, so the
//! caller can print it on the serial console as the fallback.

use std::fmt::{self, Display, Write as _};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

/// Longest tag: `TAG_NNNN.LOG` must stay a FAT 8.3 name (the card is built without long names).
pub const MAX_TAG_LEN: usize = 3;
const EXTENSION: &str = "LOG";
const MAX_NUMBER: u32 = 9999;
/// Attempts when another writer takes the number between the scan and the creation.
const CREATE_ATTEMPTS: u32 = 5;

/// `TAG_NNNN.LOG`.
pub fn file_name(tag: &str, number: u32) -> String {
    format!("{tag}_{number:04}.{EXTENSION}")
}

/// The number in `name` if it is `TAG_NNNN.LOG` (any letter case), else `None`.
pub fn parse_number(tag: &str, name: &str) -> Option<u32> {
    let (stem, extension) = name.rsplit_once('.')?;
    if !extension.eq_ignore_ascii_case(EXTENSION) || !stem.is_char_boundary(tag.len()) {
        return None;
    }
    let (head, rest) = stem.split_at(tag.len());
    let digits = rest.strip_prefix('_')?;
    if !head.eq_ignore_ascii_case(tag)
        || digits.len() != 4
        || !digits.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    digits.parse().ok()
}

/// One more than the highest number among `names` that belong to `tag` (1 if there is none).
pub fn next_number<'a>(tag: &str, names: impl IntoIterator<Item = &'a str>) -> u32 {
    names
        .into_iter()
        .filter_map(|name| parse_number(tag, name))
        .max()
        .map_or(1, |highest| highest + 1)
}

fn valid_tag(tag: &str) -> bool {
    (1..=MAX_TAG_LEN).contains(&tag.len())
        && tag
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
}

pub struct RunLog {
    file: File,
    name: String,
    pending: String,
    results: Vec<(String, String)>,
}

impl RunLog {
    /// Creates the next free `<tag>_<NNNN>.LOG` in `dir` (made if missing) with `create_new`.
    /// `tag` is 1 to 3 characters of `A-Z0-9`.
    pub fn create(dir: &Path, tag: &str) -> io::Result<RunLog> {
        if !valid_tag(tag) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "a run log tag is 1 to 3 characters of A-Z and 0-9",
            ));
        }
        fs::create_dir_all(dir)?;
        for _ in 0..CREATE_ATTEMPTS {
            let number = next_number(tag, existing_names(dir)?.iter().map(String::as_str));
            if number > MAX_NUMBER {
                return Err(io::Error::other("run log numbers are used up"));
            }
            let name = file_name(tag, number);
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(dir.join(&name))
            {
                Ok(file) => {
                    return Ok(RunLog {
                        file,
                        name,
                        pending: String::new(),
                        results: Vec::new(),
                    })
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
        Err(io::Error::from(io::ErrorKind::AlreadyExists))
    }

    /// File name, for the serial line `LOG written: <name>`.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Adds one line to the report (buffered, nothing is written yet).
    pub fn line(&mut self, text: impl Display) {
        // Writing into a `String` cannot fail.
        let _ = writeln!(self.pending, "{text}");
    }

    /// Records a machine-readable result, written as a `RESULT key=value` line by [`finish`].
    ///
    /// [`finish`]: RunLog::finish
    pub fn result(&mut self, key: &str, value: impl Display) {
        self.results.push((key.to_string(), value.to_string()));
    }

    /// Text that has not reached the card (all of it after a failed write).
    pub fn pending(&self) -> &str {
        &self.pending
    }

    /// Ends a section: writes the buffered text and syncs, so a crash or power cut keeps it.
    /// On failure the text stays buffered.
    pub fn flush(&mut self) -> io::Result<()> {
        self.file.write_all(self.pending.as_bytes())?;
        self.file.sync_all()?;
        self.pending.clear();
        Ok(())
    }

    /// Writes the `RESULT` block after everything else and syncs. Returns the text that could
    /// not be written if the card refused it, so the caller can print it.
    pub fn finish(mut self) -> Result<(), (io::Error, String)> {
        let results = std::mem::take(&mut self.results);
        for (key, value) in &results {
            let _ = writeln!(self.pending, "RESULT {key}={value}");
        }
        match self.flush() {
            Ok(()) => Ok(()),
            Err(e) => Err((e, std::mem::take(&mut self.pending))),
        }
    }
}

impl fmt::Debug for RunLog {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RunLog")
            .field("name", &self.name)
            .field("pending_bytes", &self.pending.len())
            .finish_non_exhaustive()
    }
}

fn existing_names(dir: &Path) -> io::Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in fs::read_dir(dir)? {
        names.push(entry?.file_name().to_string_lossy().into_owned());
    }
    Ok(names)
}

/// The directory a device check writes its logs to under a mount point: `<mount>/NOTA/LOG`.
pub fn log_dir(mount: &Path) -> PathBuf {
    mount.join(nota_core::card_root!()).join("LOG")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(test: &str) -> io::Result<PathBuf> {
        let dir = std::env::temp_dir().join(format!("nota-runlog-{test}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir)?;
        Ok(dir)
    }

    #[test]
    fn names_are_eight_dot_three() {
        assert_eq!(file_name("A2B", 1), "A2B_0001.LOG");
        assert_eq!(file_name("A3D", 9999), "A3D_9999.LOG");
        assert_eq!(file_name("A2B", 12).len(), 12);
    }

    #[test]
    fn parse_accepts_only_this_tags_numbered_logs() {
        assert_eq!(parse_number("A2B", "A2B_0007.LOG"), Some(7));
        assert_eq!(parse_number("A2B", "a2b_0007.log"), Some(7));
        for name in [
            "A2B_7.LOG",
            "A2B_00007.LOG",
            "A2B_000A.LOG",
            "A2B_0007.WAV",
            "A2B_0007",
            "A3B_0007.LOG",
            "XA2B_0007.LOG",
            "A2B0007.LOG",
            "A2B_-007.LOG",
            "",
        ] {
            assert_eq!(parse_number("A2B", name), None, "{name}");
        }
    }

    #[test]
    fn next_number_is_highest_plus_one_even_with_gaps() {
        assert_eq!(next_number("A2B", []), 1);
        assert_eq!(next_number("A2B", ["A2B_0001.LOG", "A2B_0002.LOG"]), 3);
        assert_eq!(next_number("A2B", ["A2B_0001.LOG", "A2B_0009.LOG"]), 10);
        assert_eq!(next_number("A2B", ["A3B_0050.LOG", "OTHER.TXT"]), 1);
    }

    #[test]
    fn tags_must_fit_the_short_name() -> io::Result<()> {
        let dir = temp_dir("tags")?;
        for tag in ["", "A2B1", "a2b", "A-B"] {
            assert!(RunLog::create(&dir, tag).is_err(), "{tag:?}");
        }
        assert!(RunLog::create(&dir, "A").is_ok());
        fs::remove_dir_all(&dir)
    }

    #[test]
    fn logs_are_numbered_and_never_overwritten() -> io::Result<()> {
        let dir = temp_dir("numbered")?
            .join(nota_core::card_root!())
            .join("LOG");
        let mut first = RunLog::create(&dir, "A2B")?;
        assert_eq!(first.name(), "A2B_0001.LOG");
        first.line("first run");
        first.flush()?;
        let second = RunLog::create(&dir, "A2B")?;
        assert_eq!(second.name(), "A2B_0002.LOG");
        assert_eq!(
            RunLog::create(&dir, "A3C")?.name(),
            "A3C_0001.LOG",
            "numbers are per tag"
        );
        assert_eq!(fs::read_to_string(dir.join("A2B_0001.LOG"))?, "first run\n");
        fs::remove_dir_all(dir.join("..").join(".."))?;
        Ok(())
    }

    #[test]
    fn sections_are_written_on_flush_and_results_come_last() -> io::Result<()> {
        let dir = temp_dir("sections")?;
        let mut log = RunLog::create(&dir, "T")?;
        log.line("# run=T");
        log.line(format_args!("KEY| value {} ms", 42));
        log.result("crc_match", true);
        assert_eq!(fs::read_to_string(dir.join("T_0001.LOG"))?, "");
        assert!(log.pending().starts_with("# run=T\n"));
        log.flush()?;
        assert_eq!(log.pending(), "");
        let after_flush = fs::read_to_string(dir.join("T_0001.LOG"))?;
        assert_eq!(after_flush, "# run=T\nKEY| value 42 ms\n");
        log.line("late line");
        log.result("worst_ms", 56);
        assert!(log.finish().is_ok());
        assert_eq!(
            fs::read_to_string(dir.join("T_0001.LOG"))?,
            "# run=T\nKEY| value 42 ms\nlate line\nRESULT crc_match=true\nRESULT worst_ms=56\n"
        );
        fs::remove_dir_all(&dir)?;
        Ok(())
    }

    #[test]
    fn a_failed_write_keeps_the_text() -> io::Result<()> {
        let dir = temp_dir("failed")?;
        let mut log = RunLog::create(&dir, "F")?;
        // A file opened for writing only cannot be read, but a deleted directory cannot be synced
        // portably; replace the handle with a read-only one so the write itself is refused.
        log.file = File::open(dir.join("F_0001.LOG"))?;
        log.line("keep me");
        assert!(log.flush().is_err());
        assert_eq!(log.pending(), "keep me\n");
        log.result("x", 1);
        let text = log.finish().err().map(|(_, text)| text);
        assert_eq!(text.as_deref(), Some("keep me\nRESULT x=1\n"));
        fs::remove_dir_all(&dir)?;
        Ok(())
    }
}
