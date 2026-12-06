// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The binary image of the folded agenda: a cache of what `BASE.JSL` folds to, loaded instead of
//! parsing it.
//!
//! **Never the master copy.** The text snapshot and the journal stay the only truth; the image is
//! derived from the agenda at a compaction and is used only when it belongs to the snapshot now on
//! the card (the [`Tie`]) and checks. Anything else, [`decode`] refuses and the caller reads the
//! text as before.
//!
//! The layout, all integers little endian:
//!
//! * a 48-byte header: `PLAI`, the schema, the snapshot's `seq`, the [`Tie`] (length, line count and
//!   CRC-32 of `BASE.JSL`), and the sizes of the arena and the four pools, so a load reserves each
//!   block once and never grows it;
//! * the zone and model names, the seven next-id counters, then the tables in id order (projects,
//!   tags, tasks, events, memos, questions, changes, the items a delete kept, the parts of a
//!   change, then the connectors' tombstones and pending creates), each a `u32` count and its rows; a task,
//!   event or project row ends with its optional link, a reminder with its `other` flag (schema 5);
//! * a row holds its text and its lists inline (`u16` length, bytes; `u16` count, elements), so the
//!   image is read once, front to back, and every record gets its own copy of a list, as in the
//!   text path and in [`Agenda::compact`];
//! * the CRC-32 of everything before it.
//!
//! `encode`, `decode` and `Tie`; `journal::snapshot_tie` and `snapshot_image` make the tie and the image from
//! the folded agenda.
//!
//! `journal/tests/image.rs` compares the image's fold with the text's on random agendas; a new
//! field of `Task`, `Event`, `MemoRecord`, … must be added to the writer and the reader here and
//! `IMAGE_SCHEMA` raised (an image of another schema is ignored, the text is read).

use super::store::{Agenda, Table};
use super::{
    ChangeId, ChangeKind, ChangeRecord, DayWord, End, Event, EventId, Fields, ItemRef, Kept,
    KeptItem, MemoRecord, Origin, Part, Pending, Project, ProjectId, Question, QuestionId,
    Reminder, ReminderSpec, ReminderState, Series, SeriesId, Source, Sym, Tag, TagId, Task,
    TaskBody, TaskId, When,
};
use crate::agenda::arena::{Arena, Id, List, Pool, TextRef};
use crate::agenda::journal::Crc32;
use crate::agenda::model::NextIds;
use crate::agenda::series::{Rule, WeekdaySet};
use crate::connect::{Epoch, Gone, Link, Pending as CreatePending, Slot, What};
use crate::date::{CivilDate, Clock};
use crate::params::P_CAPACITY;
use crate::recording::RecordingId;
use crate::time::UnixSecs;
use crate::usage::MemoUsage;

/// The image format this code reads and writes.
pub const IMAGE_SCHEMA: u32 = 5;

const MAGIC: &[u8; 4] = b"PLAI";
const HEADER: usize = 48;
const CRC: usize = 4;

/// Which `BASE.JSL` an image was folded from: the file's length, its line count and the CRC-32 its
/// end line carries (which covers every line before it). The load reads the end line only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tie {
    pub len: u32,
    pub lines: u32,
    pub crc: u32,
}

/// Why an image was not used. None carries text from the data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageError {
    /// Not an image, or one of a schema this firmware does not know.
    Unsupported,
    /// Folded from another snapshot than the one on the card.
    Tie,
    /// The checksum does not match.
    Checksum,
    /// Cut short, or longer than its counts say.
    Truncated,
    /// A value the agenda cannot hold (a date that does not exist, a table out of order).
    Bad,
}

type R<T> = Result<T, ImageError>;

/// What the arena and the pools hold, counted while writing so the header can say it.
#[derive(Default)]
struct Sizes {
    text: usize,
    ids: usize,
    texts: usize,
    items: usize,
    reminders: usize,
}

// --- writing --------------------------------------------------------------------------------

struct Out<'a> {
    a: &'a Agenda,
    buf: Vec<u8>,
    sizes: Sizes,
}

