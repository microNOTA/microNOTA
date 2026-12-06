// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The recording list: order, selection, scroll window and the small metadata cache.
//!
//! Pure data: the store thread scans the card and reports ids and metadata, this type decides what
//! is selected, which rows are visible and which metadata is still missing.

use std::collections::BTreeMap;
use std::ops::Range;

use crate::params::K_WINDOW;
use crate::recording::{Meta, RecordingId};

/// Which recording a freshly loaded list selects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Select {
    /// The newest recording.
    First,
    /// The recording selected before, if it is still there, else the newest.
    Keep,
    /// This recording (after a capture or a playback); if it is missing, as `Keep`.
    Id(RecordingId),
    /// After deleting this recording: the next older one, else the next newer one, else nothing.
    Neighbor(RecordingId),
}

/// The visible rows of the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Window {
    /// Index of the first visible row in the list.
    pub top: usize,
    /// Ids of the visible rows, newest first (at most `K_WINDOW` rows).
    pub rows: Vec<RecordingId>,
    /// Row of the selection within `rows`; `None` for an empty list.
    pub selected_row: Option<usize>,
    /// Whether the list goes on under the last visible row: the screen shows the hint of the
    /// next row there.
    pub more_below: bool,
}

/// Recordings newest first with one selected, plus the metadata of the rows near the selection.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ListModel {
    /// Strictly descending.
    ids: Vec<RecordingId>,
    /// `Some` exactly when `ids` is not empty, and then an element of `ids`.
    selected: Option<RecordingId>,
    /// Only ids inside the prefetch range of the selection.
    meta: BTreeMap<RecordingId, Meta>,
}

impl ListModel {
    pub fn new() -> ListModel {
        ListModel::default()
    }

    pub fn len(&self) -> usize {
        self.ids.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }

    pub fn ids(&self) -> &[RecordingId] {
        &self.ids
    }

    pub fn selected_id(&self) -> Option<RecordingId> {
        self.selected
    }

    /// Index of the selection in the list (0 = newest).
    pub fn selected_index(&self) -> Option<usize> {
        self.selected.and_then(|id| self.index_of(id))
    }

    /// 1-based position and total for the "n of N" line.
    pub fn position(&self) -> Option<(usize, usize)> {
        self.selected_index().map(|i| (i + 1, self.len()))
    }

    /// Replaces the list after a scan. The metadata cache is dropped (it is derived data); the
    /// caller fetches what [`ListModel::missing_meta`] reports.
    pub fn load(&mut self, ids: impl IntoIterator<Item = RecordingId>, select: Select) {
        let previous = self.selected;
        let mut ids: Vec<_> = ids.into_iter().collect();
        ids.sort_unstable();
        ids.reverse();
        ids.dedup();
        self.ids = ids;
        self.meta.clear();
        let kept = previous.filter(|&p| self.contains(p));
        self.selected = match select {
            Select::First => self.ids.first().copied(),
            Select::Keep => kept.or_else(|| self.ids.first().copied()),
            Select::Id(id) if self.contains(id) => Some(id),
            Select::Id(_) => kept.or_else(|| self.ids.first().copied()),
            Select::Neighbor(id) => self.neighbor_of(id),
        };
    }

    /// Adds a recording (a new capture); the selection stays on what it was.
    pub fn insert(&mut self, id: RecordingId) {
        let Err(at) = self.ids.binary_search_by(|p| id.cmp(p)) else {
            return;
        };
        self.ids.insert(at, id);
        if self.selected.is_none() {
            self.selected = Some(id);
        }
        self.evict();
    }

    /// Removes a recording (deleted, or found unusable). If it was selected the neighbor rule picks
    /// the new selection.
    pub fn remove(&mut self, id: RecordingId) {
        let Ok(at) = self.ids.binary_search_by(|p| id.cmp(p)) else {
            return;
        };
        self.ids.remove(at);
        self.meta.remove(&id);
        if self.selected == Some(id) {
            self.selected = self.neighbor_of(id);
        }
        self.evict();
    }

    /// Selects `id` if it is in the list.
    pub fn select(&mut self, id: RecordingId) -> bool {
        if !self.contains(id) {
            return false;
        }
        self.selected = Some(id);
        self.evict();
        true
    }

    /// Moves down the list (to an older recording), wrapping from the last to the first.
    /// `false` if nothing changed (empty list or a single recording).
    pub fn select_next(&mut self) -> bool {
        self.step(1)
    }

    /// Moves up the list (to a newer recording), wrapping from the first to the last.
    pub fn select_previous(&mut self) -> bool {
        self.step(self.len().saturating_sub(1))
    }

