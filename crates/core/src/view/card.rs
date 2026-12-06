// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The memo screen's transcript and summary cards: the
//! page on show, its place in the card and what stands in its place when there is nothing to
//! page. The `App` fills it from the page tables of `paging`; the drawer only draws it.

use crate::format::StatusWord;
use crate::nav::Label;

use super::agenda::Chrome;

/// The view the memo screen shows: the workbench (or the memo detail for a
/// memo without a result), the transcript or the summary, switched by the short chord in that
/// order. `Main` at every open.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum MemoView {
    #[default]
    Main,
    Transcript {
        page: usize,
    },
    Summary {
        page: usize,
    },
}

impl MemoView {
    /// The view the short chord leads to, on its first page.
    pub const fn next(self) -> MemoView {
        match self {
            MemoView::Main => MemoView::Transcript { page: 0 },
            MemoView::Transcript { .. } => MemoView::Summary { page: 0 },
            MemoView::Summary { .. } => MemoView::Main,
        }
    }

    /// The chord's word while this view is on show: the view it leads to.
    pub const fn chord(self) -> Label {
        match self {
            MemoView::Main => Label::Text,
            MemoView::Transcript { .. } => Label::Gist,
            MemoView::Summary { .. } => Label::Memo,
        }
    }

    /// The page, 0 for the main view.
    pub const fn page(self) -> usize {
        match self {
            MemoView::Main => 0,
            MemoView::Transcript { page } | MemoView::Summary { page } => page,
        }
    }

    pub const fn is_card(self) -> bool {
        !matches!(self, MemoView::Main)
    }

    /// The same view on page `page`.
    pub const fn at(self, page: usize) -> MemoView {
        match self {
            MemoView::Main => MemoView::Main,
            MemoView::Transcript { .. } => MemoView::Transcript { page },
            MemoView::Summary { .. } => MemoView::Summary { page },
        }
    }
}

/// Which card the memo screen shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardKind {
    Transcript,
    Summary,
}

/// One block of the summary: a bullet, or the names under a heading.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SummaryBlock {
    Bullet(String),
    /// The memo's tags, joined with commas.
    Tags(String),
    /// The people it names, joined with commas.
    People(String),
}

/// What the card holds on the page on show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CardBody {
    /// The lines of a transcript page (wrapped by the `App` with the drawer's measure).
    Lines(Vec<String>),
    /// The blocks of a summary page, the first one without its first `skip` lines (a bullet that
    /// the page before began); the last may go on over the next page.
    Blocks {
        blocks: Vec<SummaryBlock>,
        skip: usize,
    },
    /// No transcript or no result: the memo's state in words.
    State(StatusWord),
}

/// The transcript or the summary in the big card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoCardView {
    pub kind: CardKind,
    pub body: CardBody,
    /// The page on show, from 0, and the page count (1 for a state word).
    pub page: usize,
    pub pages: usize,
    /// The memo's number: the header's context.
    pub number: u32,
    /// The view the short chord leads to.
    pub chord: Label,
    pub chrome: Chrome,
}
