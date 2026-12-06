// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![forbid(unsafe_code)]

//! B, the updater: the second binary of `firmware`, built with `cargo +esp
//! fw-updater` (feature `updater`, never `placeholders`) and flashed into `ota_1`. Its modules are in `firmware/src/updater/`.

#[path = "../updater/mod.rs"]
mod updater;

fn main() {
    updater::run()
}
