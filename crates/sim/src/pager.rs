// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A stand-in for the drawer's metrics of the big card (`nota_ui::pager`): the sim does not depend on the drawers, so a transcript page is
//! `LINES` lines of `COLUMNS` characters of `PITCH` pixels, whatever the rail, and a summary page
//! holds `BLOCKS` blocks. Whether the real card holds 13 lines of its width is the UI's test; what
//! the sim checks is what the `App` does with a page table.

use nota_core::nav::Rail;
use nota_core::paging::{Fit, PageStart, Pager, TextBox};
use nota_core::view::SummaryBlock;

/// Pixels of one character.
pub const PITCH: i32 = 6;
/// Characters of a line.
pub const COLUMNS: i32 = 20;
/// Lines of a page of the transcript.
pub const LINES: usize = 4;
/// Blocks of a page of the summary.
pub const BLOCKS: usize = 3;
/// Rows of the workbench's middle: with pills, and without.
pub const BENCH_ROWS: usize = 5;
pub const BENCH_ROWS_NO_PILLS: usize = 6;

fn text(_: Rail) -> TextBox {
    TextBox {
        lines: LINES,
        width: COLUMNS * PITCH,
    }
}

fn measure(text: &str) -> i32 {
    i32::try_from(text.chars().count()).unwrap_or(i32::MAX) * PITCH
}

fn blocks(_: Rail, blocks: &[SummaryBlock]) -> Vec<PageStart> {
    (0..blocks.len())
        .step_by(BLOCKS)
        .map(PageStart::at)
        .collect()
}

/// A bullet takes a line per `COLUMNS` characters (at least one); the middle has `BENCH_ROWS` rows
/// under the pills, one more without them.
fn bench(_: Rail, pills: bool, bullets: &[String]) -> Fit {
    let lines = bullets
        .iter()
        .map(|bullet| bullet.chars().count().div_ceil(COLUMNS as usize).max(1))
        .sum();
    let rows = if pills {
        BENCH_ROWS
    } else {
        BENCH_ROWS_NO_PILLS
    };
    Fit { lines, rows }
}

/// The metrics the sim gives the `App`.
pub fn pager() -> Pager {
    Pager {
        text,
        measure,
        blocks,
        bench,
    }
}
