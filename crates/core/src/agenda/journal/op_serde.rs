// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `Serialize` and `Deserialize` of [`Record`] and [`Op`], written by hand.
//!
//! A record is one flat JSON object: its own keys (`seq`, `at`, `src`, `cmd`), `"op"` and the
//! operation's fields, some of them an [`Outcome`]'s eight lists spliced in. The derives for that
//! shape (an internally tagged enum under `flatten`) read the whole object into a buffer first and
//! then read every row type a second time out of the buffer, which put a copy of each row's reader
//! into the image. Here the object is read in one pass straight from the text, and the rows use the
//! readers every other line of the card already uses.
//!
//! What is written and what is accepted is what the derives wrote and accepted: keys in any order
//! (a key met before `"op"` is kept as text until the operation is known, then read like the rest),
//! unknown keys ignored, a field of another operation ignored, a repeated key an error, `src` that
//! is not a known word read as none, and the same defaults for the optional fields. The golden
//! tests of the journal hold every one of these.
//!
//! A new operation or field is a line in `read_op`, in `write_op` and (a new key) in `keys!`.

use std::fmt;

use serde::de::{self, DeserializeOwned, IgnoredAny, MapAccess, Visitor};
use serde::ser::{SerializeMap, Serializer};
use serde::{Deserialize, Deserializer, Serialize};

use super::wire::{
    ChangeRow, EventRow, Op, Outcome, ProjectRow, QuestionRow, Record, ReminderAddRow, Src, TagRow,
    TaskRow,
};

/// Every key of a record, its own and every operation's; a key nobody reads is `Other`.
macro_rules! keys {
    ($($variant:ident => $name:literal),+ $(,)?) => {
        #[derive(Clone, Copy, PartialEq, Eq)]
        enum Key {
            $($variant,)+
            Other,
        }

        impl Key {
            fn of(name: &str) -> Key {
                match name {
                    $($name => Key::$variant,)+
                    _ => Key::Other,
                }
            }

            fn name(self) -> &'static str {
                match self {
                    $(Key::$variant => $name,)+
                    Key::Other => "",
                }
            }
        }
    };
}

keys! {
    Seq => "seq", At => "at", Src => "src", Cmd => "cmd", Op => "op",
    Id => "id", Task => "task", Done => "done", DoneAt => "done_at", Tasks => "tasks",
    Delete => "delete", Event => "event", Project => "project", From => "from", Into => "into",
    Alias => "alias", Tag => "tag", Note => "note", Answer => "answer", N => "n", Item => "item",
    Index => "index", State => "state", Memo => "memo", KeepItems => "keep_items",
    Zone => "zone", Items => "items", C => "c", E => "e", Rows => "rows", List => "list",
    Ids => "ids", Occ => "occ", Renew => "renew", Events => "events", Same => "same",
    Projects => "projects", Tags => "tags", Questions => "questions", Changes => "changes",
    Reminders => "reminders", Notes => "notes",
}

impl<'de> Deserialize<'de> for Key {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Key, D::Error> {
        struct Name;

        impl Visitor<'_> for Name {
            type Value = Key;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a key")
            }

            fn visit_str<E: de::Error>(self, name: &str) -> Result<Key, E> {
                Ok(Key::of(name))
            }
        }

        d.deserialize_identifier(Name)
    }
}

/// The operations by the name written after `"op":`.
macro_rules! kinds {
    ($($variant:ident => $name:literal),+ $(,)?) => {
        #[derive(Clone, Copy)]
        enum Kind {
            $($variant,)+
        }

        impl Kind {
            fn of(name: &str) -> Option<Kind> {
                match name {
                    $($name => Some(Kind::$variant),)+
                    _ => None,
                }
            }
        }
    };
}

