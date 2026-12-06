// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The data file: `{"format":1,"kind":"nota-data","device":…,"exported":…,"settings":{…},
//! "connections":{…},"agenda":{…},"memos":[…],"usage":{…}}`.
//!
//! The file is written in three kinds of piece so that no part of it is held whole beyond the
//! agenda's own size: [`front`] is everything up to the first memo, made in one
//! read of the agenda; a [`MemoPart`] is one memo, its record and its transcript escaped as the
//! buffer has room; [`tail`] closes the list and adds the usage.
//!
//! **No secret and no address can get in**: [`ExportSettings`] has no field for a
//! Wi-Fi password, the API key, the outlet token or URL (a webhook's path is a secret too), the
//! page password or an API token, so a caller cannot hand one over. Every word is escaped by
//! `serde_json` or by [`MemoPart`]'s own escape. The records are `outlet::wire`'s,
//! so the file shows the shapes of the events and the API.
//!
//! `connections` shows each connection's kind, address (user info cut by
//! `ConnSettings::url_for_export`), user, label, tenant and two flags; an import reads none of it.
//!
//! `front(&Head, &ExportSettings, &Agenda)` writes the head, the settings and the agenda in full, up to
//! `"memos":[`; `MemoPart` is one memo's record and its whole transcript escaped as the buffer has room;
//! `tail(&Months)`. `ExportSettings` has no field for a secret or the outlet's address;
//! `OutletChoices::of(&OutletForm)`; the schema is `docs/outlet/schema/data.json`.

use std::io;

use serde::Serialize;

use crate::agenda::model::{Agenda, ProjectId};
use crate::connect::{ConnSettings, Slot};
use crate::nav::{RailMode, Shortcut};
use crate::outlet::derive::Switches;
use crate::outlet::settings::OutletForm;
use crate::outlet::wire::json::write;
use crate::outlet::wire::{text, EventKind, EventRecord, MemoRecord, QuestionRecord, TaskRecord};
use crate::params::K_OUT_FORMAT;
use crate::settings::{DrawMode, Reminders, UiSettings, ZoneName};
use crate::time::UnixSecs;
use crate::usage::{Months, Prices};
use crate::vocab::Vocabulary;
use crate::volume::VolumeLevel;

/// The file's `kind`: what a reader checks before it trusts the rest.
pub const KIND: &str = "nota-data";

/// What the head of the file says of the device and the export.
#[derive(Debug, Clone, Copy)]
pub struct Head<'a> {
    /// The device's name (the host name), by which a merge knows a file is its own.
    pub device: &'a str,
    /// The export time; `None` while the clock is not set.
    pub exported: Option<UnixSecs>,
}

/// The outlet's choices that go into the file: the kinds, transcripts, audio and pull. **Not**
/// `OUTLET` on or off and not the address: an import must not turn a sender on towards an
/// address nobody entered (and a webhook's path is a secret).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutletChoices {
    pub switches: Switches,
    pub transcripts: bool,
    pub audio: bool,
    pub pull: bool,
}

impl OutletChoices {
    /// The choices of a saved form; its `on` and `url` are left behind.
    pub fn of(form: &OutletForm) -> OutletChoices {
        OutletChoices {
            switches: form.switches,
            transcripts: form.transcripts,
            audio: form.audio,
            pull: form.pull,
        }
    }

    /// `form` with these choices: its `on` and `url` stay (an import never turns a sender on or
    /// points it somewhere).
    pub fn onto(&self, form: &OutletForm) -> OutletForm {
        OutletForm {
            switches: self.switches,
            transcripts: self.transcripts,
            audio: self.audio,
            pull: self.pull,
            ..form.clone()
        }
    }
}

/// The settings the file holds. A plain value with no place for a secret; the
/// vocabulary list is the user's own words, not a secret.
#[derive(Debug, Clone, PartialEq)]
pub struct ExportSettings {
    pub zone: Option<ZoneName>,
    pub volume: VolumeLevel,
    pub ui: UiSettings,
    pub transcribe: bool,
    pub organise: bool,
    pub outlet: OutletChoices,
    pub prices: Prices,
    pub vocab: Vocabulary,
    /// The Calendar and the Tasks connection, in the order of [`Slot::ALL`]. A
    /// [`ConnSettings`] has no secret; the file shows [`ConnOut`]'s fields of it and never the epoch.
    pub connections: [Option<ConnSettings>; 2],
}

