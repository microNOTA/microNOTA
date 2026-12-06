// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The playback reader: a recording that is open for playing.
//!
//! Opening a recording repairs its header when the header and the file disagree (a power loss
//! leaves a file whose header is behind; the player tolerates that) and then hands
//! out the audio in blocks. The reader is a **byte source**: the caller gives it a buffer (the
//! block of the `BlockPool` of the audio crate) and it fills it with mono PCM. A file that is
//! not a recording of ours, or one that cannot be read, gives a typed error and is never
//! altered.

use std::fmt;
use std::io::{self, Read, Seek, SeekFrom};

use nota_core::params::P_SAMPLE_RATE;
use nota_core::recording::WAV_HEADER_LEN;
use nota_core::wav::{parse_header, WavInfo};
use nota_core::RecordingId;

use crate::library::{recording_path, Library};
use crate::repair::Repair;
use crate::vfs::{FileOps, Vfs};

/// Why a recording cannot be played.
#[derive(Debug)]
pub enum PlaybackError {
    /// The file could not be read.
    Io(io::Error),
    /// The file is not a WAV of the format this firmware plays.
    Unsupported,
    /// The file holds no audio.
    Empty,
}

impl fmt::Display for PlaybackError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PlaybackError::Io(e) => write!(f, "the recording could not be read: {e}"),
            PlaybackError::Unsupported => {
                f.write_str("the recording is not a WAV this device can play")
            }
            PlaybackError::Empty => f.write_str("the recording holds no audio"),
        }
    }
}

impl std::error::Error for PlaybackError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            PlaybackError::Io(e) => Some(e),
            _ => None,
        }
    }
}

/// A recording that is open for playing.
#[derive(Debug)]
pub struct PlaybackReader<F> {
    file: F,
    /// The bytes of audio the file holds.
    data_len: u64,
    /// The bytes of audio that are not read yet.
    remaining: u64,
}

impl<F: FileOps> PlaybackReader<F> {
    /// The number of samples in the recording.
    pub fn samples(&self) -> u64 {
        self.data_len / 2
    }

    /// The length of the recording in whole seconds.
    pub fn duration_secs(&self) -> u64 {
        self.data_len / (u64::from(P_SAMPLE_RATE.get()) * 2)
    }

    /// The bytes of audio that are not read yet.
    pub fn remaining_bytes(&self) -> u64 {
        self.remaining
    }

    /// Reads the next block of mono PCM (little-endian 16-bit) into `out`.
    ///
    /// Only whole samples are read: an odd trailing byte of the file stays unread. `Ok(0)` means
    /// the end of the audio.
    pub fn read_block(&mut self, out: &mut [u8]) -> Result<usize, PlaybackError> {
        let room = usize::try_from(self.remaining).unwrap_or(usize::MAX);
        let want = out.len().min(room) & !1;
        if want == 0 {
            return Ok(0);
        }
        let mut got = 0;
        while got < want {
            match self.file.read(&mut out[got..want]) {
                Ok(0) => break,
                Ok(n) => got += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(PlaybackError::Io(e)),
            }
        }
        self.remaining -= got as u64;
        Ok(got)
    }
}

impl<V: Vfs> Library<V> {
    /// Opens a recording for playing.
    ///
    /// The header is repaired first when it disagrees with the file, so the audio
    /// that is played is always the audio the file holds. A file that is not a recording of ours
    /// and a file that cannot be read give a typed error and are never altered.
    pub fn open_playback(
        &mut self,
        id: RecordingId,
    ) -> Result<PlaybackReader<V::File>, PlaybackError> {
        let path = recording_path(id);
        let repair = self.repair_on_open(id);
        let Some((info, file_len)) = self.head_and_len(&path)? else {
            return Err(PlaybackError::Unsupported);
        };
        if !info.is_supported_format() {
            return Err(PlaybackError::Unsupported);
        }
        // The audio the file really holds: after the header, whole samples only.
        let data_len = file_len.saturating_sub(WAV_HEADER_LEN) & !1;
        if data_len == 0 {
            return Err(PlaybackError::Empty);
        }
        match repair {
            Ok(Repair::Intact | Repair::Patched { .. }) => {}
            // The head says our format and the file has audio, so the repair can only fail
            // because the file changed under us.
            Ok(Repair::NotARecording | Repair::Unsupported) => {
                return Err(PlaybackError::Unsupported)
            }
            Err(e) => return Err(PlaybackError::Io(e)),
        }
        let mut file = self.vfs.open_read(&path).map_err(PlaybackError::Io)?;
        file.seek(SeekFrom::Start(WAV_HEADER_LEN))
            .map_err(PlaybackError::Io)?;
        Ok(PlaybackReader {
            file,
            data_len,
            remaining: data_len,
        })
    }

