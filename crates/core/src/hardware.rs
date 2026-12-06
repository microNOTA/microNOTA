// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The memory the firmware needs: 8 MB of flash and 8 MB of PSRAM.

use std::fmt;

/// Flash size the partition table and the images assume.
pub const MIN_FLASH_BYTES: u64 = 8 * 1024 * 1024;
/// PSRAM size the firmware needs (frames, list, buffers).
pub const MIN_PSRAM_BYTES: u64 = 8 * 1024 * 1024;

/// What the platform found on the board.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HardwareFacts {
    pub flash_bytes: u64,
    pub psram_bytes: u64,
}

/// A memory that is smaller than required: what was found and what is needed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shortfall {
    pub found: u64,
    pub required: u64,
}

/// The module lacks the required memory; at least one field is set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unsupported {
    pub flash: Option<Shortfall>,
    pub psram: Option<Shortfall>,
}

/// `Ok` if both memories are at least as large as required.
pub fn check(facts: HardwareFacts) -> Result<(), Unsupported> {
    let short =
        |found: u64, required: u64| (found < required).then_some(Shortfall { found, required });
    let flash = short(facts.flash_bytes, MIN_FLASH_BYTES);
    let psram = short(facts.psram_bytes, MIN_PSRAM_BYTES);
    if flash.is_none() && psram.is_none() {
        Ok(())
    } else {
        Err(Unsupported { flash, psram })
    }
}

fn mib(bytes: u64) -> String {
    if bytes % (1024 * 1024) == 0 {
        format!("{} MiB", bytes / (1024 * 1024))
    } else {
        format!("{bytes} B")
    }
}

impl fmt::Display for Unsupported {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("unsupported hardware:")?;
        for (name, short) in [("flash", self.flash), ("PSRAM", self.psram)] {
            if let Some(s) = short {
                write!(
                    f,
                    " {name} {} found, {} needed;",
                    mib(s.found),
                    mib(s.required)
                )?;
            }
        }
        Ok(())
    }
}

impl std::error::Error for Unsupported {}

#[cfg(test)]
mod tests {
    use super::*;

    const MIB: u64 = 1024 * 1024;

    fn facts(flash: u64, psram: u64) -> HardwareFacts {
        HardwareFacts {
            flash_bytes: flash,
            psram_bytes: psram,
        }
    }

    #[test]
    fn the_board_as_measured_in_s1_is_supported() {
        assert_eq!(check(facts(8_388_608, 8_388_608)), Ok(()));
    }

    #[test]
    fn larger_memories_are_fine() {
        assert_eq!(check(facts(16 * MIB, 32 * MIB)), Ok(()));
    }

    #[test]
    fn one_byte_short_is_unsupported() {
        let e = check(facts(MIN_FLASH_BYTES - 1, MIN_PSRAM_BYTES)).unwrap_err();
        assert_eq!(
            e.flash,
            Some(Shortfall {
                found: MIN_FLASH_BYTES - 1,
                required: MIN_FLASH_BYTES
            })
        );
        assert_eq!(e.psram, None);
        let e = check(facts(MIN_FLASH_BYTES, MIN_PSRAM_BYTES - 1)).unwrap_err();
        assert_eq!(
            (e.flash, e.psram.map(|s| s.found)),
            (None, Some(MIN_PSRAM_BYTES - 1))
        );
    }

    #[test]
    fn a_module_without_psram_is_unsupported() {
        let e = check(facts(8 * MIB, 0)).unwrap_err();
        assert_eq!(
            e.psram,
            Some(Shortfall {
                found: 0,
                required: 8 * MIB
            })
        );
        assert_eq!(
            e.to_string(),
            "unsupported hardware: PSRAM 0 MiB found, 8 MiB needed;"
        );
    }

    #[test]
    fn both_shortfalls_are_reported() {
        let e = check(facts(4 * MIB, 2 * MIB)).unwrap_err();
        assert!(e.flash.is_some() && e.psram.is_some());
        assert_eq!(
            e.to_string(),
            "unsupported hardware: flash 4 MiB found, 8 MiB needed; PSRAM 2 MiB found, 8 MiB needed;"
        );
    }

    #[test]
    fn odd_sizes_are_shown_in_bytes() {
        let e = check(facts(MIN_FLASH_BYTES, 1000)).unwrap_err();
        assert!(e.to_string().contains("1000 B found"));
    }
}