kinds! {
    Commit => "commit", TaskSet => "task.set", TaskDone => "task.done",
    TaskDelete => "task.delete", SeriesSet => "series.set", EventSet => "event.set",
    EventDelete => "event.delete", ProjectSet => "project.set", ProjectMerge => "project.merge",
    ProjectDelete => "project.delete", TagSet => "tag.set", TagMerge => "tag.merge",
    TagDelete => "tag.delete", QuestionDrop => "question.drop", QuestionTie => "question.tie",
    QuestionAnswer => "question.answer", QuestionYes => "question.yes",
    QuestionPick => "question.pick", ChangeUndo => "change.undo", Reminder => "reminder",
    MemoDelete => "memo.delete", ZoneReread => "zone.reread", ZoneUndo => "zone.undo",
    LinkSet => "link.set", LinkDrop => "link.drop", LinkGone => "link.gone",
    ConnPending => "conn.pending", ConnTrim => "conn.trim", Import => "import",
}

impl<'de> Deserialize<'de> for Kind {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Kind, D::Error> {
        struct Name;

        impl Visitor<'_> for Name {
            type Value = Kind;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an operation name")
            }

            fn visit_str<E: de::Error>(self, name: &str) -> Result<Kind, E> {
                Kind::of(name).ok_or_else(|| E::custom("an operation this firmware does not know"))
            }
        }

        d.deserialize_str(Name)
    }
}

/// A `src` word. One that is not a source (a later firmware's) reads as no source, so the record
/// still applies; `Record::source` then answers from the operation.
struct Lenient(Option<Src>);

impl<'de> Deserialize<'de> for Lenient {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Lenient, D::Error> {
        let word: Option<String> = Deserialize::deserialize(d)?;
        Ok(Lenient(match word.as_deref() {
            Some("voice") => Some(Src::Voice),
            Some("device") => Some(Src::Device),
            Some("page") => Some(Src::Page),
            Some("outlet") => Some(Src::Outlet),
            Some("connector") => Some(Src::Connector),
            _ => None,
        }))
    }
}

/// The record's own keys as they were met.
#[derive(Default)]
struct Head {
    seq: Option<u64>,
    at: Option<i64>,
    src: Option<Option<Src>>,
    cmd: Option<Option<String>>,
}

fn once<T, E: de::Error>(slot: &mut Option<T>, value: T, key: Key) -> Result<(), E> {
    match slot.replace(value) {
        Some(_) => Err(E::duplicate_field(key.name())),
        None => Ok(()),
    }
}

impl Head {
    fn take<'de, A: MapAccess<'de>>(&mut self, key: Key, map: &mut A) -> Result<(), A::Error> {
        match key {
            Key::Seq => once(&mut self.seq, map.next_value()?, key),
            Key::At => once(&mut self.at, map.next_value()?, key),
            Key::Src => once(&mut self.src, map.next_value::<Lenient>()?.0, key),
            _ => once(&mut self.cmd, map.next_value()?, key),
        }
    }
}

/// The keys of the line after `"op"`: first the ones that came before it, kept as text, then the
/// rest of the object. The record's own keys met on the way go to `head`.
struct Fields<A> {
    map: A,
    head: Head,
    early: std::vec::IntoIter<(Key, String)>,
    replay: Option<String>,
}

impl<'de, A: MapAccess<'de>> Fields<A> {
    fn next_key(&mut self) -> Result<Option<Key>, A::Error> {
        if let Some((key, text)) = self.early.next() {
            self.replay = Some(text);
            return Ok(Some(key));
        }
        while let Some(key) = self.map.next_key::<Key>()? {
            match key {
                Key::Seq | Key::At | Key::Src | Key::Cmd => self.head.take(key, &mut self.map)?,
                Key::Op => return Err(de::Error::duplicate_field("op")),
                _ => return Ok(Some(key)),
            }
        }
        Ok(None)
    }

    fn value<T: DeserializeOwned>(&mut self) -> Result<T, A::Error> {
        match self.replay.take() {
            Some(text) => T::deserialize(&mut serde_json::Deserializer::from_str(&text))
                .map_err(|_| de::Error::custom("a field of the wrong shape")),
            None => self.map.next_value(),
        }
    }

