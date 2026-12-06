// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Compacting the arena and the pools: what an edit or a deletion left behind is dropped, everything
//! live is copied into fresh blocks (done with the snapshot).
//!
//! Compaction also gives every record its own copy of a list another record shared (the instances
//! of a series), which is what a reminder list's in-place states need.

use std::mem::take;

use super::store::Agenda;
use super::{Event, ItemRef, KeptItem, Pending, Reminder, TaskBody};
use crate::agenda::arena::{Arena, Id, List, Pool, TextRef};
use crate::connect::Link;

/// The old blocks (`from_*`) and the new ones being filled (`to_*`).
#[derive(Default)]
struct Mover {
    from_text: Arena,
    to_text: Arena,
    from_ids: Pool<u32>,
    to_ids: Pool<u32>,
    from_texts: Pool<TextRef>,
    to_texts: Pool<TextRef>,
    from_items: Pool<ItemRef>,
    to_items: Pool<ItemRef>,
    from_reminders: Pool<Reminder>,
    to_reminders: Pool<Reminder>,
}

impl Mover {
    fn text(&mut self, r: TextRef) -> TextRef {
        self.to_text.copy_from(&self.from_text, r)
    }

    fn ids<T: Id>(&mut self, list: List<T>) -> List<T> {
        List::new(self.to_ids.copy_from(&self.from_ids, list.span))
    }

    fn texts(&mut self, list: List<TextRef>) -> List<TextRef> {
        let span = self.to_texts.copy_from(&self.from_texts, list.span);
        for r in self.to_texts.get_mut(span) {
            *r = self.to_text.copy_from(&self.from_text, *r);
        }
        List::new(span)
    }

    fn items(&mut self, list: List<ItemRef>) -> List<ItemRef> {
        List::new(self.to_items.copy_from(&self.from_items, list.span))
    }

    fn reminders(&mut self, list: List<Reminder>) -> List<Reminder> {
        List::new(self.to_reminders.copy_from(&self.from_reminders, list.span))
    }

    fn link(&mut self, link: &mut Option<Link>) {
        if let Some(l) = link {
            l.id = self.text(l.id);
            l.version = self.text(l.version);
            l.href = self.text(l.href);
            l.occ = self.text(l.occ);
        }
    }

    fn body(&mut self, b: &mut TaskBody) {
        b.title = self.text(b.title);
        b.description = self.text(b.description);
        b.tags = self.ids(b.tags);
        b.date_phrase = self.text(b.date_phrase);
        b.reminders = self.reminders(b.reminders);
    }

    fn event(&mut self, e: &mut Event) {
        e.title = self.text(e.title);
        e.place = self.text(e.place);
        e.people = self.texts(e.people);
        e.notes = self.text(e.notes);
        e.reminders = self.reminders(e.reminders);
        e.date_phrase = self.text(e.date_phrase);
        e.remote_id = self.text(e.remote_id);
        self.link(&mut e.link);
    }
}

impl Agenda {
    /// Rebuilds the arena and the pools from what the records still refer to. Returns the bytes
    /// freed. Every `TextRef` and `List` taken before is invalid afterwards.
    pub fn compact(&mut self) -> usize {
        let before = self.footprint().used;
        let mut mv = Mover {
            from_text: take(&mut self.text),
            from_ids: take(&mut self.ids),
            from_texts: take(&mut self.texts),
            from_items: take(&mut self.items),
            from_reminders: take(&mut self.reminders),
            ..Mover::default()
        };
        for r in self.zones.iter_mut().chain(self.models.iter_mut()) {
            *r = mv.text(*r);
        }
        for t in &mut self.tasks.rows {
            mv.body(&mut t.body);
            t.remote_id = mv.text(t.remote_id);
            mv.link(&mut t.link);
        }
        for e in &mut self.events.rows {
            mv.event(e);
        }
        for p in &mut self.projects.rows {
            p.title = mv.text(p.title);
            p.key = mv.text(p.key);
            p.description = mv.text(p.description);
            p.aliases = mv.texts(p.aliases);
            mv.link(&mut p.link);
        }
        for t in &mut self.tags.rows {
            t.name = mv.text(t.name);
            t.key = mv.text(t.key);
        }
        for m in &mut self.memos.rows {
            m.title = mv.text(m.title);
            m.summary = mv.texts(m.summary);
            m.tags = mv.ids(m.tags);
            m.people = mv.texts(m.people);
            m.projects = mv.ids(m.projects);
            m.tasks = mv.ids(m.tasks);
            m.events = mv.ids(m.events);
            m.changes = mv.ids(m.changes);
            m.notes = mv.texts(m.notes);
        }
        for q in &mut self.questions.rows {
            q.text = mv.text(q.text);
            q.candidates = mv.items(q.candidates);
            match &mut q.pending {
                Pending::Change { phrase, .. } | Pending::Reminder { phrase, .. } => {
                    *phrase = mv.text(*phrase);
                }
                Pending::Series { task, .. } => mv.body(task),
                Pending::Day { .. } => {}
            }
        }
        for c in &mut self.changes.rows {
            c.title = mv.text(c.title);
            c.phrase = mv.text(c.phrase);
        }
        for k in &mut self.kept.rows {
            match &mut k.item {
                KeptItem::Task(t) => {
                    mv.body(&mut t.body);
                    t.remote_id = mv.text(t.remote_id);
                    mv.link(&mut t.link);
                }
                KeptItem::Event(e) => mv.event(e),
            }
        }
        for g in &mut self.gone {
            g.id = mv.text(g.id);
            g.version = mv.text(g.version);
            g.href = mv.text(g.href);
            g.occ = mv.text(g.occ);
            g.list = mv.text(g.list);
        }
        self.text = mv.to_text;
        self.ids = mv.to_ids;
        self.texts = mv.to_texts;
        self.items = mv.to_items;
        self.reminders = mv.to_reminders;
        before.saturating_sub(self.footprint().used)
    }
}