impl Out<'_> {
    fn u8(&mut self, v: u8) {
        self.buf.push(v);
    }

    fn flag(&mut self, v: bool) {
        self.buf.push(u8::from(v));
    }

    fn u16(&mut self, v: u16) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    fn u32(&mut self, v: u32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    fn i64(&mut self, v: i64) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    fn count(&mut self, n: usize) {
        self.u32(u32::try_from(n).unwrap_or(u32::MAX));
    }

    fn str(&mut self, s: &str) {
        self.u16(u16::try_from(s.len()).unwrap_or(u16::MAX));
        self.buf.extend_from_slice(s.as_bytes());
        self.sizes.text += s.len();
    }

    fn text(&mut self, r: TextRef) {
        let a = self.a;
        self.str(a.text(r));
    }

    fn secs(&mut self, t: UnixSecs) {
        self.i64(t.get());
    }

    fn opt_secs(&mut self, t: Option<UnixSecs>) {
        self.flag(t.is_some());
        if let Some(t) = t {
            self.secs(t);
        }
    }

    /// A memo's usage: a presence flag, then the audio seconds (flag and value), the tokens and
    /// the three estimate marks as bits.
    fn memo_usage(&mut self, usage: Option<MemoUsage>) {
        self.flag(usage.is_some());
        let Some(u) = usage else {
            return;
        };
        self.flag(u.tx_s.is_some());
        self.u32(u.tx_s.unwrap_or(0));
        self.u32(u.tok_in);
        self.u32(u.tok_out);
        self.u8(u8::from(u.tx_est) | u8::from(u.in_est) << 1 | u8::from(u.out_est) << 2);
    }

    fn ids<T: Id>(&mut self, list: List<T>) {
        let a = self.a;
        self.u16(u16::try_from(list.len()).unwrap_or(u16::MAX));
        for id in a.ids(list) {
            self.u32(id.raw());
        }
        self.sizes.ids += list.len();
    }

    fn texts(&mut self, list: List<TextRef>) {
        let a = self.a;
        self.u16(u16::try_from(list.len()).unwrap_or(u16::MAX));
        for s in a.texts(list) {
            self.str(s);
        }
        self.sizes.texts += list.len();
    }

    fn items(&mut self, list: List<ItemRef>) {
        let a = self.a;
        self.u16(u16::try_from(list.len()).unwrap_or(u16::MAX));
        for item in a.items(list) {
            self.item(*item);
        }
        self.sizes.items += list.len();
    }

    fn reminders(&mut self, list: List<Reminder>) {
        let a = self.a;
        self.u16(u16::try_from(list.len()).unwrap_or(u16::MAX));
        for r in a.reminders(list) {
            self.reminder(*r);
        }
        self.sizes.reminders += list.len();
    }

    fn item(&mut self, item: ItemRef) {
        match item {
            ItemRef::Task(id) => {
                self.u8(0);
                self.u32(id.get());
            }
            ItemRef::Event(id) => {
                self.u8(1);
                self.u32(id.get());
            }
        }
    }

    fn date(&mut self, d: CivilDate) {
        self.u16(d.year());
        self.u8(d.month());
        self.u8(d.day());
    }

    fn clock(&mut self, c: Clock) {
        self.u8(c.hour());
        self.u8(c.minute());
    }

    fn opt_clock(&mut self, c: Option<Clock>) {
        self.flag(c.is_some());
        if let Some(c) = c {
            self.clock(c);
        }
    }

    fn when(&mut self, w: When) {
        self.date(w.date);
        self.opt_clock(w.clock);
        self.u16(w.zone.0);
    }

    fn opt_when(&mut self, w: Option<When>) {
        self.flag(w.is_some());
        if let Some(w) = w {
            self.when(w);
        }
    }

    fn origin(&mut self, o: Origin) {
        self.u8(match o {
            Origin::Explicit => 0,
            Origin::Relative => 1,
            Origin::Unknown => 2,
        });
    }

    fn source(&mut self, s: Source) {
        match s {
            Source::Page => self.u8(0),
            Source::Memo(id) => {
                self.u8(1);
                self.u32(id.number());
            }
            Source::Deleted => self.u8(2),
        }
    }

    fn reminder(&mut self, r: Reminder) {
        match r.spec {
            ReminderSpec::At { date, clock, zone } => {
                self.u8(0);
                self.date(date);
                self.clock(clock);
                self.u16(zone.0);
            }
            ReminderSpec::Before(minutes) => {
                self.u8(1);
                self.u32(minutes);
            }
        }
        match r.state {
            ReminderState::Pending => self.u8(0),
            ReminderState::Snoozed(at) => {
                self.u8(1);
                self.secs(at);
            }
            ReminderState::Dismissed => self.u8(2),
            ReminderState::Alerted => self.u8(3),
            ReminderState::Missed => self.u8(4),
        }
        self.flag(r.other);
    }

    fn link(&mut self, link: &Option<Link>) {
        self.flag(link.is_some());
        let Some(l) = link else { return };
        self.u8(l.slot.number());
        self.u32(l.epoch.get());
        self.text(l.id);
        self.text(l.version);
        self.secs(l.ds);
        self.text(l.href);
        self.text(l.occ);
    }

    fn gone(&mut self, g: &Gone) {
        self.u8(g.slot.number());
        self.u32(g.epoch.get());
        self.u8(match g.what {
            What::Task => 0,
            What::Event => 1,
            What::Project => 2,
        });
        for r in [g.id, g.version, g.href, g.occ, g.list] {
            self.text(r);
        }
        self.secs(g.at);
    }

    fn rule(&mut self, r: Rule) {
        match r {
            Rule::Days(n) => {
                self.u8(0);
                self.u16(n);
            }
            Rule::Weeks { n, weekdays } => {
                self.u8(1);
                self.u16(n);
                self.u8(weekdays.bits());
            }
            Rule::MonthDay(day) => {
                self.u8(2);
                self.u8(day);
            }
        }
    }

    fn body(&mut self, b: &TaskBody) {
        self.text(b.title);
        self.text(b.description);
        self.u32(b.project.get());
        self.ids(b.tags);
        self.u8(b.priority);
        self.opt_when(b.due);
        self.text(b.date_phrase);
        self.origin(b.date_origin);
        self.reminders(b.reminders);
    }

    fn task(&mut self, t: &Task) {
        self.u32(t.id.get());
        self.body(&t.body);
        self.flag(t.done);
        self.opt_secs(t.done_at);
        self.flag(t.series.is_some());
        if let Some(s) = t.series {
            self.u32(s.id.get());
            self.rule(s.rule);
        }
        self.source(t.source);
        self.secs(t.created);
        self.secs(t.changed);
        self.text(t.remote_id);
        self.link(&t.link);
    }

    fn end(&mut self, e: End) {
        match e {
            End::Point => self.u8(0),
            End::Until { date, clock } => {
                self.u8(1);
                self.date(date);
                self.opt_clock(clock);
            }
            End::Length(minutes) => {
                self.u8(2);
                self.u32(minutes);
            }
        }
    }

    fn event(&mut self, e: &Event) {
        self.u32(e.id.get());
        self.text(e.title);
        self.opt_when(e.start);
        self.end(e.end);
        self.text(e.place);
        self.texts(e.people);
        self.text(e.notes);
        self.reminders(e.reminders);
        self.text(e.date_phrase);
        self.origin(e.date_origin);
        self.source(e.source);
        self.secs(e.created);
        self.secs(e.changed);
        self.text(e.remote_id);
        self.link(&e.link);
    }

    fn kept_item(&mut self, k: &KeptItem) {
        match k {
            KeptItem::Task(t) => {
                self.u8(0);
                self.task(t);
            }
            KeptItem::Event(e) => {
                self.u8(1);
                self.event(e);
            }
        }
    }

    fn fields(&mut self, f: Fields) {
        match f {
            Fields::Done { done, done_at } => {
                self.u8(0);
                self.flag(done);
                self.opt_secs(done_at);
            }
            Fields::Due(due) => {
                self.u8(1);
                self.opt_when(due);
            }
            Fields::Span { start, end } => {
                self.u8(2);
                self.opt_when(start);
                self.end(end);
            }
            Fields::Whole => self.u8(3),
            Fields::Gone => self.u8(4),
        }
    }

    fn kind(&mut self, k: ChangeKind) {
        self.u8(match k {
            ChangeKind::Done => 0,
            ChangeKind::Reopen => 1,
            ChangeKind::RescheduleTask => 2,
            ChangeKind::RescheduleEvent => 3,
            ChangeKind::Delete => 4,
        });
    }

    fn pending(&mut self, p: &Pending) {
        match p {
            Pending::Change {
                kind,
                phrase,
                new_date,
                new_clock,
                origin,
            } => {
                self.u8(0);
                self.kind(*kind);
                self.text(*phrase);
                self.flag(new_date.is_some());
                if let Some(d) = new_date {
                    self.date(*d);
                }
                self.opt_clock(*new_clock);
                self.origin(*origin);
            }
            Pending::Series { task, rule } => {
                self.u8(1);
                self.body(task);
                self.flag(rule.is_some());
                if let Some(r) = rule {
                    self.rule(*r);
                }
            }
            Pending::Reminder { item, phrase } => {
                self.u8(2);
                self.item(*item);
                self.text(*phrase);
            }
            Pending::Day { word, began, other } => {
                self.u8(3);
                self.u8(match word {
                    DayWord::Tomorrow => 0,
                    DayWord::DayAfter => 1,
                });
                self.date(*began);
                self.date(*other);
            }
        }
    }

    fn table<T>(&mut self, rows: &[T], mut row: impl FnMut(&mut Self, &T)) {
        self.count(rows.len());
        for r in rows {
            row(self, r);
        }
    }

    fn sections(&mut self) {
        let a = self.a;
        self.count(a.zones.len());
        for z in &a.zones {
            self.text(*z);
        }
        self.count(a.models.len());
        for m in &a.models {
            self.text(*m);
        }
        let n = a.next_ids();
        for v in [
            n.task, n.event, n.project, n.tag, n.question, n.change, n.series,
        ] {
            self.u32(v);
        }
        self.table(&a.projects.rows, |o, p| {
            o.u32(p.id.get());
            o.text(p.title);
            o.text(p.key);
            o.text(p.description);
            o.texts(p.aliases);
            o.flag(p.archived);
            o.u32(p.order);
            o.secs(p.changed);
            o.u32(p.parent.map_or(0, Id::raw));
            o.link(&p.link);
        });
        self.table(&a.tags.rows, |o, t| {
            o.u32(t.id.get());
            o.text(t.name);
            o.text(t.key);
            o.secs(t.changed);
        });
        self.table(&a.tasks.rows, |o, t| o.task(t));
        self.table(&a.events.rows, |o, e| o.event(e));
        self.table(&a.memos.rows, |o, m| {
            o.u32(m.memo.number());
            o.text(m.title);
            o.texts(m.summary);
            o.ids(m.tags);
            o.texts(m.people);
            o.ids(m.projects);
            o.ids(m.tasks);
            o.ids(m.events);
            o.ids(m.changes);
            o.texts(m.notes);
            o.u16(m.model.0);
            o.u32(m.schema);
            o.secs(m.at);
            o.memo_usage(m.usage);
        });
        self.table(&a.questions.rows, |o, q| {
            o.u32(q.id.get());
            o.u32(q.memo.number());
            o.text(q.text);
            o.pending(&q.pending);
            o.items(q.candidates);
            o.flag(q.answer.is_some());
            if let Some(answer) = q.answer {
                o.u32(answer.number());
            }
            o.secs(q.asked);
            o.opt_secs(q.moment);
        });
        self.table(&a.changes.rows, |o, c| {
            o.u32(c.id.get());
            o.u32(c.memo.number());
            o.kind(c.kind);
            o.item(c.item);
            o.text(c.title);
            o.text(c.phrase);
            o.fields(c.before);
            o.fields(c.after);
            o.secs(c.at);
            o.secs(c.stamp);
            o.flag(c.undone);
        });
        self.table(&a.kept.rows, |o, k| {
            o.u32(k.change.get());
            o.u8(k.index);
            o.kept_item(&k.item);
        });
        self.table(&a.parts.rows, |o, p| {
            o.u32(p.change.get());
            o.u8(p.index);
            o.item(p.item);
            o.fields(p.before);
            o.fields(p.after);
            o.secs(p.stamp);
        });
        self.table(&a.gone, |o, g| o.gone(g));
        self.table(&a.pending, |o, p| {
            o.u8(p.slot.number());
            o.u32(p.epoch.get());
            o.u32(p.task.get());
            o.secs(p.at);
        });
    }
}