#[derive(Serialize)]
struct SettingsOut<'a> {
    zone: Option<&'static str>,
    volume: u8,
    hold_ms: u64,
    sleep_s: u64,
    invert: bool,
    refresh: u8,
    rail: &'static str,
    shortcuts: [&'static str; 2],
    defaults: DefaultsOut,
    reminders: RemindersOut,
    saver: bool,
    draw: &'static str,
    transcribe: bool,
    organise: bool,
    outlet: OutletOut,
    prices: PricesOut,
    vocab: &'a [String],
}

/// One connection as the file shows it: the address without user info.
#[derive(Serialize)]
struct ConnOut {
    kind: &'static str,
    url: String,
    user: String,
    label: String,
    tenant: String,
    remind: bool,
    same_account: bool,
}

#[derive(Serialize)]
struct ConnectionsOut {
    calendar: Option<ConnOut>,
    tasks: Option<ConnOut>,
}

impl ConnOut {
    fn of(c: &ConnSettings) -> ConnOut {
        ConnOut {
            kind: c.kind.word(),
            url: c.url_for_export(),
            user: c.user.clone(),
            label: c.label.clone(),
            tenant: c.tenant.clone(),
            remind: c.remind,
            same_account: c.same_account,
        }
    }
}

#[derive(Serialize)]
struct DefaultsOut {
    event_minutes: u64,
    morning: String,
}

#[derive(Serialize)]
struct RemindersOut {
    on: bool,
    since: Option<String>,
}

#[derive(Serialize)]
struct OutletOut {
    kinds: Vec<&'static str>,
    transcripts: bool,
    audio: bool,
    pull: bool,
}

#[derive(Serialize)]
struct PricesOut {
    tx: u32,
    #[serde(rename = "in")]
    tok_in: u32,
    out: u32,
}

pub(crate) const fn rail_word(rail: RailMode) -> &'static str {
    match rail {
        RailMode::Auto => "auto",
        RailMode::Slim => "slim",
    }
}

pub(crate) const fn shortcut_word(shortcut: Shortcut) -> &'static str {
    match shortcut {
        Shortcut::Menu => "menu",
        Shortcut::Memos => "memos",
        Shortcut::Tasks => "tasks",
        Shortcut::Calendar => "calendar",
        Shortcut::Projects => "projects",
        Shortcut::Questions => "questions",
        Shortcut::Settings => "settings",
        Shortcut::Web => "web",
        Shortcut::Off => "off",
    }
}

pub(crate) const fn draw_word(mode: DrawMode) -> &'static str {
    match mode {
        DrawMode::Normal => "normal",
        DrawMode::Fast => "fast",
        DrawMode::SuperFast => "super_fast",
    }
}

fn reminders_out(reminders: Reminders) -> RemindersOut {
    match reminders {
        Reminders::Always => RemindersOut {
            on: true,
            since: None,
        },
        Reminders::Off => RemindersOut {
            on: false,
            since: None,
        },
        Reminders::Since(at) => RemindersOut {
            on: true,
            since: Some(text::utc(at)),
        },
    }
}

impl ExportSettings {
    fn connections_out(&self) -> ConnectionsOut {
        let of = |slot: Slot| self.connections[usize::from(slot.number() - 1)].as_ref();
        ConnectionsOut {
            calendar: of(Slot::Cal).map(ConnOut::of),
            tasks: of(Slot::Task).map(ConnOut::of),
        }
    }

    fn out(&self) -> SettingsOut<'_> {
        let ui = &self.ui;
        SettingsOut {
            zone: self.zone.map(ZoneName::as_str),
            volume: self.volume.percent(),
            hold_ms: ui.hold.get(),
            sleep_s: ui.sleep.get() / 1000,
            invert: ui.invert,
            refresh: ui.refresh,
            rail: rail_word(ui.rail),
            shortcuts: [
                shortcut_word(ui.shortcuts[0]),
                shortcut_word(ui.shortcuts[1]),
            ],
            defaults: DefaultsOut {
                event_minutes: ui.event_len.get() / 60_000,
                morning: ui.morning.to_string(),
            },
            reminders: reminders_out(ui.reminders),
            saver: ui.battery_saver,
            draw: draw_word(ui.draw),
            transcribe: self.transcribe,
            organise: self.organise,
            outlet: OutletOut {
                kinds: EventKind::ALL
                    .into_iter()
                    .filter(|kind| self.outlet.switches.allows(*kind))
                    .map(EventKind::as_str)
                    .collect(),
                transcripts: self.outlet.transcripts,
                audio: self.outlet.audio,
                pull: self.outlet.pull,
            },
            prices: PricesOut {
                tx: self.prices.tx.get(),
                tok_in: self.prices.input.get(),
                out: self.prices.output.get(),
            },
            vocab: self.vocab.words(),
        }
    }
}