    /// The rows to draw: the selection with up to two rows above it, the window never scrolling past
    /// either end (top = clamp(selected − 2, 0, N − rows)).
    pub fn window(&self) -> Window {
        let Some(selected) = self.selected_index() else {
            return Window {
                top: 0,
                rows: Vec::new(),
                selected_row: None,
                more_below: false,
            };
        };
        let top = self.window_top(selected);
        let end = (top + usize::from(K_WINDOW.rows)).min(self.len());
        Window {
            top,
            rows: self.ids[top..end].to_vec(),
            selected_row: Some(selected - top),
            more_below: end < self.len(),
        }
    }

    /// The cached metadata of a recording near the selection.
    pub fn meta(&self, id: RecordingId) -> Option<&Meta> {
        self.meta.get(&id)
    }

    /// Stores fetched metadata. Ignored for a recording that is no longer in the list or lies
    /// outside the rows near the selection.
    pub fn insert_meta(&mut self, meta: Meta) {
        let Some(at) = self.index_of(meta.id()) else {
            return;
        };
        if self.cached_range().contains(&at) {
            self.meta.insert(meta.id(), meta);
        }
    }

    /// Recordings whose metadata is needed but not cached: the visible rows first, then the
    /// prefetch rows above and below, each group in list order (`StoreCmd::Fetch`).
    pub fn missing_meta(&self) -> Vec<RecordingId> {
        let Some(selected) = self.selected_index() else {
            return Vec::new();
        };
        let top = self.window_top(selected);
        let visible = top..(top + usize::from(K_WINDOW.rows)).min(self.len());
        let all = self.cached_range();
        let order = visible.clone().chain(all.filter(|i| !visible.contains(i)));
        order
            .map(|i| self.ids[i])
            .filter(|id| !self.meta.contains_key(id))
            .collect()
    }

    pub fn contains(&self, id: RecordingId) -> bool {
        self.index_of(id).is_some()
    }

    fn index_of(&self, id: RecordingId) -> Option<usize> {
        self.ids.binary_search_by(|p| id.cmp(p)).ok()
    }

    fn step(&mut self, by: usize) -> bool {
        let (Some(at), len) = (self.selected_index(), self.len()) else {
            return false;
        };
        let next = (at + by) % len;
        if next == at {
            return false;
        }
        self.selected = Some(self.ids[next]);
        self.evict();
        true
    }

    /// The next older recording than `id`, else the next newer one, else `None`. An entry equal to
    /// `id` counts as the older side.
    fn neighbor_of(&self, id: RecordingId) -> Option<RecordingId> {
        let first_not_newer = self.ids.partition_point(|&x| x > id);
        self.ids
            .get(first_not_newer)
            .or_else(|| first_not_newer.checked_sub(1).and_then(|i| self.ids.get(i)))
            .copied()
    }

    fn window_top(&self, selected: usize) -> usize {
        let rows = usize::from(K_WINDOW.rows);
        let above = (rows - 1) / 2;
        selected
            .saturating_sub(above)
            .min(self.len().saturating_sub(rows))
    }

    /// Indices whose metadata is worth keeping: the window plus `prefetch` rows on each side.
    fn cached_range(&self) -> Range<usize> {
        let Some(selected) = self.selected_index() else {
            return 0..0;
        };
        let top = self.window_top(selected);
        let bottom = (top + usize::from(K_WINDOW.rows)).min(self.len());
        let prefetch = usize::from(K_WINDOW.prefetch);
        top.saturating_sub(prefetch)..(bottom + prefetch).min(self.len())
    }

