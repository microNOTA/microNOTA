// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The firmware update's rules: `version`, `image` (the ESP image, our descriptor and the signature sector), `manifest` (GitHub's release list, manifest format 2, the offer and the page's list), `check` (the image check's order, the `Verifier` port and the refusals), `keys` (a public key's digest, which the firmware's build turns into the trusted ones), `flow` (A's side: the look, the offer, Check now, the card file and the `upd.*` keys; the start's conditions, the download, the keeping of the old version and the hand-over, the trial and the healthy start), `net` (the release source and the image fetch over a `Wire`, one HTTPS GET at a time, one redirect followed, `Range` checked), `plan` (`PLAN.TXT`, the line A and B hand the update over with), `shown` (what the `UPDATE ›` row and card show) and `updater` (B's machine over ports for the flash, `otadata`, the card and the power).

pub mod check;
pub mod flow;
pub mod image;
pub mod job;
pub mod keys;
pub mod manifest;
pub mod net;
pub mod plan;
pub mod shown;
pub mod updater;
pub mod version;

#[cfg(test)]
mod tests;