    fn skip(&mut self) -> Result<(), A::Error> {
        match self.replay.take() {
            Some(_) => Ok(()),
            None => self.map.next_value::<IgnoredAny>().map(drop),
        }
    }

    fn read<T: DeserializeOwned>(
        &mut self,
        key: Key,
        slot: &mut Option<T>,
    ) -> Result<(), A::Error> {
        let value = self.value()?;
        once(slot, value, key)
    }

    fn need<T>(&self, slot: Option<T>, key: Key) -> Result<T, A::Error> {
        slot.ok_or_else(|| de::Error::missing_field(key.name()))
    }
}

/// An [`Outcome`]'s lists while they are read.
#[derive(Default)]
struct OutcomeSlots {
    projects: Option<Vec<ProjectRow>>,
    tags: Option<Vec<TagRow>>,
    tasks: Option<Vec<TaskRow>>,
    events: Option<Vec<EventRow>>,
    changes: Option<Vec<ChangeRow>>,
    questions: Option<Vec<QuestionRow>>,
    reminders: Option<Vec<ReminderAddRow>>,
    notes: Option<Vec<String>>,
}

impl OutcomeSlots {
    fn takes(key: Key) -> bool {
        matches!(
            key,
            Key::Projects
                | Key::Tags
                | Key::Tasks
                | Key::Events
                | Key::Changes
                | Key::Questions
                | Key::Reminders
                | Key::Notes
        )
    }

    fn read<'de, A: MapAccess<'de>>(
        &mut self,
        f: &mut Fields<A>,
        key: Key,
    ) -> Result<(), A::Error> {
        match key {
            Key::Projects => f.read(key, &mut self.projects),
            Key::Tags => f.read(key, &mut self.tags),
            Key::Tasks => f.read(key, &mut self.tasks),
            Key::Events => f.read(key, &mut self.events),
            Key::Changes => f.read(key, &mut self.changes),
            Key::Questions => f.read(key, &mut self.questions),
            Key::Reminders => f.read(key, &mut self.reminders),
            _ => f.read(key, &mut self.notes),
        }
    }

    fn finish(self) -> Outcome {
        Outcome {
            projects: self.projects.unwrap_or_default(),
            tags: self.tags.unwrap_or_default(),
            tasks: self.tasks.unwrap_or_default(),
            events: self.events.unwrap_or_default(),
            changes: self.changes.unwrap_or_default(),
            questions: self.questions.unwrap_or_default(),
            reminders: self.reminders.unwrap_or_default(),
            notes: self.notes.unwrap_or_default(),
        }
    }
}

/// Reads the keys of one operation into its variant: `field: Key` is required, `field: Key = _`
/// takes the type's default when absent; `outcome name` also takes an [`Outcome`]'s lists.
macro_rules! op {
    (
        $f:ident, $variant:ident { $($field:ident : $key:ident $(= $default:tt)?),* $(,)? }
        $(, outcome $outcome:ident)?
    ) => {{
        $(let mut $field = None;)*
        $(let mut $outcome = OutcomeSlots::default();)?
        while let Some(key) = $f.next_key()? {
            match key {
                $(Key::$key => $f.read(key, &mut $field)?,)*
                $(key if OutcomeSlots::takes(key) => $outcome.read($f, key)?,)?
                _ => $f.skip()?,
            }
        }
        Op::$variant {
            $($field: op!(@got $f, $field, $key $(= $default)?),)*
            $(outcome: $outcome.finish(),)?
        }
    }};
    (@got $f:ident, $field:ident, $key:ident) => { $f.need($field, Key::$key)? };
    (@got $f:ident, $field:ident, $key:ident = _) => { $field.unwrap_or_default() };
}