/// The image of `agenda` as of the journal's record `seq`, tied to the snapshot `tie` describes.
/// The bytes are read back in the order they are written; the agenda is not changed.
pub fn encode(agenda: &Agenda, seq: u64, tie: Tie) -> Vec<u8> {
    let mut out = Out {
        a: agenda,
        buf: Vec::with_capacity(agenda.footprint().used + HEADER + CRC),
        sizes: Sizes::default(),
    };
    out.buf.resize(HEADER, 0);
    out.sections();
    let s = &out.sizes;
    let mut head = Vec::with_capacity(HEADER);
    head.extend_from_slice(MAGIC);
    head.extend_from_slice(&IMAGE_SCHEMA.to_le_bytes());
    head.extend_from_slice(&seq.to_le_bytes());
    for v in [tie.len, tie.lines, tie.crc] {
        head.extend_from_slice(&v.to_le_bytes());
    }
    for v in [s.text, s.ids, s.texts, s.items, s.reminders] {
        head.extend_from_slice(&u32::try_from(v).unwrap_or(u32::MAX).to_le_bytes());
    }
    head.resize(HEADER, 0);
    out.buf[..HEADER].copy_from_slice(&head);
    let crc = Crc32::of(&out.buf);
    out.buf.extend_from_slice(&crc.to_le_bytes());
    out.buf
}

