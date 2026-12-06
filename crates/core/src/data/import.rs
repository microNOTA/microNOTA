// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The data file read back: [`parse`] reads it from a connection in pieces (`memos` and `usage` are
//! skipped as `IgnoredAny`, so a file of 8 MiB never exists in memory), [`check`] decides whether
//! the rest is a file this device may merge, and [`read`] is both.
//!
//! Nothing is changed here. A file that fails any step is refused whole with a message
//! ([`ImportError`], `Display` for the page) and the agenda is as it was. A newer
//! `format` is refused before its shapes are judged. What passes is a [`Checked`]: the agenda part
//! with every reference resolved and every limit kept, and the settings as [`ImportSettings`]
//! (`SettingsChange`s that carry no secret). `plan_merge` and the preview build on it.
//!
//! The words of the file are the user's: no `Debug` here prints one, and an
//! [`ImportError`] names ids, counts and kinds of fault only.
//!
//! The data file read back: `parse(reader) -> DataFile` (`memos` and `usage` skipped,
//! `Capped` arrays, `DEPTH_MAX` 16), `check(DataFile) -> Checked` (shapes, the organiser's limits, dates, unique ids,
//! whole series, references by name key, `P_EXT_REF_MAX`), `read` is both; `ImportError` (`Display` is the
//! page's message, `Debug` names no word); `Checked { projects, tags, tasks: CheckedTask { record, project,
//! tags }, events, questions, settings: ImportSettings { changes: Vec<SettingsChange>, outlet } }`. Merge
//! : `plan_merge(&Agenda, &Checked, &MergeEnv) -> Result<MergePlan, MergeError>` restores
//! onto an empty agenda with ids kept, else the merge; `Mode`, `Skipped`/`Why`, `Counts` of
//! `added()`/`updated()`, `seq`, `settings()`, `op()`; `Op::Import` (`"op":"import"`) is validated and
//! applied in `agenda/journal`, its derive row is in `outlet::derive`; `OutletChoices::onto`.

mod check;
mod merge;
mod rows;
mod settings;

use std::fmt;
use std::io::{self, BufReader, Read};

use serde::de::{self, DeserializeOwned, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};

pub use check::{check, Checked, CheckedTask, Counts};
pub use merge::{plan_merge, MergeEnv, MergeError, MergePlan, Mode, Skipped, Which, Why};
pub use settings::ImportSettings;

use crate::outlet::wire::{EventRecord, QuestionRecord, TaskRecord};
use crate::packed::Packed;
use crate::params::{K_OUT_FORMAT, P_CAPACITY, P_QST_MAX};
use settings::SettingsIn;

/// Deepest nesting of arrays and objects a file may have. The data file itself reaches 8; the
/// limit keeps a hostile `[[[[…` from deepening the parser's recursion on a 6 KiB worker stack.
pub const DEPTH_MAX: u32 = 16;

/// The reader's buffer: `serde_json` reads a byte at a time, so something has to read for it. Over
/// 2 KiB, so that it is a block of PSRAM and not of the internal heap.
const BUFFER: usize = 4096;

/// A project of the file: by name (ids are not exported, tasks name their project).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectIn {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub archived: bool,
    /// The other names; a file of today's firmware has none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
    /// The parent's name, a project of the same file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct TagIn {
    name: String,
}

/// An array that keeps at most `MAX + 1` items, so the one past the limit shows that the file
/// is over it and nothing larger is ever held (the rest is skipped). The items are [`Packed`] as
/// they are read, each one made and dropped before the next: a file of two thousand tasks never
/// owns more than one task's words at a time.
struct Capped<T, const MAX: usize>(Packed<T>);

impl<'de, T: Serialize + DeserializeOwned, const MAX: usize> Deserialize<'de> for Capped<T, MAX> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Items<T, const MAX: usize>(std::marker::PhantomData<fn() -> T>);

        impl<'de, T: Serialize + DeserializeOwned, const MAX: usize> Visitor<'de> for Items<T, MAX> {
            type Value = Capped<T, MAX>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an array")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut items = Packed::new();
                while items.len() <= MAX {
                    match seq.next_element::<T>()? {
                        Some(item) => items.push(&item).map_err(de::Error::custom)?,
                        None => return Ok(Capped(items)),
                    }
                }
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(Capped(items))
            }
        }

        d.deserialize_seq(Items(std::marker::PhantomData))
    }
}

/// The `agenda` object as it was read.
#[derive(Deserialize)]
struct AgendaIn {
    #[serde(default)]
    tasks: Option<Capped<TaskRecord, { P_CAPACITY.tasks as usize }>>,
    #[serde(default)]
    events: Option<Capped<EventRecord, { P_CAPACITY.events as usize }>>,
    #[serde(default)]
    projects: Option<Capped<ProjectIn, { P_CAPACITY.projects as usize }>>,
    #[serde(default)]
    tags: Option<Capped<TagIn, { P_CAPACITY.tags as usize }>>,
    #[serde(default)]
    questions: Option<Capped<QuestionRecord, P_QST_MAX>>,
}