fn read_op<'de, A: MapAccess<'de>>(kind: Kind, f: &mut Fields<A>) -> Result<Op, A::Error> {
    Ok(match kind {
        Kind::Commit => op!(f, Commit { memo: Memo }, outcome o),
        Kind::TaskSet => op!(f, TaskSet { task: Task }),
        Kind::TaskDone => op!(
            f,
            TaskDone {
                id: Id,
                done: Done,
                done_at: DoneAt = _
            }
        ),
        Kind::TaskDelete => op!(f, TaskDelete { id: Id }),
        Kind::SeriesSet => op!(
            f,
            SeriesSet {
                tasks: Tasks,
                delete: Delete = _
            }
        ),
        Kind::EventSet => op!(f, EventSet { event: Event }),
        Kind::EventDelete => op!(f, EventDelete { id: Id }),
        Kind::ProjectSet => op!(f, ProjectSet { project: Project }),
        Kind::ProjectMerge => op!(
            f,
            ProjectMerge {
                from: From,
                into: Into,
                alias: Alias = _
            }
        ),
        Kind::ProjectDelete => op!(f, ProjectDelete { id: Id }),
        Kind::TagSet => op!(f, TagSet { tag: Tag }),
        Kind::TagMerge => op!(
            f,
            TagMerge {
                from: From,
                into: Into
            }
        ),
        Kind::TagDelete => op!(f, TagDelete { id: Id }),
        Kind::QuestionDrop => op!(
            f,
            QuestionDrop {
                id: Id,
                note: Note = _
            }
        ),
        Kind::QuestionTie => op!(
            f,
            QuestionTie {
                id: Id,
                answer: Answer
            }
        ),
        Kind::QuestionAnswer => op!(f, QuestionAnswer { id: Id }, outcome o),
        Kind::QuestionYes => op!(f, QuestionYes { id: Id }, outcome o),
        Kind::QuestionPick => op!(f, QuestionPick { id: Id, n: N }, outcome o),
        Kind::ChangeUndo => op!(f, ChangeUndo { id: Id }),
        Kind::Reminder => op!(
            f,
            Reminder {
                item: Item,
                index: Index,
                state: State
            }
        ),
        Kind::MemoDelete => op!(
            f,
            MemoDelete {
                memo: Memo,
                keep_items: KeepItems
            }
        ),
        Kind::ZoneReread => op!(
            f,
            ZoneReread {
                id: Id,
                zone: Zone,
                items: Items
            }
        ),
        Kind::ZoneUndo => op!(
            f,
            ZoneUndo {
                id: Id,
                items: Items
            }
        ),
        Kind::LinkSet => op!(
            f,
            LinkSet {
                c: C,
                e: E,
                rows: Rows
            }
        ),
        Kind::LinkDrop => op!(
            f,
            LinkDrop {
                c: C,
                e: E,
                list: List = _
            }
        ),
        Kind::LinkGone => {
            op!(
                f,
                LinkGone {
                    c: C,
                    ids: Ids,
                    occ: Occ = _,
                    renew: Renew = _
                }
            )
        }
        Kind::ConnPending => op!(
            f,
            ConnPending {
                c: C,
                e: E,
                task: Task
            }
        ),
        Kind::ConnTrim => op!(
            f,
            ConnTrim {
                c: C,
                events: Events
            }
        ),
        Kind::Import => op!(
            f,
            Import {
                from: From,
                same: Same,
                projects: Projects = _,
                tags: Tags = _,
                tasks: Tasks = _,
                events: Events = _,
                questions: Questions = _,
            }
        ),
    })
}

