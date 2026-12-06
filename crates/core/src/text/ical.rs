// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The iCalendar reader: an object (`.ics` resource) read in pieces of any size, as [`Event`]s: unfolding
//! (CRLF and LF, across pieces), property names, parameters (quoted), nested components (`VCALENDAR`, `VEVENT`, `VTODO`, `VALARM`, `VTIMEZONE` with `STANDARD`/`DAYLIGHT`), and each line's
//! place in the object. Beside it, [`write`] (a new object, folding, the fields the device owns) and [`splice`] (an update of a stored object that keeps the other side's lines byte for byte).
//!
//! **Raw text for the splice:** every [`Event`] carries `raw`, the byte range of its logical line in the stream fed since [`Reader::reset`] (all physical lines of a folded one, the
//! line break after it not included), so a caller that holds the object slices the other side's text out verbatim and writes only what the device owns anew. The reader itself holds one
//! unfolded line (UTF-8 checked, at most the object bound) and nothing else of the object; values are not unescaped (see [`value::unescape`]). **Bounds:** the object is at most `max` bytes
//! (`K_CONN_ITEM_MAX`, passed to [`Reader::new`]), nesting [`MAX_DEPTH`], a name [`MAX_NAME`] bytes, a line [`MAX_PARAMS`] parameters (a name over its limit is a [`Error::BadLine`]); every limit and every malformed byte is an
//! [`Error`] and the reader stays failed until [`Reader::reset`]. **Zones:** the `VTIMEZONE`s are read into [`Zones`] as they pass; see [`zone`], and [`value`] for dates and durations.
//! `Debug` of an [`Event`] prints names and lengths, never a value.

use std::fmt;
use std::ops::Range;

pub use super::xml::Reject;

pub mod splice;
mod value;
pub mod write;
mod zone;

#[cfg(test)]
mod tests;

pub use value::{list, parse_duration, parse_local, parse_offset, unescape, Form, Local, When};
pub use zone::{Zones, MAX_TZID, MAX_ZONES};

/// Deepest nesting of components (`VCALENDAR` is 1; an event with an alarm is 3).
pub const MAX_DEPTH: usize = 8;
/// Longest property, parameter or component name.
pub const MAX_NAME: usize = 64;
/// Most parameters on one line.
pub const MAX_PARAMS: usize = 32;
/// Capacity the line buffer returns to at [`Reader::reset`].
const KEEP: usize = 4 * 1024;

/// Why a read failed; the object is a failure of its item, nothing of it is used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// A line that is no `name[;param]:value`: a bad name (or one over [`MAX_NAME`]), an unclosed quote, a bad parameter, no colon.
    BadLine,
    /// A CR that no LF follows.
    BadBreak,
    /// A control character other than the tab, or DEL.
    Control,
    /// A line that is not UTF-8.
    BadUtf8,
    /// `BEGIN`/`END` that do not pair, a property outside a component, text outside the one `VCALENDAR`.
    BadStructure,
    /// More than [`MAX_DEPTH`] levels.
    TooDeep,
    /// The object is over its bound, or a line has more than [`MAX_PARAMS`] parameters.
    TooLong,
    /// The object ended before its `VCALENDAR` closed.
    Truncated,
    /// The sink refused an event.
    Rejected,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::BadLine => "object has a line that is not a property",
            Self::BadBreak => "object has a bare carriage return",
            Self::Control => "object has a control character",
            Self::BadUtf8 => "object is not UTF-8",
            Self::BadStructure => "object has components that do not pair",
            Self::TooDeep => "object is nested too deep",
            Self::TooLong => "object is over its size or has too many parameters",
            Self::Truncated => "object ends too early",
            Self::Rejected => "object was refused",
        })
    }
}

/// The kind of a component; one this reader has no use for is `Other` (its lines are still handed on).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Comp {
    Calendar,
    Event,
    Todo,
    Journal,
    Alarm,
    Timezone,
    Standard,
    Daylight,
    Other,
}

impl Comp {
    fn of(name: &str) -> Comp {
        const NAMES: [(&str, Comp); 8] = [
            ("VCALENDAR", Comp::Calendar),
            ("VEVENT", Comp::Event),
            ("VTODO", Comp::Todo),
            ("VJOURNAL", Comp::Journal),
            ("VALARM", Comp::Alarm),
            ("VTIMEZONE", Comp::Timezone),
            ("STANDARD", Comp::Standard),
            ("DAYLIGHT", Comp::Daylight),
        ];
        NAMES
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map_or(Comp::Other, |(_, c)| *c)
    }
}

/// One parameter, `NAME=value[,value]*`; the values are still quoted as sent (see [`Param::values`]).
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Param<'a> {
    name: &'a str,
    values: &'a str,
}

