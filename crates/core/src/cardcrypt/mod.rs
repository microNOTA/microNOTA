// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The encrypted card's rules, host-testable:
//! * `secret`: the 128-bit card secret, its recovery code (26 Crockford base32 symbols + a CRC-5 symbol, groups of 4, typos
//!   refused) and the keys derived by HMAC-SHA-256. **None of these prints, logs or compares its bytes in the open** (`Debug` is
//!   redacted, equality is constant time): the code appears only as the text `recovery_text` returns, once, to the page.
//! * `header`: sector 0 (`NOTACRYP`, format 1, `AES-128-XTS`, 512-byte sectors, `K_CRYPT_DATA_LBA`, count, key check, CRC-32) and
//!   the classification of what a card holds (ours, another device's, plain FAT, unreadable). **Changing the header's bytes is a
//!   card-format change: raise `K_DATA_GEN`.**
//! * `xts`: AES-128-XTS per sector (IEEE 1619, little-endian sector-number tweak) over the [`Aes128Port`] trait; the host tests
//!   run it over RustCrypto's `aes` (a dev-dependency only).
//! * `bulk`: the same cipher for a run of up to eight sectors with one call of the chip's DMA engine ([`DmaXts`] over the
//!   [`BulkPort`] trait, which `nota-platform::cryptdisk` implements), and the known answer the device checks before it mounts.
//! * `layout`: the volume's place on the card ([`Layout`], the header's `data_lba` and count checked against the real card),
//!   [`pick`] (the driver for a classified card, or why nothing is mounted) and the erase in pieces.
//! * `setting`: the NVS keys `card.on`, `card.key` and `card.plain` (their encodings, the order of the turn-on's and the turn-off's writes).
//! * `job`: the store thread's job and answers and the page's asks and replies for the switch.
//! * `adopt`: whether a recovery code opens the card whose first sector was read (the header's key check; nothing is written before it passes).
//! * `unreadable`: why a card that is there is not mounted (the owner's "Card not readable") and what the reset does with each class.
//! * `turn`: turning encryption on and off: the card kinds, the pending turn-on with its once-shown code and the typed-back tail, the
//!   format job's steps and the bar they draw.
//!
//! No I/O, no randomness: the caller draws the 16 secret bytes.

mod adopt;
mod bulk;
mod header;
mod job;
mod layout;
mod secret;
mod setting;
#[cfg(test)]
mod tests;
mod turn;
mod unreadable;
mod xts;

pub use adopt::{adopt_check, AdoptError};
pub use bulk::{
    known_answer, BulkPort, DmaError, DmaXts, PortError, KNOWN_FIRST, RUN_BYTES, RUN_SECTORS,
};
pub use header::{classify, CardClass, Header, HeaderError};
pub use job::{CardAsk, CardEvent, CardFailure, CardJob, CardRefusal, CardReply, Code, Typed};
pub use layout::{
    erase_pieces, pick, Layout, LayoutError, Picked, Refusal, CLUSTER_SECTORS, ERASE_PIECE_SECTORS,
    MIN_VOLUME_SECTORS,
};
pub use secret::{CardKeys, CardSecret, RecoveryError, RECOVERY_SYMBOLS};
pub use setting::{
    CardSetting, Key as SettingKey, Kv as SettingKv, KvError as SettingKvError,
    Value as SettingValue, Write as SettingWrite, KEY_KEY, KEY_ON, KEY_PLAIN,
};
pub use turn::{bar_segments, CardFormat, Pending, Step, TAIL_SYMBOLS};
pub use unreadable::{wipe_of, Unreadable, Wipe};
pub use xts::{Aes128Port, Xts, XtsError};

/// The card's sector size, and the encrypted unit.
pub const SECTOR_SIZE: usize = 512;

/// `K_CRYPT_DATA_LBA` (in `params`): the first encrypted sector (1 MiB, the usual card alignment); sectors 1 to 2047 are zero.
pub use crate::params::K_CRYPT_DATA_LBA;
