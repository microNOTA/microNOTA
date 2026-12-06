// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The generated face tables, one file per role (`tools/fontgen.py`; `--check` compares them with
//! the font files in `crates/ui/fonts/`). Never edit them by hand.

pub mod body;
pub mod display;
pub mod display_xl;
pub mod label;
pub mod number;
pub mod row;
pub mod timer;
pub mod title;
