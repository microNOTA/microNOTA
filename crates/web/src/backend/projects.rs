// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Projects and tags as the page sees them: the cards and chips with their counts, and the edits
//! the page makes of them.
//!
//! Names are the user's or the model's own: the page shows them escaped and `Debug`
//! of these types prints ids and counts, never the words. Two names are the same
//! project or tag when `normalise::key` says so; the page and the device both go by it.
//!
//! Types: `ProjectCard` (with `aliases`, `answers_to`, `parent`), `Row` and `tree` (the cards as
//! the list shows them), `TagChip`; `ProjectEdit` and `TagEdit` are core's (`agenda::edit`),
//! re-exported here. Heading of `WebBackend`: `projects`, `project`, `edit_project`, `tags`, `tag`,
//! `edit_tag`, all with defaults.

use std::fmt;

pub use nota_core::agenda::edit::{ProjectEdit, TagEdit};
use nota_core::agenda::model::{ProjectId, TagId};
use nota_core::normalise;
use nota_core::time::UnixSecs;

/// One project with the counts of its card. The device's own list leaves archived
/// projects out; the page lists them after the others.
#[derive(Clone, PartialEq, Eq)]
pub struct ProjectCard {
    pub id: ProjectId,
    pub title: String,
    pub description: String,
    /// The other names the project answers to, in the order they were added.
    pub aliases: Vec<String>,
    /// The project it is a sub-project of; a parent has none.
    pub parent: Option<ProjectId>,
    pub archived: bool,
    /// Tasks of the project that are not done (its own, a parent's sub-projects' not included).
    pub open: u32,
    pub done: u32,
    /// Memos whose result names the project.
    pub memos: u32,
    /// The stamp every edit of the project carries back.
    pub changed: UnixSecs,
}

impl fmt::Debug for ProjectCard {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProjectCard")
            .field("id", &self.id)
            .field("archived", &self.archived)
            .field("open", &self.open)
            .field("done", &self.done)
            .field("memos", &self.memos)
            .finish_non_exhaustive()
    }
}

impl ProjectCard {
    /// `Inbox` cannot be renamed, archived, merged away or deleted.
    pub fn is_inbox(&self) -> bool {
        self.id == ProjectId::INBOX
    }

    pub fn tasks(&self) -> u32 {
        self.open.saturating_add(self.done)
    }

    /// The filled cells of the 10-segment bar, as the device draws them: tasks done of all, rounded
    /// down.
    pub fn progress_tenths(&self) -> u8 {
        let total = u64::from(self.tasks());
        let tenths = (u64::from(self.done) * 10).checked_div(total).unwrap_or(0);
        u8::try_from(tenths.min(10)).unwrap_or(10)
    }

    /// The match key of the title.
    pub fn key(&self) -> String {
        normalise::key(&self.title)
    }

    /// Whether `key` (a `normalise::key`) is the title's or an alias's.
    pub fn answers_to(&self, key: &str) -> bool {
        self.key() == key
            || self
                .aliases
                .iter()
                .any(|alias| normalise::key(alias) == key)
    }
}

/// A card in the list's tree: the counts of a parent are its own and its live
/// sub-projects', like the device's Projects screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Row<'a> {
    pub card: &'a ProjectCard,
    /// A sub-project, standing below its parent.
    pub child: bool,
    pub open: u32,
    pub done: u32,
}

impl Row<'_> {
    /// The filled cells of the bar for the row's own counts (a parent's: the whole family's).
    pub fn progress_tenths(&self) -> u8 {
        let total = u64::from(self.open) + u64::from(self.done);
        let tenths = (u64::from(self.done) * 10).checked_div(total).unwrap_or(0);
        u8::try_from(tenths.min(10)).unwrap_or(10)
    }
}