impl<'a> Param<'a> {
    pub fn name(&self) -> &'a str {
        self.name
    }

    /// The first value without its quotes (empty when there is none).
    pub fn first(&self) -> &'a str {
        self.values().next().unwrap_or("")
    }

    /// Every value, quotes removed; a quoted value may hold `: ; ,`.
    pub fn values(&self) -> impl Iterator<Item = &'a str> {
        let mut rest = Some(self.values);
        std::iter::from_fn(move || {
            let text = rest?;
            let (value, after, _) = split_value(text)?;
            rest = after;
            Some(value)
        })
    }
}

/// The first value of `text` unquoted, what follows its comma, and whether it was quoted; `None` when `text` is not a value (an unclosed quote, a quote inside).
fn split_value(text: &str) -> Option<(&str, Option<&str>, bool)> {
    if let Some(quoted) = text.strip_prefix('"') {
        let end = quoted.find('"')?;
        let after = &quoted[end + 1..];
        return match after.strip_prefix(',') {
            Some(more) => Some((&quoted[..end], Some(more), true)),
            None if after.is_empty() => Some((&quoted[..end], None, true)),
            None => None,
        };
    }
    let end = text.find(',').unwrap_or(text.len());
    let value = &text[..end];
    if value.contains('"') {
        return None;
    }
    Some((value, text.get(end + 1..), false))
}

/// The parameters of a line, in order. A line the reader accepted has parameters that parse: this iterator cannot fail.
#[derive(Clone, Copy)]
pub struct Params<'a>(&'a str);

impl<'a> Iterator for Params<'a> {
    type Item = Param<'a>;

    fn next(&mut self) -> Option<Param<'a>> {
        if self.0.is_empty() {
            return None;
        }
        let (param, rest) = next_param(self.0).ok()?;
        self.0 = rest;
        Some(param)
    }
}

/// `NAME=values` up to the `;` that is outside quotes, and what follows that `;`.
fn next_param(text: &str) -> Result<(Param<'_>, &str), Error> {
    let eq = text.find('=').ok_or(Error::BadLine)?;
    let name = &text[..eq];
    if !is_name(name) {
        return Err(Error::BadLine);
    }
    let mut quoted = false;
    let mut end = text.len();
    let mut rest = "";
    for (at, c) in text.char_indices().skip(eq + 1) {
        match c {
            '"' => quoted = !quoted,
            ';' if !quoted => {
                end = at;
                rest = &text[at + 1..];
                break;
            }
            _ => {}
        }
    }
    let values = &text[eq + 1..end];
    // every value must be one: no stray quote, no text after a closing quote
    let mut more = Some(values);
    while let Some(v) = more {
        more = split_value(v).ok_or(Error::BadLine)?.1;
    }
    Ok((Param { name, values }, rest))
}

fn is_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_NAME
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// A content line: `NAME[;PARAM=value]*:value`, unfolded.
#[derive(Clone, PartialEq, Eq)]
pub struct Property<'a> {
    name: &'a str,
    params: &'a str,
    value: &'a str,
    parent: Comp,
    raw: Range<usize>,
}

impl<'a> Property<'a> {
    /// The name as sent (names are case-insensitive: use [`Property::is`]).
    pub fn name(&self) -> &'a str {
        self.name
    }

    pub fn is(&self, name: &str) -> bool {
        self.name.eq_ignore_ascii_case(name)
    }

    pub fn params(&self) -> Params<'a> {
        Params(self.params)
    }

    /// The first parameter of that name (case-insensitive) and its first value, unquoted.
    pub fn param(&self, name: &str) -> Option<&'a str> {
        self.params()
            .find(|p| p.name.eq_ignore_ascii_case(name))
            .map(|p| p.first())
    }

    /// The value, unfolded and still escaped.
    pub fn value(&self) -> &'a str {
        self.value
    }

    /// The component this line is in.
    pub fn parent(&self) -> Comp {
        self.parent
    }

    /// Where the line is in the stream (folds included, its line break not).
    pub fn raw(&self) -> Range<usize> {
        self.raw.clone()
    }

    /// The date or date-time this line holds, with its `VALUE` and `TZID` parameters read ([`When::parse`]).
    pub fn when(&self) -> Option<When<'a>> {
        When::parse(self.value, self.param("VALUE"), self.param("TZID"))
    }
}

impl fmt::Debug for Property<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Property({}: {} B)", self.name, self.value.len())
    }
}