/// A data file as read: `memos` and `usage` are not in it. Judged by [`check`].
pub struct DataFile {
    format: u64,
    kind: String,
    device: String,
    exported: Option<String>,
    settings: Option<SettingsIn>,
    agenda: Option<AgendaIn>,
}

impl fmt::Debug for DataFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DataFile")
    }
}

enum Key {
    Format,
    Kind,
    Device,
    Exported,
    Settings,
    Agenda,
    Other,
}

impl<'de> Deserialize<'de> for Key {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Word;

        impl Visitor<'_> for Word {
            type Value = Key;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a key")
            }

            fn visit_str<E: de::Error>(self, word: &str) -> Result<Key, E> {
                Ok(match word {
                    "format" => Key::Format,
                    "kind" => Key::Kind,
                    "device" => Key::Device,
                    "exported" => Key::Exported,
                    "settings" => Key::Settings,
                    "agenda" => Key::Agenda,
                    _ => Key::Other,
                })
            }
        }

        d.deserialize_str(Word)
    }
}

impl<'de> Deserialize<'de> for DataFile {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct File;

        impl<'de> Visitor<'de> for File {
            type Value = DataFile;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a data file")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<DataFile, A::Error> {
                let mut file = DataFile {
                    format: 0,
                    kind: String::new(),
                    device: String::new(),
                    exported: None,
                    settings: None,
                    agenda: None,
                };
                while let Some(key) = map.next_key::<Key>()? {
                    // What a newer format holds is not in our shapes: once it is known, the rest
                    // is only skipped, so that `check` can say so.
                    let newer = file.format > u64::from(K_OUT_FORMAT);
                    match key {
                        Key::Format if !newer => file.format = map.next_value()?,
                        Key::Kind if !newer => file.kind = map.next_value()?,
                        Key::Device if !newer => file.device = map.next_value()?,
                        Key::Exported if !newer => file.exported = map.next_value()?,
                        Key::Settings if !newer => file.settings = map.next_value()?,
                        Key::Agenda if !newer => file.agenda = map.next_value()?,
                        _ => {
                            map.next_value::<IgnoredAny>()?;
                        }
                    }
                }
                Ok(file)
            }
        }

        d.deserialize_map(File)
    }
}

/// Why a file was refused. `Display` is the page's message; `Debug` names no word of the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportError {
    /// Not JSON, or not the shape of a data file.
    Unreadable,
    /// The body ended before the file did (a cut upload, or a file that is only part of one).
    Cut,
    /// The body did not arrive in time: the browser stopped sending, or the link did.
    Stalled,
    /// JSON that is not a microNOTA data file (`kind`, `format`).
    NotData,
    /// A file of a later format version.
    Newer(u64),
    /// A part of the file that must be there is not.
    Missing(&'static str),
    /// More items of a kind than the device holds (`P_CAPACITY`, `P_QST_MAX`).
    TooMany { what: &'static str, max: usize },
    /// One item breaks a rule.
    Item { at: At, fault: Fault },
    /// A setting has a value the device does not offer.
    Setting(&'static str),
}

/// Where in the file a fault is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum At {
    Task(u32),
    Event(u32),
    Question(u32),
    /// The n-th project or tag of its list, counted from 1.
    Project(usize),
    Tag(usize),
}

impl fmt::Display for At {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            At::Task(id) => write!(f, "task {id}"),
            At::Event(id) => write!(f, "event {id}"),
            At::Question(id) => write!(f, "question {id}"),
            At::Project(n) => write!(f, "project {n}"),
            At::Tag(n) => write!(f, "tag {n}"),
        }
    }
}

/// The rule an item breaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    /// An id of 0 or above what the device counts.
    Id,
    DuplicateId,
    TitleEmpty,
    TextLong {
        max: usize,
    },
    Date,
    Time,
    Priority,
    End,
    Reminder,
    Reference {
        max: usize,
    },
    UnknownProject,
    UnknownTag,
    /// A project or tag named like another (the name key).
    DuplicateName,
    /// A project named `Inbox`, which every device has.
    Inbox,
    /// A project's other names are too many, empty, repeated, its own name, `Inbox` or the name or
    /// another name of another project of the file.
    Aliases,
    /// A project's parent is not a project of the file at the top level: none of that name, the
    /// project itself, `Inbox`, or a sub-project, or the project has sub-projects of its own.
    Parent,
    SeriesRule,
    /// Two tasks of one series with different rules.
    SeriesMismatch,
    SeriesLong {
        max: usize,
    },
    Instant,
    /// A source memo, candidate or item that is not valid or not in the file.
    Link,
}

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Fault::Id => f.write_str("its number is not valid"),
            Fault::DuplicateId => f.write_str("its number is used twice"),
            Fault::TitleEmpty => f.write_str("the title is empty"),
            Fault::TextLong { max } => write!(f, "a text is longer than {max} characters"),
            Fault::Date => f.write_str("a date is not a real date (YYYY-MM-DD)"),
            Fault::Time => f.write_str("a time is not a time of day (HH:MM)"),
            Fault::Priority => f.write_str("the priority is not 0 to 5"),
            Fault::End => f.write_str("the end is not after the start"),
            Fault::Reminder => f.write_str("a reminder is not valid"),
            Fault::Reference { max } => {
                write!(f, "the external reference is longer than {max} bytes")
            }
            Fault::UnknownProject => f.write_str("it names a project the file does not hold"),
            Fault::UnknownTag => f.write_str("it names a tag the file does not hold"),
            Fault::DuplicateName => f.write_str("the name is used twice"),
            Fault::Inbox => f.write_str("a project is named Inbox"),
            Fault::Aliases => f.write_str("a project's other names are not valid"),
            Fault::Parent => f.write_str("a project's parent is not valid"),
            Fault::SeriesRule => f.write_str("the repeat rule is not valid"),
            Fault::SeriesMismatch => f.write_str("its series has another rule on another task"),
            Fault::SeriesLong { max } => {
                write!(f, "its series has more than {max} tasks")
            }
            Fault::Instant => f.write_str("a time stamp is not a UTC time"),
            Fault::Link => f.write_str("it points at something that is not there"),
        }
    }
}