/// The cards that are not archived as the device lists them: in the order given, each parent
/// followed by its live sub-projects; a live sub-project whose parent is archived stands alone.
/// Archived cards are not here (the page lists them after the others, flat).
pub fn tree(cards: &[ProjectCard]) -> Vec<Row<'_>> {
    let live: Vec<&ProjectCard> = cards.iter().filter(|card| !card.archived).collect();
    let shown_parent = |card: &ProjectCard| {
        card.parent
            .filter(|parent| live.iter().any(|other| other.id == *parent))
    };
    let mut rows = Vec::with_capacity(live.len());
    for card in live
        .iter()
        .copied()
        .filter(|card| shown_parent(card).is_none())
    {
        let children = || {
            live.iter()
                .copied()
                .filter(|child| shown_parent(child) == Some(card.id))
        };
        let family = std::iter::once(card).chain(children());
        let (open, done) = family.fold((0u32, 0u32), |(o, d), c| {
            (o.saturating_add(c.open), d.saturating_add(c.done))
        });
        rows.push(Row {
            card,
            child: false,
            open,
            done,
        });
        rows.extend(children().map(|c| Row {
            card: c,
            child: true,
            open: c.open,
            done: c.done,
        }));
    }
    rows
}

/// The cards that are sub-projects of `id`, not archived, in the list's order.
pub fn children_of(cards: &[ProjectCard], id: ProjectId) -> Vec<&ProjectCard> {
    cards
        .iter()
        .filter(|card| card.parent == Some(id) && !card.archived)
        .collect()
}

/// One tag with the counts of its chip.
#[derive(Clone, PartialEq, Eq)]
pub struct TagChip {
    pub id: TagId,
    pub title: String,
    /// Memos whose result carries the tag.
    pub memos: u32,
    pub tasks: u32,
    /// The stamp every edit of the tag carries back.
    pub changed: UnixSecs,
}

impl fmt::Debug for TagChip {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TagChip")
            .field("id", &self.id)
            .field("memos", &self.memos)
            .field("tasks", &self.tasks)
            .finish_non_exhaustive()
    }
}

impl TagChip {
    /// The match key of the name: what the tag's URL carries.
    pub fn key(&self) -> String {
        normalise::key(&self.title)
    }

    pub fn uses(&self) -> u32 {
        self.memos.saturating_add(self.tasks)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(open: u32, done: u32) -> ProjectCard {
        ProjectCard {
            id: ProjectId::new(2).expect("id"),
            title: "Küche Umbau".to_string(),
            description: "secret plan".to_string(),
            aliases: vec!["Küche alt".to_string()],
            parent: None,
            archived: false,
            open,
            done,
            memos: 1,
            changed: UnixSecs::new(5),
        }
    }

    #[test]
    fn the_bar_fills_as_the_devices_does() {
        assert_eq!(card(0, 0).progress_tenths(), 0);
        assert_eq!(card(3, 0).progress_tenths(), 0);
        assert_eq!(card(2, 1).progress_tenths(), 3);
        assert_eq!(card(1, 2).progress_tenths(), 6);
        assert_eq!(card(0, 4).progress_tenths(), 10);
    }

    #[test]
    fn debug_never_prints_the_words() {
        let id = TagId::new(1).expect("id");
        let shown = format!(
            "{:?} {:?} {:?} {:?} {:?}",
            card(1, 1),
            TagChip {
                id,
                title: "Küche".to_string(),
                memos: 1,
                tasks: 2,
                changed: UnixSecs::new(1),
            },
            ProjectEdit::New {
                title: "Küche".to_string(),
                description: "secret plan".to_string(),
            },
            ProjectEdit::AddAlias {
                id: ProjectId::new(2).expect("id"),
                seen: UnixSecs::new(1),
                alias: "Küche alt".to_string(),
            },
            TagEdit::Rename {
                id,
                seen: UnixSecs::new(1),
                title: "Küche".to_string(),
            },
        );
        assert!(!shown.contains("Küche") && !shown.contains("secret") && !shown.contains("alt"));
        assert!(shown.contains("ProjectCard") && shown.contains("RenameTag(1)"));
    }

    #[test]
    fn a_key_is_the_normalised_name() {
        assert_eq!(card(0, 0).key(), "kuche umbau");
        assert!(!card(0, 0).is_inbox());
    }

    #[test]
    fn a_card_answers_to_its_name_and_its_aliases() {
        let card = card(0, 0);
        assert!(card.answers_to("kuche umbau") && card.answers_to("kuche alt"));
        assert!(!card.answers_to("kuche"));
    }
}