/// What the reader found, in object order.
#[derive(Clone, PartialEq, Eq)]
pub enum Event<'a> {
    /// `BEGIN:` a component (`raw` is the line).
    Begin {
        comp: Comp,
        raw: Range<usize>,
    },
    /// `END:` of the innermost component; an insertion point for the splice is `raw.start`.
    End {
        comp: Comp,
        raw: Range<usize>,
    },
    Property(Property<'a>),
}

impl fmt::Debug for Event<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Begin { comp, .. } => write!(f, "Begin({comp:?})"),
            Self::End { comp, .. } => write!(f, "End({comp:?})"),
            Self::Property(p) => p.fmt(f),
        }
    }
}

/// Where the reader puts events.
pub type Sink<'a> = dyn FnMut(Event<'_>) -> Result<(), Reject> + 'a;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lex {
    /// Inside a physical line.
    Content,
    /// After a CR, an LF must follow.
    Cr,
    /// After a line break: a space or tab continues the logical line, anything else ends it.
    Break,
}

#[derive(Debug, Clone, Copy)]
struct Level {
    comp: Comp,
    id: u32,
}

/// FNV-1a of the name in capitals (a component's end must name its begin).
fn name_id(name: &str) -> u32 {
    name.bytes().fold(0x811c_9dc5, |h, b| {
        (h ^ u32::from(b.to_ascii_uppercase())).wrapping_mul(0x0100_0193)
    })
}

/// The reader. One per conversation, [`reset`](Self::reset) between objects.
pub struct Reader {
    max: usize,
    pos: usize,
    lex: Lex,
    line: Vec<u8>,
    line_start: usize,
    content_end: usize,
    failed: Option<Error>,
    levels: [Level; MAX_DEPTH],
    depth: usize,
    seen_root: bool,
    closed: bool,
    zone: zone::Builder,
    zones: Zones,
}

impl fmt::Debug for Reader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Reader({} of {} B, depth {})",
            self.pos, self.max, self.depth
        )
    }
}

impl Reader {
    /// A reader that refuses an object of more than `max` bytes (`K_CONN_ITEM_MAX`).
    pub fn new(max: usize) -> Self {
        let level = Level {
            comp: Comp::Other,
            id: 0,
        };
        Self {
            max,
            pos: 0,
            lex: Lex::Content,
            line: Vec::with_capacity(256),
            line_start: 0,
            content_end: 0,
            failed: None,
            levels: [level; MAX_DEPTH],
            depth: 0,
            seen_root: false,
            closed: false,
            zone: zone::Builder::default(),
            zones: Zones::default(),
        }
    }

    /// Ready for the next object; a large line buffer is given back.
    pub fn reset(&mut self) {
        self.pos = 0;
        self.lex = Lex::Content;
        self.line.clear();
        self.line.shrink_to(KEEP);
        self.line_start = 0;
        self.content_end = 0;
        self.failed = None;
        self.depth = 0;
        self.seen_root = false;
        self.closed = false;
        self.zone.reset();
        self.zones.clear();
    }

    /// The zones the object has defined so far (complete after [`finish`](Self::finish)).
    pub fn zones(&self) -> &Zones {
        &self.zones
    }

    /// Bytes fed since the last reset.
    pub fn len(&self) -> usize {
        self.pos
    }

    pub fn is_empty(&self) -> bool {
        self.pos == 0
    }

    /// Reads the next piece, whatever its size (an empty one too, and one that ends inside a line, between CR and LF, or just before a fold).
    pub fn feed(&mut self, piece: &[u8], sink: &mut Sink<'_>) -> Result<(), Error> {
        if let Some(e) = self.failed {
            return Err(e);
        }
        let result = self.run(piece, sink);
        if let Err(e) = result {
            self.failed = Some(e);
        }
        result
    }

    /// The object is over: its last line is handed on and the `VCALENDAR` must have closed.
    pub fn finish(&mut self, sink: &mut Sink<'_>) -> Result<(), Error> {
        if let Some(e) = self.failed {
            return Err(e);
        }
        if self.lex == Lex::Content {
            self.content_end = self.pos;
        }
        let mut result = self.complete(sink);
        if result.is_ok() && !self.closed {
            result = Err(Error::Truncated);
        }
        if let Err(e) = result {
            self.failed = Some(e);
        }
        result
    }