#[derive(Serialize)]
struct ProjectOut<'a> {
    name: &'a str,
    description: &'a str,
    archived: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    aliases: Vec<&'a str>,
    /// The parent's name: the file names projects, it holds no ids.
    #[serde(skip_serializing_if = "Option::is_none")]
    parent: Option<&'a str>,
}

#[derive(Serialize)]
struct TagOut<'a> {
    name: &'a str,
}

/// One array of records, each written by `item` after a comma where one is due.
fn array<T>(
    out: &mut Vec<u8>,
    key: &str,
    items: impl Iterator<Item = T>,
    mut item: impl FnMut(T, &mut Vec<u8>) -> io::Result<()>,
) -> io::Result<()> {
    out.push(b'"');
    out.extend_from_slice(key.as_bytes());
    out.extend_from_slice(b"\":[");
    for (n, one) in items.enumerate() {
        if n > 0 {
            out.push(b',');
        }
        item(one, out)?;
    }
    out.push(b']');
    Ok(())
}

/// The agenda in full as `{"tasks":[…],"events":[…],"projects":[…],"tags":[…],"questions":[…]}`
/// : tasks with their series and reminders, events, the projects in their order
/// (without `Inbox`, which every device has) and the tags, every waiting question. Ids in order.
pub fn agenda(a: &Agenda, out: &mut Vec<u8>) -> io::Result<()> {
    out.push(b'{');
    array(out, "tasks", a.tasks(), |t, out| {
        write(&TaskRecord::of(a, t), out)
    })?;
    out.push(b',');
    array(out, "events", a.events(), |e, out| {
        write(&EventRecord::of(a, e), out)
    })?;
    out.push(b',');
    let mut projects: Vec<_> = a.projects().filter(|p| p.id != ProjectId::INBOX).collect();
    crate::sorted::by_key(&mut projects, |p| (p.order, p.id));
    array(out, "projects", projects.into_iter(), |p, out| {
        write(
            &ProjectOut {
                name: a.text(p.title),
                description: a.text(p.description),
                archived: p.archived,
                aliases: a.aliases(p.id).collect(),
                parent: a
                    .parent_of(p.id)
                    .and_then(|id| a.project(id))
                    .map(|q| a.text(q.title)),
            },
            out,
        )
    })?;
    out.push(b',');
    array(out, "tags", a.tags(), |t, out| {
        write(
            &TagOut {
                name: a.text(t.name),
            },
            out,
        )
    })?;
    out.push(b',');
    array(out, "questions", a.questions(), |q, out| {
        write(&QuestionRecord::of(a, q), out)
    })?;
    out.push(b'}');
    Ok(())
}

/// Everything before the first memo, ending in `"memos":[`: the format, kind, device, export
/// time, the settings and the agenda. One read of the agenda makes it.
pub fn front(head: &Head<'_>, settings: &ExportSettings, a: &Agenda) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    out.extend_from_slice(
        format!("{{\"format\":{K_OUT_FORMAT},\"kind\":\"{KIND}\",\"device\":").as_bytes(),
    );
    write(head.device, &mut out)?;
    out.extend_from_slice(b",\"exported\":");
    write(&head.exported.map(text::utc), &mut out)?;
    out.extend_from_slice(b",\"settings\":");
    write(&settings.out(), &mut out)?;
    out.extend_from_slice(b",\"connections\":");
    write(&settings.connections_out(), &mut out)?;
    out.extend_from_slice(b",\"agenda\":");
    agenda(a, &mut out)?;
    out.extend_from_slice(b",\"memos\":[");
    Ok(out)
}

/// What closes the file after the last memo: `],"usage":{"months":[…],"older":{…}}}`.
pub fn tail(usage: &Months) -> io::Result<Vec<u8>> {
    let mut out = b"],\"usage\":".to_vec();
    write(usage, &mut out)?;
    out.push(b'}');
    Ok(out)
}