/// One pass over a record's object: the keys before `"op"` are kept, the operation's reader takes
/// them first and then the rest.
fn read_record<'de, A: MapAccess<'de>>(mut map: A) -> Result<(Head, Op), A::Error> {
    let mut head = Head::default();
    let mut early = Vec::new();
    let kind = loop {
        match map.next_key::<Key>()? {
            None => return Err(de::Error::missing_field("op")),
            Some(Key::Op) => break map.next_value::<Kind>()?,
            Some(key @ (Key::Seq | Key::At | Key::Src | Key::Cmd)) => head.take(key, &mut map)?,
            Some(Key::Other) => drop(map.next_value::<IgnoredAny>()?),
            Some(key) => early.push((key, map.next_value::<serde_json::Value>()?.to_string())),
        }
    };
    let mut fields = Fields {
        map,
        head,
        early: early.into_iter(),
        replay: None,
    };
    let op = read_op(kind, &mut fields)?;
    Ok((fields.head, op))
}

struct Object;

impl<'de> Visitor<'de> for Object {
    type Value = (Head, Op);

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a journal record")
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<(Head, Op), A::Error> {
        read_record(map)
    }
}

impl<'de> Deserialize<'de> for Record {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Record, D::Error> {
        let (head, op) = d.deserialize_map(Object)?;
        let missing = |key: Key| <D::Error as de::Error>::missing_field(key.name());
        Ok(Record {
            seq: head.seq.ok_or_else(|| missing(Key::Seq))?,
            at: head.at.ok_or_else(|| missing(Key::At))?,
            src: head.src.flatten(),
            cmd: head.cmd.flatten(),
            op,
        })
    }
}

impl<'de> Deserialize<'de> for Op {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Op, D::Error> {
        d.deserialize_map(Object).map(|(_, op)| op)
    }
}

fn put<M: SerializeMap, T: Serialize + ?Sized>(
    m: &mut M,
    key: Key,
    value: &T,
) -> Result<(), M::Error> {
    m.serialize_entry(key.name(), value)
}

fn put_outcome<M: SerializeMap>(m: &mut M, o: &Outcome) -> Result<(), M::Error> {
    if !o.projects.is_empty() {
        put(m, Key::Projects, &o.projects)?;
    }
    if !o.tags.is_empty() {
        put(m, Key::Tags, &o.tags)?;
    }
    if !o.tasks.is_empty() {
        put(m, Key::Tasks, &o.tasks)?;
    }
    if !o.events.is_empty() {
        put(m, Key::Events, &o.events)?;
    }
    if !o.changes.is_empty() {
        put(m, Key::Changes, &o.changes)?;
    }
    if !o.questions.is_empty() {
        put(m, Key::Questions, &o.questions)?;
    }
    if !o.reminders.is_empty() {
        put(m, Key::Reminders, &o.reminders)?;
    }
    if !o.notes.is_empty() {
        put(m, Key::Notes, &o.notes)?;
    }
    Ok(())
}