    fn evict(&mut self) {
        let range = self.cached_range();
        let keep: Vec<_> = range.map(|i| self.ids[i]).collect();
        self.meta.retain(|id, _| keep.contains(id));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn id(n: u32) -> RecordingId {
        RecordingId::new(n).expect("valid id")
    }

    fn ids(numbers: &[u32]) -> Vec<RecordingId> {
        numbers.iter().map(|&n| id(n)).collect()
    }

    fn model(numbers: &[u32], select: Select) -> ListModel {
        let mut m = ListModel::new();
        m.load(ids(numbers), select);
        m
    }

    /// Ids 1..=n (n = newest), selection moved to list index `at`.
    fn model_at(n: u32, at: usize) -> ListModel {
        let all: Vec<u32> = (1..=n).collect();
        let mut m = model(&all, Select::First);
        for _ in 0..at {
            m.select_next();
        }
        m
    }

    fn meta(n: u32) -> Meta {
        Meta::new(id(n), 44 + 32_000 * 10, None).expect("usable")
    }

    fn numbers(v: &[RecordingId]) -> Vec<u32> {
        v.iter().map(|i| i.number()).collect()
    }

    #[test]
    fn load_sorts_newest_first_and_drops_duplicates() {
        let m = model(&[3, 9, 1, 9, 5], Select::First);
        assert_eq!(numbers(m.ids()), [9, 5, 3, 1]);
        assert_eq!(m.selected_id(), Some(id(9)));
        assert_eq!(m.position(), Some((1, 4)));
    }

    #[test]
    fn an_empty_list_has_no_selection_and_ignores_navigation() {
        let mut m = model(&[], Select::First);
        assert!(m.is_empty());
        assert_eq!((m.selected_id(), m.position()), (None, None));
        assert!(!m.select_next());
        assert!(!m.select_previous());
        assert_eq!(m.window().rows, []);
        assert_eq!(m.window().selected_row, None);
        assert!(m.missing_meta().is_empty());
    }

    #[test]
    fn next_and_previous_wrap() {
        let mut m = model(&[3, 2, 1], Select::First);
        assert!(m.select_next());
        assert!(m.select_next());
        assert_eq!(m.selected_id(), Some(id(1)));
        assert!(m.select_next());
        assert_eq!(m.selected_id(), Some(id(3)));
        assert!(m.select_previous());
        assert_eq!(m.selected_id(), Some(id(1)));
        assert!(m.select_previous());
        assert_eq!(m.selected_id(), Some(id(2)));
    }

    #[test]
    fn a_single_recording_does_not_change_when_navigating() {
        let mut m = model(&[7], Select::First);
        assert!(!m.select_next());
        assert!(!m.select_previous());
        assert_eq!(m.selected_id(), Some(id(7)));
    }

    #[test]
    fn the_window_follows_the_selection_and_stops_at_both_ends() {
        for (at, top) in [
            (0, 0),
            (1, 0),
            (2, 0),
            (3, 1),
            (6, 4),
            (9, 6),
            (10, 6),
            (11, 6),
        ] {
            let w = model_at(12, at).window();
            assert_eq!(w.top, top, "selection at index {at}");
            assert_eq!(w.rows.len(), 6);
            assert_eq!(w.selected_row, Some(at - top));
        }
    }

    #[test]
    fn the_window_knows_whether_the_list_goes_on_under_its_last_row() {
        for (n, at, more) in [
            (12, 0, true),
            (12, 5, true),
            (12, 9, false),
            (12, 11, false),
            (7, 0, true),
            (7, 6, false),
            (6, 3, false),
            (1, 0, false),
        ] {
            assert_eq!(model_at(n, at).window().more_below, more, "{n}, at {at}");
        }
        assert!(!ListModel::new().window().more_below);
    }

    #[test]
    fn short_lists_show_every_row_from_the_top() {
        for n in 1..=6u32 {
            let m = model_at(n, (n - 1) as usize);
            let w = m.window();
            assert_eq!((w.top, w.rows.len()), (0, n as usize), "{n} recordings");
            assert_eq!(w.selected_row, Some(n as usize - 1));
        }
    }

    #[test]
    fn the_window_lists_the_visible_ids_newest_first() {
        let w = model_at(12, 5).window();
        assert_eq!(numbers(&w.rows), [9, 8, 7, 6, 5, 4]);
        assert_eq!(w.selected_row, Some(2));
    }

    #[test]
    fn after_a_capture_the_new_recording_is_selected() {
        let mut m = model(&[3, 2, 1], Select::First);
        m.select_next();
        m.load(ids(&[4, 3, 2, 1]), Select::Id(id(4)));
        assert_eq!(m.selected_id(), Some(id(4)));
        let mut empty = model(&[], Select::First);
        empty.load(ids(&[1]), Select::Id(id(1)));
        assert_eq!(empty.selected_id(), Some(id(1)));
    }

    #[test]
    fn a_missing_target_keeps_the_old_selection_or_falls_back_to_the_newest() {
        let mut m = model(&[3, 2, 1], Select::First);
        m.select_next();
        m.load(ids(&[3, 2, 1]), Select::Id(id(9)));
        assert_eq!(m.selected_id(), Some(id(2)));
        m.load(ids(&[3, 1]), Select::Id(id(9)));
        assert_eq!(m.selected_id(), Some(id(3)));
    }

    #[test]
    fn after_a_playback_the_same_recording_is_selected() {
        let mut m = model_at(8, 5);
        let playing = m.selected_id().expect("selected");
        m.load((1..=8).map(id), Select::Id(playing));
        assert_eq!(m.selected_id(), Some(playing));
        m.load((1..=8).map(id), Select::Keep);
        assert_eq!(m.selected_id(), Some(playing));
    }

    #[test]
    fn after_a_delete_the_next_older_is_selected() {
        let mut m = model(&[5, 4, 3, 2, 1], Select::First);
        m.load(ids(&[5, 4, 2, 1]), Select::Neighbor(id(3)));
        assert_eq!(m.selected_id(), Some(id(2)));
    }

    #[test]
    fn deleting_the_oldest_selects_the_next_newer() {
        let mut m = model(&[5, 4, 3], Select::First);
        m.load(ids(&[5, 4]), Select::Neighbor(id(3)));
        assert_eq!(m.selected_id(), Some(id(4)));
    }

    #[test]
    fn deleting_the_newest_selects_the_next_older() {
        let mut m = model(&[5, 4, 3], Select::First);
        m.load(ids(&[4, 3]), Select::Neighbor(id(5)));
        assert_eq!(m.selected_id(), Some(id(4)));
    }

    #[test]
    fn deleting_the_only_recording_leaves_an_empty_list() {
        let mut m = model(&[1], Select::First);
        m.load(ids(&[]), Select::Neighbor(id(1)));
        assert_eq!((m.selected_id(), m.len()), (None, 0));
    }

    #[test]
    fn a_failed_delete_keeps_the_recording_selected() {
        let mut m = model(&[3, 2, 1], Select::First);
        m.load(ids(&[3, 2, 1]), Select::Neighbor(id(2)));
        assert_eq!(m.selected_id(), Some(id(2)));
    }

    #[test]
    fn remove_applies_the_same_neighbor_rule_only_to_the_selection() {
        let mut m = model(&[5, 4, 3, 2, 1], Select::First);
        m.select_next();
        m.remove(id(2));
        assert_eq!(m.selected_id(), Some(id(4)));
        m.remove(id(4));
        assert_eq!(m.selected_id(), Some(id(3)));
        m.remove(id(1));
        m.remove(id(99));
        assert_eq!(numbers(m.ids()), [5, 3]);
        m.remove(id(3));
        assert_eq!(m.selected_id(), Some(id(5)));
        m.remove(id(5));
        assert_eq!((m.selected_id(), m.len()), (None, 0));
    }

    #[test]
    fn insert_keeps_the_selection_and_ignores_duplicates() {
        let mut m = model(&[5, 3, 1], Select::First);
        m.select_next();
        m.insert(id(4));
        m.insert(id(4));
        m.insert(id(9));
        assert_eq!(numbers(m.ids()), [9, 5, 4, 3, 1]);
        assert_eq!(m.selected_id(), Some(id(3)));
        let mut empty = ListModel::new();
        empty.insert(id(2));
        assert_eq!(empty.selected_id(), Some(id(2)));
    }

    #[test]
    fn select_by_id_needs_the_id_in_the_list() {
        let mut m = model(&[3, 2, 1], Select::First);
        assert!(m.select(id(2)));
        assert_eq!(m.selected_id(), Some(id(2)));
        assert!(!m.select(id(7)));
        assert_eq!(m.selected_id(), Some(id(2)));
    }

    #[test]
    fn missing_meta_lists_the_window_first_then_the_prefetch_rows() {
        let m = model_at(30, 10);
        // list: 30, 29, ..., window top index 8 -> ids 22..17, prefetch 3 above and 3 below
        let missing = m.missing_meta();
        assert_eq!(
            numbers(&missing),
            [22, 21, 20, 19, 18, 17, 25, 24, 23, 16, 15, 14]
        );
    }

    #[test]
    fn missing_meta_shrinks_as_meta_arrives_and_ignores_strangers() {
        let mut m = model_at(30, 10);
        m.insert_meta(meta(22));
        m.insert_meta(meta(15));
        m.insert_meta(meta(999));
        m.insert_meta(meta(1));
        assert_eq!(m.missing_meta().len(), 10);
        assert!(m.meta(id(22)).is_some());
        assert!(m.meta(id(1)).is_none());
        assert!(m.meta(id(999)).is_none());
    }

    #[test]
    fn short_lists_fetch_everything_and_empty_lists_nothing() {
        let m = model_at(3, 0);
        assert_eq!(numbers(&m.missing_meta()), [3, 2, 1]);
    }

    #[test]
    fn moving_the_selection_drops_meta_that_left_the_range_and_asks_for_the_new_rows() {
        let mut m = model_at(30, 10);
        for n in 14..=25 {
            m.insert_meta(meta(n));
        }
        assert!(m.missing_meta().is_empty());
        m.select_next();
        assert_eq!(numbers(&m.missing_meta()), [13]);
        assert!(m.meta(id(25)).is_none());
        assert!(m.meta(id(24)).is_some());
    }

    #[test]
    fn a_rescan_drops_the_cache() {
        let mut m = model_at(10, 0);
        m.insert_meta(meta(10));
        m.load((1..=10).map(id), Select::Keep);
        assert!(m.meta(id(10)).is_none());
    }

    #[derive(Debug, Clone)]
    enum Op {
        Insert(u32),
        Remove(u32),
        Next,
        Previous,
        Select(u32),
        Load(Vec<u32>, u8, u32),
        Meta(u32),
    }

    fn op() -> impl Strategy<Value = Op> {
        prop_oneof![
            (1u32..40).prop_map(Op::Insert),
            (1u32..40).prop_map(Op::Remove),
            Just(Op::Next),
            Just(Op::Previous),
            (1u32..40).prop_map(Op::Select),
            (prop::collection::vec(1u32..40, 0..30), 0u8..4, 1u32..40)
                .prop_map(|(v, k, n)| Op::Load(v, k, n)),
            (1u32..40).prop_map(Op::Meta),
        ]
    }

    fn apply(m: &mut ListModel, op: &Op) {
        match op {
            Op::Insert(n) => m.insert(id(*n)),
            Op::Remove(n) => m.remove(id(*n)),
            Op::Next => {
                m.select_next();
            }
            Op::Previous => {
                m.select_previous();
            }
            Op::Select(n) => {
                m.select(id(*n));
            }
            Op::Load(v, kind, n) => {
                let select = match kind {
                    0 => Select::First,
                    1 => Select::Keep,
                    2 => Select::Id(id(*n)),
                    _ => Select::Neighbor(id(*n)),
                };
                m.load(v.iter().map(|&x| id(x)), select);
            }
            Op::Meta(n) => m.insert_meta(meta(*n)),
        }
    }

    fn check(m: &ListModel) -> Result<(), TestCaseError> {
        prop_assert!(
            m.ids().windows(2).all(|w| w[0] > w[1]),
            "ids strictly descending"
        );
        prop_assert_eq!(m.selected_id().is_none(), m.is_empty());
        let w = m.window();
        if let Some(sel) = m.selected_id() {
            let index = m.selected_index().expect("selected is in the list");
            prop_assert_eq!(m.ids()[index], sel);
            prop_assert_eq!(m.position(), Some((index + 1, m.len())));
            let row = w.selected_row.expect("a selection has a row");
            prop_assert_eq!(w.rows[row], sel);
            prop_assert!(w.top + w.rows.len() <= m.len());
            prop_assert_eq!(w.rows.len(), m.len().min(usize::from(K_WINDOW.rows)));
            prop_assert_eq!(&m.ids()[w.top..w.top + w.rows.len()], &w.rows[..]);
        } else {
            prop_assert!(w.rows.is_empty());
        }
        let missing = m.missing_meta();
        prop_assert!(missing
            .iter()
            .all(|i| m.ids().contains(i) && m.meta(*i).is_none()));
        prop_assert!(m.meta.len() <= usize::from(K_WINDOW.rows + 2 * K_WINDOW.prefetch));
        prop_assert!(m.meta.keys().all(|i| m.ids().contains(i)));
        let wanted = m.meta.len() + missing.len();
        prop_assert_eq!(wanted, m.cached_range().len());
        Ok(())
    }

    proptest! {
        #[test]
        fn random_operations_keep_the_selection_and_window_valid(ops in prop::collection::vec(op(), 0..60)) {
            let mut m = ListModel::new();
            check(&m)?;
            for op in &ops {
                apply(&mut m, op);
                check(&m)?;
            }
        }

        #[test]
        fn navigating_a_full_circle_returns_to_the_start(n in 1u32..40, start in 0usize..40) {
            let mut m = model_at(n, start % n as usize);
            let before = m.selected_id();
            for _ in 0..n {
                m.select_next();
            }
            prop_assert_eq!(m.selected_id(), before);
            for _ in 0..n {
                m.select_previous();
            }
            prop_assert_eq!(m.selected_id(), before);
        }

        #[test]
        fn deleting_the_selection_selects_an_adjacent_recording(n in 2u32..40, at in 0usize..40) {
            let mut m = model_at(n, at % n as usize);
            let index = m.selected_index().expect("selected");
            let victim = m.selected_id().expect("selected");
            m.remove(victim);
            let new_index = m.selected_index().expect("list not empty");
            prop_assert_eq!(new_index, index.min(m.len() - 1));
        }
    }
}