/// The escape of one byte of a string, if it needs one (the bytes of a multi-byte character never
/// do, so a text may be cut anywhere).
fn escaped(byte: u8) -> Option<([u8; 6], usize)> {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let two = |c: u8| Some(([b'\\', c, 0, 0, 0, 0], 2));
    match byte {
        b'"' => two(b'"'),
        b'\\' => two(b'\\'),
        b'\n' => two(b'n'),
        b'\r' => two(b'r'),
        b'\t' => two(b't'),
        0x08 => two(b'b'),
        0x0c => two(b'f'),
        0..=0x1f => Some((
            [
                b'\\',
                b'u',
                b'0',
                b'0',
                HEX[usize::from(byte >> 4)],
                HEX[usize::from(byte & 15)],
            ],
            6,
        )),
        _ => None,
    }
}

/// How much of `from[*at..]` fits in `buf`; moves `at`.
fn copy(from: &[u8], at: &mut usize, buf: &mut [u8]) -> usize {
    let take = (from.len() - *at).min(buf.len());
    buf[..take].copy_from_slice(&from[*at..*at + take]);
    *at += take;
    take
}

/// One memo of the file: its record, then its whole transcript escaped as the
/// buffer has room, so the transcript is never held a second time as JSON.
pub struct MemoPart {
    /// A comma where one is due, the record up to where the text goes.
    head: Vec<u8>,
    head_at: usize,
    text: String,
    text_at: usize,
    /// The escape being written, and how much of it has gone.
    pending: [u8; 6],
    pending_len: usize,
    pending_at: usize,
    /// What closes the record after its text.
    tail: &'static [u8],
    tail_at: usize,
}

impl MemoPart {
    /// `record` is a memo's record **without** its transcript; `transcript` is its words. The
    /// record's `text_len` is set from them, `text_cut` stays off: the file holds the whole text.
    /// `first` leaves out the comma.
    pub fn new(
        mut record: MemoRecord,
        transcript: Option<String>,
        first: bool,
    ) -> io::Result<Self> {
        record.text = None;
        record.text_cut = false;
        record.text_len = transcript
            .as_ref()
            .map(|t| u32::try_from(t.len()).unwrap_or(u32::MAX));
        let mut head = Vec::new();
        if !first {
            head.push(b',');
        }
        write(&record, &mut head)?;
        let mut part = MemoPart {
            head,
            head_at: 0,
            text: String::new(),
            text_at: 0,
            pending: [0; 6],
            pending_len: 0,
            pending_at: 0,
            tail: b"",
            tail_at: 0,
        };
        if let Some(text) = transcript {
            part.head.pop();
            part.head.extend_from_slice(b",\"text\":\"");
            part.text = text;
            part.tail = b"\"}";
        }
        Ok(part)
    }

    /// The bytes the whole part is, counted from its start whatever has been written: what
    /// `Export everything` promises of `DATA.JSON` before it sends a byte, so it must
    /// stay equal to what [`MemoPart::fill`] writes.
    pub fn total_len(&self) -> u64 {
        let text: u64 = self
            .text
            .bytes()
            .map(|b| escaped(b).map_or(1, |(_, len)| len as u64))
            .sum();
        (self.head.len() + self.tail.len()) as u64 + text
    }

    /// The next piece into `buf`; 0 when the memo is finished (a buffer of at least 6 bytes).
    pub fn fill(&mut self, buf: &mut [u8]) -> usize {
        let mut n = copy(&self.head, &mut self.head_at, buf);
        if self.head_at < self.head.len() {
            return n;
        }
        let bytes = self.text.as_bytes();
        while n < buf.len() {
            if self.pending_at < self.pending_len {
                buf[n] = self.pending[self.pending_at];
                self.pending_at += 1;
                n += 1;
                continue;
            }
            let Some(&byte) = bytes.get(self.text_at) else {
                break;
            };
            if let Some((escape, len)) = escaped(byte) {
                self.pending = escape;
                self.pending_len = len;
                self.pending_at = 0;
                self.text_at += 1;
                continue;
            }
            let run = bytes[self.text_at..]
                .iter()
                .take(buf.len() - n)
                .take_while(|b| escaped(**b).is_none())
                .count();
            buf[n..n + run].copy_from_slice(&bytes[self.text_at..self.text_at + run]);
            self.text_at += run;
            n += run;
        }
        if self.text_at == bytes.len() && self.pending_at == self.pending_len {
            n += copy(self.tail, &mut self.tail_at, &mut buf[n..]);
        }
        n
    }
}

impl std::fmt::Debug for MemoPart {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MemoPart")
    }
}

#[cfg(test)]
mod tests;