    fn run(&mut self, piece: &[u8], sink: &mut Sink<'_>) -> Result<(), Error> {
        if piece.len() > self.max - self.pos {
            return Err(Error::TooLong);
        }
        let mut i = 0;
        while i < piece.len() {
            match self.lex {
                Lex::Content => {
                    let stop = piece[i..]
                        .iter()
                        .position(|&b| (b < 0x20 && b != b'\t') || b == 0x7f)
                        .map_or(piece.len(), |n| i + n);
                    self.line.extend_from_slice(&piece[i..stop]);
                    i = stop;
                    if let Some(&b) = piece.get(i) {
                        self.content_end = self.pos + i;
                        self.lex = match b {
                            b'\r' => Lex::Cr,
                            b'\n' => Lex::Break,
                            _ => return Err(Error::Control),
                        };
                        i += 1;
                    }
                }
                Lex::Cr => {
                    if piece[i] != b'\n' {
                        return Err(Error::BadBreak);
                    }
                    self.lex = Lex::Break;
                    i += 1;
                }
                Lex::Break => {
                    self.lex = Lex::Content;
                    if matches!(piece[i], b' ' | b'\t') {
                        i += 1;
                    } else {
                        self.complete(sink)?;
                        self.line_start = self.pos + i;
                    }
                }
            }
        }
        self.pos += piece.len();
        Ok(())
    }

    /// Hands on the logical line that has just ended.
    fn complete(&mut self, sink: &mut Sink<'_>) -> Result<(), Error> {
        let line = std::mem::take(&mut self.line);
        let raw = self.line_start..self.content_end;
        let result = if line.is_empty() {
            Ok(())
        } else {
            self.dispatch(&line, raw, sink)
        };
        self.line = line;
        self.line.clear();
        result
    }

    fn dispatch(
        &mut self,
        bytes: &[u8],
        raw: Range<usize>,
        sink: &mut Sink<'_>,
    ) -> Result<(), Error> {
        let text = std::str::from_utf8(bytes).map_err(|_| Error::BadUtf8)?;
        let (name, params, value) = split_line(text)?;
        let begin = name.eq_ignore_ascii_case("BEGIN");
        if (begin || name.eq_ignore_ascii_case("END")) && params.is_none() {
            if !is_name(value) {
                return Err(Error::BadLine);
            }
            return if begin {
                self.begin(value, raw, sink)
            } else {
                self.end(value, raw, sink)
            };
        }
        if self.depth == 0 {
            return Err(Error::BadStructure);
        }
        let parent = self.levels[self.depth - 1].comp;
        let prop = Property {
            name,
            params: params.unwrap_or(""),
            value,
            parent,
            raw,
        };
        self.zone.property(&prop);
        sink(Event::Property(prop)).map_err(|Reject| Error::Rejected)
    }

    fn begin(&mut self, name: &str, raw: Range<usize>, sink: &mut Sink<'_>) -> Result<(), Error> {
        let comp = Comp::of(name);
        let root = self.depth == 0;
        if root != (comp == Comp::Calendar) || (root && self.seen_root) {
            return Err(Error::BadStructure);
        }
        if self.depth == MAX_DEPTH {
            return Err(Error::TooDeep);
        }
        self.seen_root = true;
        self.levels[self.depth] = Level {
            comp,
            id: name_id(name),
        };
        self.depth += 1;
        self.zone.begin(comp);
        sink(Event::Begin { comp, raw }).map_err(|Reject| Error::Rejected)
    }

    fn end(&mut self, name: &str, raw: Range<usize>, sink: &mut Sink<'_>) -> Result<(), Error> {
        let Some(top) = self.depth.checked_sub(1).map(|i| self.levels[i]) else {
            return Err(Error::BadStructure);
        };
        if top.id != name_id(name) {
            return Err(Error::BadStructure);
        }
        self.depth -= 1;
        self.closed = self.depth == 0;
        self.zone.end(top.comp, &mut self.zones);
        sink(Event::End {
            comp: top.comp,
            raw,
        })
        .map_err(|Reject| Error::Rejected)
    }
}

/// `name`, the parameters text (`None` without a `;`), and the value of a line. A colon inside a quoted parameter value does not end the parameters.
fn split_line(text: &str) -> Result<(&str, Option<&str>, &str), Error> {
    let end = text.find([':', ';']).ok_or(Error::BadLine)?;
    let name = &text[..end];
    if !is_name(name) {
        return Err(Error::BadLine);
    }
    if text.as_bytes()[end] == b':' {
        return Ok((name, None, &text[end + 1..]));
    }
    let mut quoted = false;
    let colon = text[end + 1..]
        .char_indices()
        .find(|&(_, c)| {
            quoted ^= c == '"';
            c == ':' && !quoted
        })
        .map(|(at, _)| end + 1 + at)
        .ok_or(Error::BadLine)?;
    let params = &text[end + 1..colon];
    let mut rest = params;
    let mut count = 0;
    loop {
        let (_, after) = next_param(rest)?;
        count += 1;
        if count > MAX_PARAMS {
            return Err(Error::TooLong);
        }
        if after.is_empty() {
            break;
        }
        rest = after;
    }
    Ok((name, Some(params), &text[colon + 1..]))
}