    /// The header of a file and the length of the file; `None` when the file is too short to
    /// hold a header.
    fn head_and_len(&mut self, path: &str) -> Result<Option<(WavInfo, u64)>, PlaybackError> {
        let mut file = self.vfs.open_read(path).map_err(PlaybackError::Io)?;
        let len = file.seek(SeekFrom::End(0)).map_err(PlaybackError::Io)?;
        file.seek(SeekFrom::Start(0)).map_err(PlaybackError::Io)?;
        let mut head = [0u8; WAV_HEADER_LEN as usize];
        match file.read_exact(&mut head) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
            Err(e) => return Err(PlaybackError::Io(e)),
        }
        Ok(parse_header(&head).map(|info| (info, len)))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use crate::fault::FaultVfs;
    use crate::test_support::{ensure_dir, id, write_plain, write_recording, TempCard};
    use crate::vfs::StdVfs;
    use std::fs;
    use std::io::Write;

    /// Reads a whole recording with the reader.
    fn read_all(mut reader: PlaybackReader<impl FileOps>) -> Vec<u8> {
        let mut out = Vec::new();
        let mut block = vec![0u8; 16 * 1024];
        loop {
            let n = reader.read_block(&mut block).unwrap();
            if n == 0 {
                break;
            }
            out.extend_from_slice(&block[..n]);
        }
        out
    }

    fn scanned(vfs: StdVfs) -> io::Result<Library<StdVfs>> {
        let mut lib = Library::new(vfs);
        lib.scan()?;
        Ok(lib)
    }

    #[test]
    fn a_good_file_is_read_in_blocks_and_never_written() -> io::Result<()> {
        let card = TempCard::new("playgood")?;
        let mut vfs = card.vfs();
        write_recording(&mut vfs, 1, 40_000, 40_000)?;
        let before = fs::read(card.path(&recording_path(id(1))))?;
        let mut lib = scanned(vfs)?;
        let reader = lib.open_playback(id(1)).unwrap();
        assert_eq!(reader.samples(), 20_000);
        assert_eq!(reader.duration_secs(), 1);
        let audio = read_all(reader);
        assert_eq!(audio.len(), 40_000);
        assert_eq!(audio, before[44..]);
        // the file is byte for byte the same
        let after = fs::read(card.path(&recording_path(id(1))))?;
        assert_eq!(before, after);
        Ok(())
    }

    #[test]
    fn the_blocks_are_whole_samples_and_the_end_is_zero() -> io::Result<()> {
        let card = TempCard::new("playblocks")?;
        let mut vfs = card.vfs();
        write_recording(&mut vfs, 1, 3_000, 3_000)?;
        let mut lib = scanned(vfs)?;
        let mut reader = lib.open_playback(id(1)).unwrap();
        let mut block = vec![0u8; 1_000];
        let mut got = 0;
        loop {
            let n = reader.read_block(&mut block).unwrap();
            if n == 0 {
                break;
            }
            assert_eq!(n % 2, 0, "only whole samples");
            got += n;
        }
        assert_eq!(got, 3_000);
        assert_eq!(reader.remaining_bytes(), 0);
        Ok(())
    }

    #[test]
    fn a_truncated_file_is_repaired_and_its_whole_audio_is_played() -> io::Result<()> {
        let card = TempCard::new("playcut")?;
        let mut vfs = card.vfs();
        // the header claims 64 000 bytes, the file holds 20 000
        write_recording(&mut vfs, 1, 20_000, 64_000)?;
        let mut lib = scanned(vfs)?;
        let reader = lib.open_playback(id(1)).unwrap();
        assert_eq!(reader.samples(), 10_000);
        let audio = read_all(reader);
        assert_eq!(audio.len(), 20_000);
        // the header now describes the file
        let after = fs::read(card.path(&recording_path(id(1))))?;
        let info = parse_header(&after).unwrap();
        assert_eq!(info.data_len, 20_000);
        assert!(info.is_self_consistent());
        Ok(())
    }