// --- reading --------------------------------------------------------------------------------

struct In<'a> {
    buf: &'a [u8],
    at: usize,
}

impl<'a> In<'a> {
    fn take(&mut self, n: usize) -> R<&'a [u8]> {
        let end = self.at.checked_add(n).ok_or(ImageError::Truncated)?;
        let bytes = self.buf.get(self.at..end).ok_or(ImageError::Truncated)?;
        self.at = end;
        Ok(bytes)
    }

    fn left(&self) -> usize {
        self.buf.len() - self.at
    }

    fn u8(&mut self) -> R<u8> {
        Ok(self.take(1)?[0])
    }

    fn flag(&mut self) -> R<bool> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(ImageError::Bad),
        }
    }

    fn u16(&mut self) -> R<u16> {
        let b = self.take(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    fn u32(&mut self) -> R<u32> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn i64(&mut self) -> R<i64> {
        let b = self.take(8)?;
        let mut raw = [0u8; 8];
        raw.copy_from_slice(b);
        Ok(i64::from_le_bytes(raw))
    }

    fn str(&mut self) -> R<&'a str> {
        let n = usize::from(self.u16()?);
        std::str::from_utf8(self.take(n)?).map_err(|_| ImageError::Bad)
    }
}

struct Dec<'a> {
    r: In<'a>,
    a: Agenda,
    refs: Vec<TextRef>,
    reminders: Vec<Reminder>,
}

fn nonzero<T>(raw: u32, make: fn(u32) -> Option<T>) -> R<T> {
    make(raw).ok_or(ImageError::Bad)
}

