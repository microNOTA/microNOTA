// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Lines on the card: the journal's `<json> <crc32>` records and the snapshot's header, item lines
//! and end line.
//!
//! The CRC-32 is the IEEE one (zlib, PNG), eight lowercase hex digits. A snapshot's CRC covers every
//! byte before its end line, newlines included.

use super::apply::{add_task, Snapshot};
use super::wire::{
    ChangeRow, End, EventRow, GoneRow, Header, Line, MemoRow, NextRow, PendRow, ProjectRow,
    QuestionRow, Record, TagRow, TaskRow,
};
use super::{Error, SNAPSHOT_KIND, SNAPSHOT_SCHEMA};
use crate::agenda::model::image::Tie as ImageTie;
use crate::agenda::model::Agenda;

type R<T> = Result<T, Error>;

const fn table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut n = 0;
    while n < 256 {
        let mut c = n as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 {
                0xEDB8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
            k += 1;
        }
        table[n] = c;
        n += 1;
    }
    table
}

static TABLE: [u32; 256] = table();

/// CRC-32 (IEEE 802.3) in pieces; `Crc32::of(b"123456789")` is `0xCBF43926`.
#[derive(Debug, Clone, Copy)]
pub struct Crc32(u32);

impl Crc32 {
    pub const fn new() -> Crc32 {
        Crc32(0xFFFF_FFFF)
    }

    pub fn update(&mut self, data: &[u8]) {
        for byte in data {
            let at = usize::from((self.0 as u8) ^ byte);
            self.0 = TABLE[at] ^ (self.0 >> 8);
        }
    }

    pub const fn finish(self) -> u32 {
        !self.0
    }

    pub fn of(data: &[u8]) -> u32 {
        let mut crc = Crc32::new();
        crc.update(data);
        crc.finish()
    }
}

impl Default for Crc32 {
    fn default() -> Self {
        Crc32::new()
    }
}

fn hex(crc: u32) -> String {
    format!("{crc:08x}")
}

fn parse_hex(text: &str) -> R<u32> {
    if text.len() != 8 {
        return Err(Error::Syntax);
    }
    u32::from_str_radix(text, 16).map_err(|_| Error::Syntax)
}

fn json<T: serde::Serialize>(value: &T) -> R<String> {
    serde_json::to_string(value).map_err(|_| Error::Syntax)
}

fn parse<'a, T: serde::Deserialize<'a>>(text: &'a str) -> R<T> {
    serde_json::from_str(text).map_err(|_| Error::Syntax)
}

// --- the journal ----------------------------------------------------------------------------

/// `body` as a line: `<body> <crc32 hex>` and a newline, written in one piece. The outbox's
/// lines use the same seal.
pub fn seal(body: &str) -> String {
    let crc = hex(Crc32::of(body.as_bytes()));
    format!("{body} {crc}\n")
}

/// The body of a sealed line (with or without its newline) when its checksum holds.
pub fn unseal(line: &str) -> R<&str> {
    let line = line.trim_end_matches(['\n', '\r']);
    let (body, crc) = line.rsplit_once(' ').ok_or(Error::Checksum)?;
    let crc = parse_hex(crc).map_err(|_| Error::Checksum)?;
    if Crc32::of(body.as_bytes()) != crc {
        return Err(Error::Checksum);
    }
    Ok(body)
}

/// A record as the line to append: `<json> <crc32 hex>` and a newline, written in one piece.
pub fn encode_record(rec: &Record) -> R<String> {
    Ok(seal(&json(rec)?))
}

/// A journal line (with or without its newline). A line whose checksum fails ends the journal
/// there: the caller drops it and what follows.
pub fn decode_record(line: &str) -> R<Record> {
    parse(unseal(line)?)
}

// --- the snapshot ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    Header,
    Projects,
    Tags,
    Tasks,
    Events,
    Memos,
    Questions,
    Changes,
    Gone,
    Pend,
    End,
    Done,
}

/// The snapshot's lines one at a time, each with its newline, the end line last. A caller writes
/// them as they come, so the whole file is never in memory twice.
pub struct SnapshotLines<'a> {
    agenda: &'a Agenda,
    seq: u64,
    stage: Stage,
    at: usize,
    count: usize,
    crc: Crc32,
}

/// The snapshot of `agenda` as of the journal's record `seq`.
pub fn snapshot_lines(agenda: &Agenda, seq: u64) -> SnapshotLines<'_> {
    SnapshotLines {
        agenda,
        seq,
        stage: Stage::Header,
        at: 0,
        count: 0,
        crc: Crc32::new(),
    }
}

