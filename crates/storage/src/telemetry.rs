// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The telemetry file of debug builds: one text line appended per session
//! to `NOTA/TELEM.TXT`, inside the recordings folder. Release builds never call it.

use std::io::{self, Seek, SeekFrom, Write};

pub use nota_core::telemetry::CARD_FILE;

use crate::library::RECORDINGS_DIR;
use crate::vfs::{FileOps, Vfs};

/// Appends `line` and a newline to the telemetry file and syncs it. The folder and the file are
/// created when they are missing; nothing else on the card is touched.
pub fn append_line<V: Vfs>(vfs: &mut V, line: &str) -> io::Result<()> {
    match vfs.create_dir(RECORDINGS_DIR) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    let mut file = match vfs.open_rw(CARD_FILE) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => vfs.create_new(CARD_FILE)?,
        Err(e) => return Err(e),
    };
    file.seek(SeekFrom::End(0))?;
    file.write_all(line.as_bytes())?;
    file.write_all(b"\n")?;
    file.sync()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::Library;
    use crate::memvfs::MemVfs;
    use crate::test_support::id;
    use crate::vfs::StdVfs;

    fn text(card: &MemVfs) -> String {
        String::from_utf8(card.contents(CARD_FILE).unwrap_or_default()).unwrap_or_default()
    }

    #[test]
    fn the_file_name_is_a_fat_8_3_name_in_the_recordings_folder() {
        let (dir, name) = CARD_FILE.split_once('/').unwrap_or_default();
        let (stem, extension) = name.split_once('.').unwrap_or_default();
        assert_eq!(dir, RECORDINGS_DIR);
        assert!((1..=8).contains(&stem.len()) && (1..=3).contains(&extension.len()));
    }

    #[test]
    fn the_first_line_makes_the_folder_and_the_file() {
        let mut card = MemVfs::new();
        append_line(&mut card, "T,boot=1").unwrap();
        assert_eq!(text(&card), "T,boot=1\n");
    }

    #[test]
    fn lines_follow_each_other_and_survive_a_power_loss() {
        let mut card = MemVfs::new();
        append_line(&mut card, "T,boot=1").unwrap();
        append_line(&mut card, "T,boot=2").unwrap();
        let after = card.reboot(crate::memvfs::Persistence::Synced);
        assert_eq!(text(&after), "T,boot=1\nT,boot=2\n");
    }

    #[test]
    fn an_existing_folder_is_no_error_and_other_files_stay_as_they_are() {
        let mut card = MemVfs::new();
        card.put(nota_core::card_path!("R0000001.WAV"), b"keep");
        append_line(&mut card, "T,boot=1").unwrap();
        assert_eq!(
            card.contents(nota_core::card_path!("R0000001.WAV"))
                .unwrap(),
            b"keep"
        );
    }

    #[test]
    fn a_dead_card_is_an_error() {
        let mut card = MemVfs::new();
        card.cut_power();
        assert!(append_line(&mut card, "T,boot=1").is_err());
    }

    #[test]
    fn the_recordings_list_ignores_the_file() {
        let mut card = MemVfs::new();
        card.put(nota_core::card_path!("R0000001.WAV"), &[0; 4_044]);
        append_line(&mut card, "T,boot=1").unwrap();
        let mut library = Library::new(card);
        library.scan().unwrap();
        assert_eq!(library.ids(), [id(1)]);
        assert_eq!(library.next_id(), Some(id(2)));
    }

    #[test]
    fn it_appends_on_a_real_directory_too() {
        let dir = std::env::temp_dir().join(format!("nota-telemetry-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut vfs = StdVfs::new(&dir);
        append_line(&mut vfs, "T,boot=1").unwrap();
        append_line(&mut vfs, "T,boot=2").unwrap();
        let written =
            std::fs::read_to_string(dir.join(nota_core::card_root!()).join("TELEM.TXT")).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(written, "T,boot=1\nT,boot=2\n");
    }
}