impl Dec<'_> {
    fn text(&mut self) -> R<TextRef> {
        let s = self.r.str()?;
        self.a.text.push(s).map_err(|_| ImageError::Bad)
    }

    fn secs(&mut self) -> R<UnixSecs> {
        Ok(UnixSecs::new(self.r.i64()?))
    }

    fn opt_secs(&mut self) -> R<Option<UnixSecs>> {
        if self.r.flag()? {
            Ok(Some(self.secs()?))
        } else {
            Ok(None)
        }
    }

    fn memo_usage(&mut self) -> R<Option<MemoUsage>> {
        if !self.r.flag()? {
            return Ok(None);
        }
        let has_secs = self.r.flag()?;
        let secs = self.r.u32()?;
        let (tok_in, tok_out) = (self.r.u32()?, self.r.u32()?);
        let bits = self.r.u8()?;
        if bits > 7 {
            return Err(ImageError::Bad);
        }
        Ok(Some(MemoUsage {
            tx_s: has_secs.then_some(secs),
            tok_in,
            tok_out,
            tx_est: bits & 1 != 0,
            in_est: bits & 2 != 0,
            out_est: bits & 4 != 0,
        }))
    }

    fn ids<T: Id>(&mut self) -> R<List<T>> {
        let n = usize::from(self.r.u16()?);
        let raw = self.r.take(n * 4)?;
        let span = self
            .a
            .ids
            .push_iter(
                raw.chunks_exact(4)
                    .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])),
            )
            .map_err(|_| ImageError::Bad)?;
        Ok(List::new(span))
    }

    fn texts(&mut self) -> R<List<TextRef>> {
        let n = usize::from(self.r.u16()?);
        self.refs.clear();
        for _ in 0..n {
            let r = self.text()?;
            self.refs.push(r);
        }
        let span = self
            .a
            .texts
            .push_list(&self.refs)
            .map_err(|_| ImageError::Bad)?;
        Ok(List::new(span))
    }

    fn items(&mut self) -> R<List<ItemRef>> {
        let n = usize::from(self.r.u16()?);
        let mut items = Vec::with_capacity(n.min(self.r.left()));
        for _ in 0..n {
            items.push(self.item()?);
        }
        let span = self
            .a
            .items
            .push_list(&items)
            .map_err(|_| ImageError::Bad)?;
        Ok(List::new(span))
    }

    fn reminder_list(&mut self) -> R<List<Reminder>> {
        let n = usize::from(self.r.u16()?);
        self.reminders.clear();
        for _ in 0..n {
            let r = self.reminder()?;
            self.reminders.push(r);
        }
        let span = self
            .a
            .reminders
            .push_list(&self.reminders)
            .map_err(|_| ImageError::Bad)?;
        Ok(List::new(span))
    }

    fn item(&mut self) -> R<ItemRef> {
        let tag = self.r.u8()?;
        let raw = self.r.u32()?;
        match tag {
            0 => Ok(ItemRef::Task(nonzero(raw, TaskId::new)?)),
            1 => Ok(ItemRef::Event(nonzero(raw, EventId::new)?)),
            _ => Err(ImageError::Bad),
        }
    }

    fn date(&mut self) -> R<CivilDate> {
        let year = self.r.u16()?;
        let month = self.r.u8()?;
        let day = self.r.u8()?;
        CivilDate::new(year, month, day).ok_or(ImageError::Bad)
    }

    fn clock(&mut self) -> R<Clock> {
        let hour = self.r.u8()?;
        let minute = self.r.u8()?;
        Clock::new(hour, minute).ok_or(ImageError::Bad)
    }

    fn opt_clock(&mut self) -> R<Option<Clock>> {
        if self.r.flag()? {
            Ok(Some(self.clock()?))
        } else {
            Ok(None)
        }
    }

    fn when(&mut self) -> R<When> {
        Ok(When {
            date: self.date()?,
            clock: self.opt_clock()?,
            zone: Sym(self.r.u16()?),
        })
    }

    fn opt_when(&mut self) -> R<Option<When>> {
        if self.r.flag()? {
            Ok(Some(self.when()?))
        } else {
            Ok(None)
        }
    }

    fn origin(&mut self) -> R<Origin> {
        match self.r.u8()? {
            0 => Ok(Origin::Explicit),
            1 => Ok(Origin::Relative),
            2 => Ok(Origin::Unknown),
            _ => Err(ImageError::Bad),
        }
    }

    fn recording(&mut self) -> R<RecordingId> {
        RecordingId::new(self.r.u32()?).ok_or(ImageError::Bad)
    }

    fn source(&mut self) -> R<Source> {
        match self.r.u8()? {
            0 => Ok(Source::Page),
            1 => Ok(Source::Memo(self.recording()?)),
            2 => Ok(Source::Deleted),
            _ => Err(ImageError::Bad),
        }
    }

    fn reminder(&mut self) -> R<Reminder> {
        let spec = match self.r.u8()? {
            0 => ReminderSpec::At {
                date: self.date()?,
                clock: self.clock()?,
                zone: Sym(self.r.u16()?),
            },
            1 => ReminderSpec::Before(self.r.u32()?),
            _ => return Err(ImageError::Bad),
        };
        let state = match self.r.u8()? {
            0 => ReminderState::Pending,
            1 => ReminderState::Snoozed(self.secs()?),
            2 => ReminderState::Dismissed,
            3 => ReminderState::Alerted,
            4 => ReminderState::Missed,
            _ => return Err(ImageError::Bad),
        };
        Ok(Reminder {
            spec,
            state,
            other: self.r.flag()?,
        })
    }

    fn slot(&mut self) -> R<Slot> {
        Slot::from_number(self.r.u8()?).ok_or(ImageError::Bad)
    }

    fn epoch(&mut self) -> R<Epoch> {
        Epoch::new(self.r.u32()?).ok_or(ImageError::Bad)
    }

    fn link(&mut self) -> R<Option<Link>> {
        if !self.r.flag()? {
            return Ok(None);
        }
        Ok(Some(Link {
            slot: self.slot()?,
            epoch: self.epoch()?,
            id: self.text()?,
            version: self.text()?,
            ds: self.secs()?,
            href: self.text()?,
            occ: self.text()?,
        }))
    }

    fn gone(&mut self) -> R<Gone> {
        Ok(Gone {
            slot: self.slot()?,
            epoch: self.epoch()?,
            what: match self.r.u8()? {
                0 => What::Task,
                1 => What::Event,
                2 => What::Project,
                _ => return Err(ImageError::Bad),
            },
            id: self.text()?,
            version: self.text()?,
            href: self.text()?,
            occ: self.text()?,
            list: self.text()?,
            at: self.secs()?,
        })
    }

    fn rule(&mut self) -> R<Rule> {
        match self.r.u8()? {
            0 => Ok(Rule::Days(self.r.u16()?)),
            1 => Ok(Rule::Weeks {
                n: self.r.u16()?,
                weekdays: WeekdaySet::from_bits(self.r.u8()?).ok_or(ImageError::Bad)?,
            }),
            2 => Ok(Rule::MonthDay(self.r.u8()?)),
            _ => Err(ImageError::Bad),
        }
    }

    fn body(&mut self) -> R<TaskBody> {
        Ok(TaskBody {
            title: self.text()?,
            description: self.text()?,
            project: nonzero(self.r.u32()?, ProjectId::new)?,
            tags: self.ids()?,
            priority: self.r.u8()?,
            due: self.opt_when()?,
            date_phrase: self.text()?,
            date_origin: self.origin()?,
            reminders: self.reminder_list()?,
        })
    }

    fn task(&mut self) -> R<Task> {
        let id = nonzero(self.r.u32()?, TaskId::new)?;
        let body = self.body()?;
        let done = self.r.flag()?;
        let done_at = self.opt_secs()?;
        let series = if self.r.flag()? {
            Some(Series {
                id: nonzero(self.r.u32()?, SeriesId::new)?,
                rule: self.rule()?,
            })
        } else {
            None
        };
        Ok(Task {
            id,
            body,
            done,
            done_at,
            series,
            source: self.source()?,
            created: self.secs()?,
            changed: self.secs()?,
            remote_id: self.text()?,
            link: self.link()?,
        })
    }

    fn end(&mut self) -> R<End> {
        match self.r.u8()? {
            0 => Ok(End::Point),
            1 => Ok(End::Until {
                date: self.date()?,
                clock: self.opt_clock()?,
            }),
            2 => Ok(End::Length(self.r.u32()?)),
            _ => Err(ImageError::Bad),
        }
    }

    fn event(&mut self) -> R<Event> {
        Ok(Event {
            id: nonzero(self.r.u32()?, EventId::new)?,
            title: self.text()?,
            start: self.opt_when()?,
            end: self.end()?,
            place: self.text()?,
            people: self.texts()?,
            notes: self.text()?,
            reminders: self.reminder_list()?,
            date_phrase: self.text()?,
            date_origin: self.origin()?,
            source: self.source()?,
            created: self.secs()?,
            changed: self.secs()?,
            remote_id: self.text()?,
            link: self.link()?,
        })
    }

    fn kept_item(&mut self) -> R<KeptItem> {
        match self.r.u8()? {
            0 => Ok(KeptItem::Task(self.task()?)),
            1 => Ok(KeptItem::Event(self.event()?)),
            _ => Err(ImageError::Bad),
        }
    }

    fn fields(&mut self) -> R<Fields> {
        match self.r.u8()? {
            0 => Ok(Fields::Done {
                done: self.r.flag()?,
                done_at: self.opt_secs()?,
            }),
            1 => Ok(Fields::Due(self.opt_when()?)),
            2 => Ok(Fields::Span {
                start: self.opt_when()?,
                end: self.end()?,
            }),
            3 => Ok(Fields::Whole),
            4 => Ok(Fields::Gone),
            _ => Err(ImageError::Bad),
        }
    }

    fn kind(&mut self) -> R<ChangeKind> {
        match self.r.u8()? {
            0 => Ok(ChangeKind::Done),
            1 => Ok(ChangeKind::Reopen),
            2 => Ok(ChangeKind::RescheduleTask),
            3 => Ok(ChangeKind::RescheduleEvent),
            4 => Ok(ChangeKind::Delete),
            _ => Err(ImageError::Bad),
        }
    }

    fn pending(&mut self) -> R<Pending> {
        match self.r.u8()? {
            0 => Ok(Pending::Change {
                kind: self.kind()?,
                phrase: self.text()?,
                new_date: if self.r.flag()? {
                    Some(self.date()?)
                } else {
                    None
                },
                new_clock: self.opt_clock()?,
                origin: self.origin()?,
            }),
            1 => Ok(Pending::Series {
                task: self.body()?,
                rule: if self.r.flag()? {
                    Some(self.rule()?)
                } else {
                    None
                },
            }),
            2 => Ok(Pending::Reminder {
                item: self.item()?,
                phrase: self.text()?,
            }),
            3 => Ok(Pending::Day {
                word: match self.r.u8()? {
                    0 => DayWord::Tomorrow,
                    1 => DayWord::DayAfter,
                    _ => return Err(ImageError::Bad),
                },
                began: self.date()?,
                other: self.date()?,
            }),
            _ => Err(ImageError::Bad),
        }
    }

    /// A table: the count, then the rows, which must come in strictly ascending key order (the
    /// agenda binary-searches them). `limit` is `P_CAPACITY` for the kinds it limits.
    fn table<T, K: Ord>(
        &mut self,
        limit: usize,
        key: fn(&T) -> K,
        mut row: impl FnMut(&mut Self) -> R<T>,
    ) -> R<Table<T>> {
        let n = usize::try_from(self.r.u32()?).map_err(|_| ImageError::Bad)?;
        if n > limit || n > self.r.left() {
            return Err(ImageError::Bad);
        }
        let mut rows: Vec<T> = Vec::with_capacity(n);
        for _ in 0..n {
            let next = row(self)?;
            if rows.last().is_some_and(|last| key(last) >= key(&next)) {
                return Err(ImageError::Bad);
            }
            rows.push(next);
        }
        Ok(Table { rows })
    }

    fn names(&mut self) -> R<Vec<TextRef>> {
        let n = usize::try_from(self.r.u32()?).map_err(|_| ImageError::Bad)?;
        if n > usize::from(u16::MAX) || n > self.r.left() {
            return Err(ImageError::Bad);
        }
        let mut names = Vec::with_capacity(n);
        for _ in 0..n {
            names.push(self.text()?);
        }
        Ok(names)
    }

    fn sections(&mut self) -> R<()> {
        let c = P_CAPACITY;
        self.a.zones = self.names()?;
        self.a.models = self.names()?;
        let next = NextIds {
            task: self.r.u32()?,
            event: self.r.u32()?,
            project: self.r.u32()?,
            tag: self.r.u32()?,
            question: self.r.u32()?,
            change: self.r.u32()?,
            series: self.r.u32()?,
        };
        self.a.projects = self.table(
            c.projects as usize + 1,
            |p: &Project| p.id,
            |d| {
                Ok(Project {
                    id: nonzero(d.r.u32()?, ProjectId::new)?,
                    title: d.text()?,
                    key: d.text()?,
                    description: d.text()?,
                    aliases: d.texts()?,
                    archived: d.r.flag()?,
                    order: d.r.u32()?,
                    changed: d.secs()?,
                    parent: ProjectId::new(d.r.u32()?),
                    link: d.link()?,
                })
            },
        )?;
        self.a.tags = self.table(
            c.tags as usize,
            |t: &Tag| t.id,
            |d| {
                Ok(Tag {
                    id: nonzero(d.r.u32()?, TagId::new)?,
                    name: d.text()?,
                    key: d.text()?,
                    changed: d.secs()?,
                })
            },
        )?;
        self.a.tasks = self.table(c.tasks as usize, |t: &Task| t.id, Self::task)?;
        self.a.events = self.table(c.events as usize, |e: &Event| e.id, Self::event)?;
        self.a.memos = self.table(
            c.memos as usize,
            |m: &MemoRecord| m.memo,
            |d| {
                Ok(MemoRecord {
                    memo: d.recording()?,
                    title: d.text()?,
                    summary: d.texts()?,
                    tags: d.ids()?,
                    people: d.texts()?,
                    projects: d.ids()?,
                    tasks: d.ids()?,
                    events: d.ids()?,
                    changes: d.ids()?,
                    notes: d.texts()?,
                    model: Sym(d.r.u16()?),
                    schema: d.r.u32()?,
                    at: d.secs()?,
                    usage: d.memo_usage()?,
                })
            },
        )?;
        self.a.questions = self.table(
            usize::MAX,
            |q: &Question| q.id,
            |d| {
                Ok(Question {
                    id: nonzero(d.r.u32()?, QuestionId::new)?,
                    memo: d.recording()?,
                    text: d.text()?,
                    pending: d.pending()?,
                    candidates: d.items()?,
                    answer: if d.r.flag()? {
                        Some(d.recording()?)
                    } else {
                        None
                    },
                    asked: d.secs()?,
                    moment: d.opt_secs()?,
                })
            },
        )?;
        self.a.changes = self.table(
            usize::MAX,
            |c: &ChangeRecord| c.id,
            |d| {
                Ok(ChangeRecord {
                    id: nonzero(d.r.u32()?, ChangeId::new)?,
                    memo: d.recording()?,
                    kind: d.kind()?,
                    item: d.item()?,
                    title: d.text()?,
                    phrase: d.text()?,
                    before: d.fields()?,
                    after: d.fields()?,
                    at: d.secs()?,
                    stamp: d.secs()?,
                    undone: d.r.flag()?,
                })
            },
        )?;
        self.a.kept = self.table(
            usize::MAX,
            |k: &Kept| (k.change, k.index),
            |d| {
                Ok(Kept {
                    change: nonzero(d.r.u32()?, ChangeId::new)?,
                    index: d.r.u8()?,
                    item: d.kept_item()?,
                })
            },
        )?;
        self.a.parts = self.table(
            usize::MAX,
            |p: &Part| (p.change, p.index),
            |d| {
                Ok(Part {
                    change: nonzero(d.r.u32()?, ChangeId::new)?,
                    index: d.r.u8()?,
                    item: d.item()?,
                    before: d.fields()?,
                    after: d.fields()?,
                    stamp: d.secs()?,
                })
            },
        )?;
        self.a.gone = self.rows(Self::gone)?;
        self.a.pending = self.rows(|d| {
            Ok(CreatePending {
                slot: d.slot()?,
                epoch: d.epoch()?,
                task: nonzero(d.r.u32()?, TaskId::new)?,
                at: d.secs()?,
            })
        })?;
        self.a.set_next_ids(next);
        Ok(())
    }

    /// A count and that many rows, in the order they were written (no key to keep ascending).
    fn rows<T>(&mut self, mut row: impl FnMut(&mut Self) -> R<T>) -> R<Vec<T>> {
        let n = usize::try_from(self.r.u32()?).map_err(|_| ImageError::Bad)?;
        if n > self.r.left() {
            return Err(ImageError::Bad);
        }
        let mut rows = Vec::with_capacity(n);
        for _ in 0..n {
            rows.push(row(self)?);
        }
        Ok(rows)
    }
}