    #[test]
    fn an_odd_trailing_byte_is_not_played() -> io::Result<()> {
        let card = TempCard::new("playodd")?;
        let mut vfs = card.vfs();
        write_recording(&mut vfs, 1, 999, 999)?;
        let mut lib = scanned(vfs)?;
        let reader = lib.open_playback(id(1)).unwrap();
        assert_eq!(reader.samples(), 499);
        assert_eq!(read_all(reader).len(), 998);
        Ok(())
    }

    #[test]
    fn a_foreign_file_cannot_be_played_and_is_not_altered() -> io::Result<()> {
        let card = TempCard::new("playforeign")?;
        let mut vfs = card.vfs();
        ensure_dir(&mut vfs)?;
        write_plain(&mut vfs, &id(1).file_name(), 5_000)?;
        let before = fs::read(card.path(&recording_path(id(1))))?;
        let mut lib = scanned(vfs)?;
        assert!(matches!(
            lib.open_playback(id(1)),
            Err(PlaybackError::Unsupported)
        ));
        let after = fs::read(card.path(&recording_path(id(1))))?;
        assert_eq!(before, after, "the file was not touched");
        Ok(())
    }

    #[test]
    fn a_wav_of_another_format_cannot_be_played_and_is_not_altered() -> io::Result<()> {
        let card = TempCard::new("playformat")?;
        let mut vfs = card.vfs();
        write_recording(&mut vfs, 1, 4_000, 4_000)?;
        // the sample rate of the header is changed to 8 kHz
        let mut bytes = fs::read(card.path(&recording_path(id(1))))?;
        bytes[24..28].copy_from_slice(&8_000u32.to_le_bytes());
        fs::write(card.path(&recording_path(id(1))), &bytes)?;
        let before = fs::read(card.path(&recording_path(id(1))))?;
        let mut lib = scanned(vfs)?;
        assert!(matches!(
            lib.open_playback(id(1)),
            Err(PlaybackError::Unsupported)
        ));
        let after = fs::read(card.path(&recording_path(id(1))))?;
        assert_eq!(before, after, "the file was not touched");
        Ok(())
    }

    #[test]
    fn a_file_without_audio_cannot_be_played() -> io::Result<()> {
        let card = TempCard::new("playempty")?;
        let mut vfs = card.vfs();
        ensure_dir(&mut vfs)?;
        // a valid header of ours, but no audio behind it
        let mut file = vfs.create_new(&recording_path(id(1)))?;
        file.write_all(&nota_core::wav::encode_header(0))?;
        drop(file);
        let mut lib = scanned(vfs)?;
        assert!(matches!(
            lib.open_playback(id(1)),
            Err(PlaybackError::Empty)
        ));
        Ok(())
    }

    #[test]
    fn a_missing_file_is_an_io_error() -> io::Result<()> {
        let card = TempCard::new("playmissing")?;
        let mut lib = scanned(card.vfs())?;
        assert!(matches!(
            lib.open_playback(id(7)),
            Err(PlaybackError::Io(_))
        ));
        Ok(())
    }

    #[test]
    fn a_card_that_fails_is_an_io_error() -> io::Result<()> {
        let card = TempCard::new("playfault")?;
        let mut vfs = card.vfs();
        write_recording(&mut vfs, 1, 4_000, 4_000)?;
        let mut lib = Library::new(FaultVfs::new(vfs));
        lib.scan()?;
        let control = lib.vfs_mut().control();
        control.vanish();
        assert!(matches!(
            lib.open_playback(id(1)),
            Err(PlaybackError::Io(_))
        ));
        Ok(())
    }

    #[test]
    fn the_error_messages_name_the_problem() {
        let io = PlaybackError::Io(io::Error::other("card gone"));
        assert!(io.to_string().contains("could not be read"));
        assert!(PlaybackError::Unsupported.to_string().contains("WAV"));
        assert!(PlaybackError::Empty.to_string().contains("no audio"));
    }
}