impl SnapshotLines<'_> {
    fn row(&self) -> Option<Line> {
        let a = self.agenda;
        let at = self.at;
        match self.stage {
            Stage::Projects => a
                .projects()
                .nth(at)
                .map(|r| Line::Project(ProjectRow::of(a, r))),
            Stage::Tags => a.tags().nth(at).map(|r| Line::Tag(TagRow::of(a, r))),
            Stage::Tasks => a.tasks().nth(at).map(|r| Line::Task(TaskRow::of(a, r))),
            Stage::Events => a.events().nth(at).map(|r| Line::Event(EventRow::of(a, r))),
            Stage::Memos => a.memos().nth(at).map(|r| Line::Memo(MemoRow::of(a, r))),
            Stage::Questions => a
                .questions()
                .nth(at)
                .map(|r| Line::Question(QuestionRow::of(a, r))),
            Stage::Changes => a
                .changes()
                .nth(at)
                .map(|r| Line::Change(ChangeRow::of(a, r))),
            Stage::Gone => a.gone().get(at).map(|g| Line::Gone(GoneRow::of(a, g))),
            Stage::Pend => a
                .pending_creates()
                .get(at)
                .map(|p| Line::Pend(PendRow::of(p))),
            Stage::Header | Stage::End | Stage::Done => None,
        }
    }

    fn after(stage: Stage) -> Stage {
        match stage {
            Stage::Header => Stage::Projects,
            Stage::Projects => Stage::Tags,
            Stage::Tags => Stage::Tasks,
            Stage::Tasks => Stage::Events,
            Stage::Events => Stage::Memos,
            Stage::Memos => Stage::Questions,
            Stage::Questions => Stage::Changes,
            Stage::Changes => Stage::Gone,
            Stage::Gone => Stage::Pend,
            Stage::Pend | Stage::End | Stage::Done => Stage::End,
        }
    }

    /// Counts a line into the CRC.
    fn counted(&mut self, mut line: String) -> String {
        line.push('\n');
        self.crc.update(line.as_bytes());
        self.count += 1;
        line
    }
}

impl Iterator for SnapshotLines<'_> {
    type Item = R<String>;

    fn next(&mut self) -> Option<R<String>> {
        loop {
            match self.stage {
                Stage::Done => return None,
                Stage::End => {
                    self.stage = Stage::Done;
                    let end = End {
                        end: self.count,
                        crc: hex(self.crc.finish()),
                    };
                    return Some(json(&end).map(|mut line| {
                        line.push('\n');
                        line
                    }));
                }
                Stage::Header => {
                    self.stage = Stage::Projects;
                    let header = Header {
                        kind: SNAPSHOT_KIND.to_owned(),
                        schema: SNAPSHOT_SCHEMA,
                        seq: self.seq,
                        next: NextRow::of(self.agenda.next_ids()),
                    };
                    return Some(json(&header).map(|line| self.counted(line)));
                }
                stage => match self.row() {
                    Some(row) => {
                        self.at += 1;
                        return Some(json(&row).map(|line| self.counted(line)));
                    }
                    None => {
                        self.stage = Self::after(stage);
                        self.at = 0;
                    }
                },
            }
        }
    }
}

/// Reads a snapshot file. It is accepted only if it ends with a correct end line: the line count
/// and the CRC-32 of everything before it (a file cut short by a power loss has neither).
pub fn read_snapshot(text: &str) -> R<Snapshot> {
    let whole = text.strip_suffix('\n').ok_or(Error::Truncated)?;
    let (head, last) = whole.rsplit_once('\n').ok_or(Error::Truncated)?;
    let end: End = parse(last).map_err(|_| Error::Truncated)?;
    let covered = &text[..head.len() + 1];
    if parse_hex(&end.crc)? != Crc32::of(covered.as_bytes()) {
        return Err(Error::Checksum);
    }
    if head.split('\n').count() != end.end {
        return Err(Error::Truncated);
    }
    let mut lines = head.split('\n');
    let header: Header = parse(lines.next().ok_or(Error::Truncated)?)?;
    if header.kind != SNAPSHOT_KIND || header.schema != SNAPSHOT_SCHEMA {
        return Err(Error::Unsupported);
    }
    let mut agenda = Agenda::new();
    let mut parents = Vec::new();
    for line in lines {
        let line = parse_line(line)?;
        if let Line::Project(p) = &line {
            parents.extend(p.parent.map(|parent| (p.id, parent)));
        }
        restore(&mut agenda, line)?;
    }
    // A sub-project's line may come before its parent's: the parents are set when all are there.
    for (id, parent) in parents {
        super::apply::put_parent(&mut agenda, id, Some(parent))?;
    }
    agenda.set_next_ids(header.next.ids());
    Ok(Snapshot {
        seq: header.seq,
        agenda,
    })
}

