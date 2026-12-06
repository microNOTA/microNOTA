// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Tests of the update module: versions, the image parsers, the espsecure fixture and never a panic on outside bytes;
//! `build` makes the images for the check (`check`, `check_prop`) and the other tests reuse; the release list, the manifest, the offer and the page's list are in `manifest`, `manifest_prop`; the flow's look, `upd.*` encodings and card file in `flow`, `flow_store`, `flow_card`, `flow_prop`; the start's conditions in `flow_start` (the download, hand-over and trial run over the real card files in `crates/sim/tests/upd_flow.rs`); the release client against any head and body in `net_prop`; the owner's key in `keys`, `keys_prop`.

mod build;
mod check;
mod check_prop;
mod fixture;
mod flow;
mod flow_card;
mod flow_prop;
mod flow_start;
mod flow_store;
mod image;
mod job;
mod keys;
mod keys_prop;
mod manifest;
mod manifest_prop;
mod net;
mod net_prop;
mod plan;
mod prop;
mod version;