/// The agenda an image holds, with the `seq` of the snapshot it was folded from, if the image is
/// ours, belongs to the snapshot `tie` describes and checks. Any other image is refused whole.
///
/// The cheap checks come first, so an image left behind by a compaction costs the checksum only
/// when it can be used. The sizes in the header reserve the arena and the pools once.
pub fn decode(bytes: &[u8], tie: Tie) -> R<(u64, Agenda)> {
    if bytes.len() < HEADER + CRC || &bytes[..4] != MAGIC {
        return Err(ImageError::Unsupported);
    }
    let mut head = In {
        buf: &bytes[..HEADER],
        at: 4,
    };
    if head.u32()? != IMAGE_SCHEMA {
        return Err(ImageError::Unsupported);
    }
    let seq = u64::from_le_bytes(head.take(8)?.try_into().map_err(|_| ImageError::Bad)?);
    let held = Tie {
        len: head.u32()?,
        lines: head.u32()?,
        crc: head.u32()?,
    };
    if held != tie {
        return Err(ImageError::Tie);
    }
    let (body, crc) = bytes.split_at(bytes.len() - CRC);
    if Crc32::of(body).to_le_bytes() != crc {
        return Err(ImageError::Checksum);
    }
    let mut size = || -> R<usize> { usize::try_from(head.u32()?).map_err(|_| ImageError::Bad) };
    let (text, ids, texts, items, reminders) = (size()?, size()?, size()?, size()?, size()?);
    let mut a = Agenda::new();
    a.text = Arena::with_capacity(text);
    a.ids = Pool::with_capacity(ids);
    a.texts = Pool::with_capacity(texts);
    a.items = Pool::with_capacity(items);
    a.reminders = Pool::with_capacity(reminders);
    a.projects.rows.clear();
    let mut dec = Dec {
        r: In {
            buf: body,
            at: HEADER,
        },
        a,
        refs: Vec::new(),
        reminders: Vec::new(),
    };
    dec.sections()?;
    if dec.r.left() != 0 || dec.a.project(ProjectId::INBOX).is_none() {
        return Err(ImageError::Bad);
    }
    Ok((seq, dec.a))
}
