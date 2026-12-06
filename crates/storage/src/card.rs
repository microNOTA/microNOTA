// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The card as a whole: mounting and health, as opposed to the files on it.

use std::fmt;

/// Why a card cannot be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardError {
    /// No card answers.
    NoCard,
    /// A card answers but its file system is not one we read (never formatted for it).
    Unreadable,
    /// The card was there and failed during the operation.
    Io,
}

impl fmt::Display for CardError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            CardError::NoCard => "no memory card",
            CardError::Unreadable => "memory card cannot be read",
            CardError::Io => "memory card error",
        })
    }
}

impl std::error::Error for CardError {}

/// Mount lifecycle of the card. Implemented on the device by `nota-platform` (SDMMC + FatFs) and
/// by fakes on the host. The files themselves are reached through [`crate::Vfs`].
pub trait Card {
    /// Makes the file system available. **Never formats or repartitions**: a card
    /// without a file system we read is `Err(Unreadable)`.
    fn mount(&mut self) -> Result<(), CardError>;

    /// Flushes and releases the file system. Harmless when not mounted.
    fn unmount(&mut self);

    /// A cheap health check (CMD13 on the device); `false` when the card is gone.
    fn probe(&mut self) -> bool;

    /// Free space in bytes on the mounted file system.
    fn free_bytes(&mut self) -> Result<u64, CardError>;
}
