// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The image descriptor of A or B: 96 bytes of `update::image::encode` (`K_BOARD_ID`,
//! `K_DATA_GEN`, kind A with `min_updater` or, with the feature `updater`, kind B with its own version) in `.rodata_custom_desc`,
//! which ESP-IDF's linker script places right after `esp_app_desc_t`, at file offset `0x120` (IDF's own layout;
//! `tools/release/imagecheck.py` asserts it on the built image). One static only: a `#[used]` static stays in every image that links
//! this crate, and two in the section would put the first at `0x120`, so the feature picks the kind. It is a
//! platform module only because `firmware` forbids `unsafe_code`, which includes `#[link_section]`; each binary reads the bytes at
//! start so the linker takes this object.

use nota_core::params::{K_BOARD_ID, K_DATA_GEN, K_UPDATER_VERSION};
use nota_core::update::image::{self, Kind};

/// A: until a second updater exists, the only one A runs with is `K_UPDATER_VERSION`.
#[cfg(not(feature = "updater"))]
const KIND: Kind = Kind::A {
    min_updater: K_UPDATER_VERSION,
};

/// B: its own version, which an update never changes.
#[cfg(feature = "updater")]
const KIND: Kind = Kind::B {
    updater_version: K_UPDATER_VERSION,
};

const ENCODED: Option<[u8; image::DESC_LEN]> = image::encode(KIND, K_BOARD_ID, K_DATA_GEN);
const _: () = assert!(ENCODED.is_some(), "K_BOARD_ID does not fit the descriptor");

#[used]
#[link_section = ".rodata_custom_desc"]
static DESCRIPTOR: [u8; image::DESC_LEN] = match ENCODED {
    Some(bytes) => bytes,
    None => [0; image::DESC_LEN],
};

/// The descriptor as linked.
pub fn bytes() -> &'static [u8; image::DESC_LEN] {
    // B has no RTC data of its own; this keeps room in it for A's crash slot (`crashcap`).
    #[cfg(feature = "updater")]
    crate::crashcap::reserve_room();
    &DESCRIPTOR
}
