// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Transcription rules, all pure: the memo states, the queue, the request, the answer,
//! the preview and the sync session.

pub mod answer;
pub mod preview;
pub mod queue;
pub mod request;
pub mod session;
pub mod state;

#[cfg(test)]
mod tests;