impl fmt::Display for ImportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ImportError::Unreadable => {
                f.write_str("This is not a microNOTA data file, or it is damaged.")
            }
            ImportError::Cut => f.write_str("The file ends too early. Was the upload cut?"),
            ImportError::Stalled => f.write_str("The upload stopped."),
            ImportError::NotData => f.write_str("This is not a microNOTA data file."),
            ImportError::Newer(version) => write!(
                f,
                "This file is from a newer microNOTA (format {version}); this device reads \
                 format {K_OUT_FORMAT}. Update the device, or export the data again."
            ),
            ImportError::Missing(part) => write!(f, "The file has no {part}."),
            ImportError::TooMany { what, max } => {
                write!(
                    f,
                    "The file holds more {what} than the device can (at most {max})."
                )
            }
            ImportError::Item { at, fault } => write!(f, "Not imported: {at}: {fault}."),
            ImportError::Setting(name) => write!(
                f,
                "Not imported: the setting {name} has a value this device does not offer."
            ),
        }
    }
}

impl std::error::Error for ImportError {}

/// A packed list that does not read back is a file that could not be held, said as damaged.
impl From<crate::packed::Unpackable> for ImportError {
    fn from(_: crate::packed::Unpackable) -> ImportError {
        ImportError::Unreadable
    }
}

impl ImportError {
    fn of(error: &serde_json::Error) -> ImportError {
        use serde_json::error::Category;
        match error.classify() {
            Category::Eof => ImportError::Cut,
            Category::Io if error.io_error_kind() == Some(io::ErrorKind::InvalidData) => {
                ImportError::Unreadable
            }
            Category::Io
                if matches!(
                    error.io_error_kind(),
                    Some(io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock)
                ) =>
            {
                ImportError::Stalled
            }
            Category::Io => ImportError::Cut,
            Category::Syntax | Category::Data => ImportError::Unreadable,
        }
    }
}

/// A reader that counts the nesting of what passes and fails the read past [`DEPTH_MAX`].
struct Depth<R> {
    inner: R,
    depth: u32,
    in_string: bool,
    escaped: bool,
}

#[cfg(test)]
thread_local! {
    /// The lowest stack address a read was asked from: how deep the parser was when it needed
    /// bytes (the tests' stack figure).
    static LOWEST: std::cell::Cell<usize> = const { std::cell::Cell::new(usize::MAX) };
}

impl<R: Read> Read for Depth<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        #[cfg(test)]
        LOWEST.with(|lowest| {
            let here = std::ptr::addr_of!(buf) as usize;
            lowest.set(lowest.get().min(here));
        });
        let n = self.inner.read(buf)?;
        for &byte in &buf[..n] {
            if self.in_string {
                match (self.escaped, byte) {
                    (true, _) => self.escaped = false,
                    (false, b'\\') => self.escaped = true,
                    (false, b'"') => self.in_string = false,
                    _ => {}
                }
                continue;
            }
            match byte {
                b'"' => self.in_string = true,
                b'{' | b'[' => {
                    self.depth += 1;
                    if self.depth > DEPTH_MAX {
                        return Err(io::Error::from(io::ErrorKind::InvalidData));
                    }
                }
                b'}' | b']' => self.depth = self.depth.saturating_sub(1),
                _ => {}
            }
        }
        Ok(n)
    }
}

/// Reads a data file from `reader` (the connection, limited to the body's length) in pieces.
/// `kind` and `format` are not judged yet: see [`check`].
pub fn parse<R: Read>(reader: R) -> Result<DataFile, ImportError> {
    let guarded = Depth {
        inner: reader,
        depth: 0,
        in_string: false,
        escaped: false,
    };
    serde_json::from_reader(BufReader::with_capacity(BUFFER, guarded))
        .map_err(|error| ImportError::of(&error))
}

/// [`parse`], then [`check`]: the file as a [`Checked`] or the reason it is refused.
pub fn read<R: Read>(reader: R) -> Result<Checked, ImportError> {
    check(parse(reader)?)
}

#[cfg(test)]
mod tests;