fn write_op<M: SerializeMap>(m: &mut M, op: &Op) -> Result<(), M::Error> {
    put(m, Key::Op, op.name())?;
    match op {
        Op::Commit { memo, outcome } => {
            put(m, Key::Memo, memo)?;
            put_outcome(m, outcome)
        }
        Op::TaskSet { task } => put(m, Key::Task, task),
        Op::TaskDone { id, done, done_at } => {
            put(m, Key::Id, id)?;
            put(m, Key::Done, done)?;
            match done_at {
                Some(at) => put(m, Key::DoneAt, at),
                None => Ok(()),
            }
        }
        Op::TaskDelete { id }
        | Op::EventDelete { id }
        | Op::ProjectDelete { id }
        | Op::TagDelete { id }
        | Op::ChangeUndo { id } => put(m, Key::Id, id),
        Op::SeriesSet { tasks, delete } => {
            put(m, Key::Tasks, tasks)?;
            if delete.is_empty() {
                return Ok(());
            }
            put(m, Key::Delete, delete)
        }
        Op::EventSet { event } => put(m, Key::Event, event),
        Op::ProjectSet { project } => put(m, Key::Project, project),
        Op::ProjectMerge { from, into, alias } => {
            put(m, Key::From, from)?;
            put(m, Key::Into, into)?;
            if *alias {
                put(m, Key::Alias, alias)?;
            }
            Ok(())
        }
        Op::TagSet { tag } => put(m, Key::Tag, tag),
        Op::TagMerge { from, into } => {
            put(m, Key::From, from)?;
            put(m, Key::Into, into)
        }
        Op::QuestionDrop { id, note } => {
            put(m, Key::Id, id)?;
            if note.is_empty() {
                return Ok(());
            }
            put(m, Key::Note, note)
        }
        Op::QuestionTie { id, answer } => {
            put(m, Key::Id, id)?;
            put(m, Key::Answer, answer)
        }
        Op::QuestionAnswer { id, outcome } | Op::QuestionYes { id, outcome } => {
            put(m, Key::Id, id)?;
            put_outcome(m, outcome)
        }
        Op::QuestionPick { id, n, outcome } => {
            put(m, Key::Id, id)?;
            put(m, Key::N, n)?;
            put_outcome(m, outcome)
        }
        Op::Reminder { item, index, state } => {
            put(m, Key::Item, item)?;
            put(m, Key::Index, index)?;
            put(m, Key::State, state)
        }
        Op::MemoDelete { memo, keep_items } => {
            put(m, Key::Memo, memo)?;
            put(m, Key::KeepItems, keep_items)
        }
        Op::ZoneReread { id, zone, items } => {
            put(m, Key::Id, id)?;
            put(m, Key::Zone, zone)?;
            put(m, Key::Items, items)
        }
        Op::ZoneUndo { id, items } => {
            put(m, Key::Id, id)?;
            put(m, Key::Items, items)
        }
        Op::LinkSet { c, e, rows } => {
            put(m, Key::C, c)?;
            put(m, Key::E, e)?;
            put(m, Key::Rows, rows)
        }
        Op::LinkDrop { c, e, list } => {
            put(m, Key::C, c)?;
            put(m, Key::E, e)?;
            match list {
                Some(list) => put(m, Key::List, list),
                None => Ok(()),
            }
        }
        Op::LinkGone { c, ids, occ, renew } => {
            put(m, Key::C, c)?;
            put(m, Key::Ids, ids)?;
            if !occ.is_empty() {
                put(m, Key::Occ, occ)?;
            }
            if renew.is_empty() {
                return Ok(());
            }
            put(m, Key::Renew, renew)
        }
        Op::ConnPending { c, e, task } => {
            put(m, Key::C, c)?;
            put(m, Key::E, e)?;
            put(m, Key::Task, task)
        }
        Op::ConnTrim { c, events } => {
            put(m, Key::C, c)?;
            put(m, Key::Events, events)
        }
        Op::Import {
            from,
            same,
            projects,
            tags,
            tasks,
            events,
            questions,
        } => {
            put(m, Key::From, from)?;
            put(m, Key::Same, same)?;
            if !projects.is_empty() {
                put(m, Key::Projects, projects)?;
            }
            if !tags.is_empty() {
                put(m, Key::Tags, tags)?;
            }
            if !tasks.is_empty() {
                put(m, Key::Tasks, tasks)?;
            }
            if !events.is_empty() {
                put(m, Key::Events, events)?;
            }
            if questions.is_empty() {
                return Ok(());
            }
            put(m, Key::Questions, questions)
        }
    }
}

impl Serialize for Op {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut map = s.serialize_map(None)?;
        write_op(&mut map, self)?;
        map.end()
    }
}

impl Serialize for Record {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut map = s.serialize_map(None)?;
        put(&mut map, Key::Seq, &self.seq)?;
        put(&mut map, Key::At, &self.at)?;
        if let Some(src) = &self.src {
            put(&mut map, Key::Src, src)?;
        }
        if let Some(cmd) = &self.cmd {
            put(&mut map, Key::Cmd, cmd)?;
        }
        write_op(&mut map, &self.op)?;
        map.end()
    }
}