/// What an image must be tied to: the snapshot file's length and the line count and
/// CRC-32 of its end line, which covers every line before it. `tail` is the file's last bytes, at
/// least its end line with the newline (the whole text qualifies); `None` where they are not an
/// end line. The lines before it are not read, so this is cheap on a megabyte file and does not
/// notice damage in the middle of it, which is the snapshot's own check at a text load.
pub fn snapshot_tie(len: u64, tail: &[u8]) -> Option<ImageTie> {
    let whole = tail.strip_suffix(b"\n")?;
    let last = match whole.iter().rposition(|&b| b == b'\n') {
        Some(at) => &whole[at + 1..],
        None if tail.len() as u64 == len => whole,
        None => return None,
    };
    let end: End = serde_json::from_slice(last).ok()?;
    Some(ImageTie {
        len: u32::try_from(len).ok()?,
        lines: u32::try_from(end.end).ok()?,
        crc: parse_hex(&end.crc).ok()?,
    })
}

/// The image of `agenda` tied to the snapshot `text` (its whole text, as [`snapshot_lines`] makes
/// it), for the compaction that writes both. `None` where `text` has no end line or is
/// too long for a tie.
pub fn snapshot_image(agenda: &Agenda, seq: u64, text: &str) -> Option<Vec<u8>> {
    let tie = snapshot_tie(text.len() as u64, text.as_bytes())?;
    Some(crate::agenda::model::image::encode(agenda, seq, tie))
}

/// An item line of the snapshot. The writer puts the tag first (`{"t":"task",…`), so the line's
/// first bytes name the row type and the line is read as that type: serde's own reading of the
/// tagged enum buffers the whole line into a map first. A line that does not start that way (a
/// hand-edited file, keys in another order) takes the derived reading, so what is accepted is
/// the same. The row types ignore the `t` key.
pub(super) fn parse_line(text: &str) -> R<Line> {
    let Some(rest) = text.strip_prefix(r#"{"t":""#) else {
        return parse(text);
    };
    let tag = rest.split_once('"').map_or("", |(tag, _)| tag);
    Ok(match tag {
        "task" => Line::Task(parse(text)?),
        "event" => Line::Event(parse(text)?),
        "memo" => Line::Memo(parse(text)?),
        "project" => Line::Project(parse(text)?),
        "tag" => Line::Tag(parse(text)?),
        "question" => Line::Question(parse(text)?),
        "change" => Line::Change(parse(text)?),
        "gone" => Line::Gone(parse(text)?),
        "pend" => Line::Pend(parse(text)?),
        _ => return parse(text),
    })
}

fn restore(a: &mut Agenda, line: Line) -> R<()> {
    match line {
        Line::Project(p) => {
            p.check()?;
            let id = super::import::project_id(p.id)?;
            a.restore_project(
                id,
                &p.title,
                &p.description,
                p.archived,
                p.order,
                crate::time::UnixSecs::new(p.changed),
            )?;
            super::apply::put_aliases(a, id, &p)?;
            super::apply::put_project_link(a, id, &p)?;
        }
        Line::Tag(t) => {
            t.check()?;
            a.restore_tag(
                super::import::tag_id(t.id)?,
                &t.title,
                crate::time::UnixSecs::new(t.changed),
            )?;
        }
        Line::Task(t) => {
            let task = t.build(a)?;
            add_task(a, task)?;
        }
        Line::Event(e) => {
            let event = e.build(a)?;
            a.restore_event(event)?;
        }
        Line::Memo(m) => {
            let memo = m.build(a)?;
            a.add_memo(memo)?;
        }
        Line::Question(q) => {
            let question = q.build(a)?;
            a.restore_question(question)?;
        }
        Line::Change(c) => {
            c.store(a)?;
        }
        Line::Gone(g) => {
            let gone = g.build(a)?;
            a.add_gone(gone)?;
        }
        Line::Pend(p) => a.set_pending(p.build()?)?,
    }
    Ok(())
}
