// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The WebDAV answer scanner: `multistatus` and `error` documents read byte by byte in pieces of any size,
//! namespaces resolved by prefix, the few properties CalDAV needs handed on as [`Event`]s, `calendar-data` in pieces, everything else skipped.
//!
//! Nothing is allocated after [`Scanner::new`] (three buffers of at most 1 KiB, a depth stack and a namespace table of fixed size), so an answer of any
//! length costs no heap; every limit (`MAX_*`, the `data_max` of one `calendar-data`) is an [`Error`], never a cut. No DTD, no external entity, no entity but the
//! five predefined and numeric ones; the text must be UTF-8. After an error the scanner stays failed until [`Scanner::reset`]. Texts are trimmed of
//! white space; `calendar-data` is handed on as received (a CR stays, `text::ical` unfolds CRLF and LF alike). `Debug` of an [`Event`] prints lengths, never text.

use std::fmt;

#[cfg(test)]
mod tests;

/// Deepest nesting of elements, the root included (a `multistatus` answer needs 7).
pub const MAX_DEPTH: usize = 32;
/// Longest start or end tag, name and attributes together.
pub const MAX_TAG: usize = 1_024;
/// Longest text of one of the properties handed on (an `href`, a `displayname`, a sync token).
pub const MAX_TEXT: usize = 1_024;
/// Longest namespace prefix.
pub const MAX_PREFIX: usize = 32;
/// Namespace declarations in scope at one time.
pub const MAX_NAMESPACES: usize = 16;

/// Decoded `calendar-data` bytes held before they are handed on.
const DATA_CAP: usize = 256;
/// Longest entity name: `#x10FFFF`.
const ENTITY_MAX: usize = 10;

const DAV: &[u8] = b"DAV:";
const CALDAV: &[u8] = b"urn:ietf:params:xml:ns:caldav";

/// What a sink returns to stop the scan (the caller has seen enough or found the answer unusable).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reject;

/// Why a scan failed; the answer is a failure of its request, nothing of it is used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// Not well-formed: markup, names, nesting, end tags, text outside the root, a control character.
    Malformed,
    /// Well-formed, but the root is neither `multistatus` nor `error` of `DAV:`.
    NotMultistatus,
    /// A `<!DOCTYPE` or another declaration.
    Doctype,
    /// An entity that is not predefined or numeric, or not a legal character.
    BadEntity,
    /// Text that is not UTF-8.
    BadUtf8,
    /// A `status` that is not an HTTP status line.
    BadStatus,
    /// More than [`MAX_DEPTH`] levels.
    TooDeep,
    /// A tag, a property text, a prefix or the namespaces over their limit.
    TooLong,
    /// One `calendar-data` over the `data_max` given to [`Scanner::new`].
    DataTooLong,
    /// The document ended before its root closed.
    Truncated,
    /// The sink refused an event.
    Rejected,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Malformed => "answer is not well-formed",
            Self::NotMultistatus => "answer is not a multistatus",
            Self::Doctype => "answer has a declaration",
            Self::BadEntity => "answer has a bad entity",
            Self::BadUtf8 => "answer is not UTF-8",
            Self::BadStatus => "answer has a bad status line",
            Self::TooDeep => "answer is nested too deep",
            Self::TooLong => "answer has a name or text over its limit",
            Self::DataTooLong => "answer has an object over its limit",
            Self::Truncated => "answer ends too early",
            Self::Rejected => "answer was refused",
        })
    }
}

impl std::error::Error for Error {}

/// A property whose text is handed on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Prop {
    /// The `href` inside `current-user-principal`.
    CurrentUserPrincipal,
    /// Each `href` inside `calendar-home-set`.
    CalendarHomeSet,
    DisplayName,
    /// Inside a `prop`, or directly in the `multistatus` of a `sync-collection` report (the new token).
    SyncToken,
    Etag,
}

/// What a `resourcetype` says (`collection` and CalDAV's `calendar`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ResourceType {
    pub collection: bool,
    pub calendar: bool,
}

/// One `comp` of `supported-calendar-component-set` (its `name` attribute, any case).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Component {
    VEvent,
    VTodo,
    VJournal,
    Other,
}

/// One entry of `current-user-privilege-set`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Privilege {
    All,
    Read,
    Write,
    WriteContent,
    Bind,
    Unbind,
    Other,
}

/// A child of an `error` document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Condition {
    /// The sync token is no longer valid: read the whole collection again.
    ValidSyncToken,
    Other,
}

/// What the scanner found, in document order. `Text` and `Href` are only handed on when their element closes, so a property's
/// value comes before the `PropstatStatus` that says whether it holds; an empty element gives an empty text (the property was asked for and is absent).
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Event<'a> {
    ResponseStart,
    ResponseEnd,
    /// The response's own address as sent (still percent-encoded, see `text::pct`).
    Href(&'a str),
    /// The status of a response without properties (`404` for a resource that is gone).
    ResponseStatus(u16),
    PropstatStart,
    PropstatEnd,
    PropstatStatus(u16),
    Text(Prop, &'a str),
    ResourceType(ResourceType),
    Component(Component),
    Privilege(Privilege),
    /// The start of a `calendar-data`; its text follows in any number of `Data` pieces (each valid UTF-8, entities decoded) up to `DataEnd`.
    DataStart,
    Data(&'a str),
    DataEnd,
    Condition(Condition),
}

impl fmt::Debug for Event<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ResponseStart => f.write_str("ResponseStart"),
            Self::ResponseEnd => f.write_str("ResponseEnd"),
            Self::Href(s) => write!(f, "Href({} B)", s.len()),
            Self::ResponseStatus(code) => write!(f, "ResponseStatus({code})"),
            Self::PropstatStart => f.write_str("PropstatStart"),
            Self::PropstatEnd => f.write_str("PropstatEnd"),
            Self::PropstatStatus(code) => write!(f, "PropstatStatus({code})"),
            Self::Text(prop, s) => write!(f, "Text({prop:?}, {} B)", s.len()),
            Self::ResourceType(rt) => write!(f, "ResourceType({rt:?})"),
            Self::Component(c) => write!(f, "Component({c:?})"),
            Self::Privilege(p) => write!(f, "Privilege({p:?})"),
            Self::DataStart => f.write_str("DataStart"),
            Self::Data(s) => write!(f, "Data({} B)", s.len()),
            Self::DataEnd => f.write_str("DataEnd"),
            Self::Condition(c) => write!(f, "Condition({c:?})"),
        }
    }
}

/// Where the scanner puts events.
pub type Sink<'a> = dyn FnMut(Event<'_>) -> Result<(), Reject> + 'a;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Ns {
    Dav,
    Caldav,
    Other,
}

/// An element whose text is kept until it closes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Cap {
    Href,
    ResponseStatus,
    PropstatStatus,
    Prop(Prop),
}

/// What an open element is, by its parent, namespace and local name.
#[derive(Clone, Copy, PartialEq, Eq)]
enum El {
    Root,
    Multistatus,
    ErrorDoc,
    Response,
    Propstat,
    Prop,
    Cap(Cap),
    PrincipalProp,
    HomeSetProp,
    ResourceType,
    ComponentSet,
    PrivilegeSet,
    Privilege,
    CalendarData,
    /// Known, empty by definition, and nothing is read inside it.
    Leaf,
    Skip,
}

#[derive(Clone, Copy)]
struct Level {
    el: El,
    /// FNV-1a of the tag's name as written: the end tag must hash alike.
    name: u32,
    /// Namespace declarations in force before this element's own.
    mark: u8,
}

#[derive(Clone, Copy)]
struct Binding {
    prefix: [u8; MAX_PREFIX],
    len: u8,
    ns: Ns,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Text,
    Lt,
    Tag,
    Bang,
    /// Trailing dashes seen (0 to 2).
    Comment(u8),
    /// The last byte was `?`.
    Pi(bool),
    Cdata,
    Entity,
}

enum Capture {
    Outside,
    Ignore,
    Text,
    Data,
}

/// The scanner. One per connection, [`reset`](Self::reset) between answers.
pub struct Scanner {
    state: State,
    failed: Option<Error>,
    tag: Vec<u8>,
    quote: u8,
    text: Vec<u8>,
    data: Vec<u8>,
    data_total: usize,
    data_max: usize,
    entity: [u8; ENTITY_MAX],
    entity_len: usize,
    brackets: u8,
    levels: [Level; MAX_DEPTH],
    depth: usize,
    bindings: [Binding; MAX_NAMESPACES],
    bound: usize,
    resource: ResourceType,
    seen_root: bool,
}

impl Scanner {
    /// A scanner that refuses a `calendar-data` of more than `data_max` bytes (decoded; `K_CONN_ITEM_MAX`).
    pub fn new(data_max: usize) -> Self {
        let level = Level {
            el: El::Root,
            name: 0,
            mark: 0,
        };
        let binding = Binding {
            prefix: [0; MAX_PREFIX],
            len: 0,
            ns: Ns::Other,
        };
        Self {
            state: State::Text,
            failed: None,
            tag: Vec::with_capacity(MAX_TAG),
            quote: 0,
            text: Vec::with_capacity(MAX_TEXT),
            data: Vec::with_capacity(DATA_CAP),
            data_total: 0,
            data_max,
            entity: [0; ENTITY_MAX],
            entity_len: 0,
            brackets: 0,
            levels: [level; MAX_DEPTH],
            depth: 0,
            bindings: [binding; MAX_NAMESPACES],
            bound: 0,
            resource: ResourceType::default(),
            seen_root: false,
        }
    }

    /// Ready for the next answer; the buffers stay.
    pub fn reset(&mut self) {
        self.state = State::Text;
        self.failed = None;
        self.tag.clear();
        self.quote = 0;
        self.text.clear();
        self.data.clear();
        self.data_total = 0;
        self.entity_len = 0;
        self.brackets = 0;
        self.depth = 0;
        self.bound = 0;
        self.seen_root = false;
    }

    /// Reads the next piece, whatever its size (an empty one too, and one that ends inside a tag, an entity or a character).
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

    /// The document is over: its root must have closed.
    pub fn finish(&mut self) -> Result<(), Error> {
        if let Some(e) = self.failed {
            return Err(e);
        }
        if self.state == State::Text && self.depth == 0 && self.seen_root {
            Ok(())
        } else {
            self.failed = Some(Error::Truncated);
            Err(Error::Truncated)
        }
    }

    fn run(&mut self, piece: &[u8], sink: &mut Sink<'_>) -> Result<(), Error> {
        let mut i = 0;
        while i < piece.len() {
            match self.state {
                State::Text => {
                    let end = piece[i..]
                        .iter()
                        .position(|&b| b == b'<' || b == b'&')
                        .map_or(piece.len(), |at| i + at);
                    self.content(&piece[i..end], sink)?;
                    i = end;
                    if let Some(&b) = piece.get(i) {
                        i += 1;
                        if b == b'<' {
                            self.state = State::Lt;
                        } else {
                            self.state = State::Entity;
                            self.entity_len = 0;
                        }
                    }
                }
                State::Lt => {
                    let b = piece[i];
                    i += 1;
                    self.after_lt(b, sink)?;
                }
                State::Tag => {
                    let b = piece[i];
                    i += 1;
                    self.tag_byte(b, sink)?;
                }
                State::Bang => {
                    let b = piece[i];
                    i += 1;
                    self.bang_byte(b)?;
                }
                State::Comment(dashes) => {
                    let b = piece[i];
                    i += 1;
                    self.state = match (dashes, b) {
                        (_, b'-') => State::Comment((dashes + 1).min(2)),
                        (2, b'>') => State::Text,
                        _ => State::Comment(0),
                    };
                }
                State::Pi(question) => {
                    let b = piece[i];
                    i += 1;
                    self.state = match (question, b) {
                        (true, b'>') => State::Text,
                        (_, b'?') => State::Pi(true),
                        _ => State::Pi(false),
                    };
                }
                State::Cdata => i = self.cdata_run(piece, i, sink)?,
                State::Entity => {
                    let b = piece[i];
                    i += 1;
                    self.entity_byte(b, sink)?;
                }
            }
        }
        if !self.data.is_empty() {
            self.flush_data(sink)?;
        }
        Ok(())
    }

    fn after_lt(&mut self, b: u8, sink: &mut Sink<'_>) -> Result<(), Error> {
        self.tag.clear();
        self.quote = 0;
        match b {
            b'!' => self.state = State::Bang,
            b'?' => self.state = State::Pi(false),
            _ => {
                self.state = State::Tag;
                self.tag_byte(b, sink)?;
            }
        }
        Ok(())
    }

    fn tag_byte(&mut self, b: u8, sink: &mut Sink<'_>) -> Result<(), Error> {
        if self.quote != 0 {
            if b == self.quote {
                self.quote = 0;
            }
        } else {
            match b {
                b'"' | b'\'' => self.quote = b,
                b'<' => return Err(Error::Malformed),
                b'>' => {
                    self.state = State::Text;
                    return self.handle_tag(sink);
                }
                _ => {}
            }
        }
        if self.tag.len() == MAX_TAG {
            return Err(Error::TooLong);
        }
        self.tag.push(b);
        Ok(())
    }

    /// After `<!`: a comment, a CDATA section, or a declaration we refuse.
    fn bang_byte(&mut self, b: u8) -> Result<(), Error> {
        self.tag.push(b);
        let seen = self.tag.as_slice();
        if seen == b"--" {
            self.tag.clear();
            self.state = State::Comment(0);
        } else if seen == b"[CDATA[" {
            self.tag.clear();
            self.brackets = 0;
            self.state = State::Cdata;
        } else if !b"--".starts_with(seen) && !b"[CDATA[".starts_with(seen) {
            return Err(if seen[0] == b'D' {
                Error::Doctype
            } else {
                Error::Malformed
            });
        }
        Ok(())
    }

    /// The text of a CDATA section from `at` on, up to its `]]>`; returns where the piece goes on.
    fn cdata_run(&mut self, piece: &[u8], at: usize, sink: &mut Sink<'_>) -> Result<usize, Error> {
        let b = piece[at];
        if b == b']' {
            if self.brackets == 2 {
                self.content(b"]", sink)?;
            } else {
                self.brackets += 1;
            }
            return Ok(at + 1);
        }
        if b == b'>' && self.brackets == 2 {
            self.brackets = 0;
            self.state = State::Text;
            return Ok(at + 1);
        }
        if self.brackets > 0 {
            let pending = usize::from(self.brackets);
            self.brackets = 0;
            self.content(&b"]]"[..pending], sink)?;
        }
        let end = piece[at..]
            .iter()
            .position(|&c| c == b']')
            .map_or(piece.len(), |p| at + p);
        self.content(&piece[at..end], sink)?;
        Ok(end)
    }

    fn entity_byte(&mut self, b: u8, sink: &mut Sink<'_>) -> Result<(), Error> {
        if b != b';' {
            if self.entity_len == ENTITY_MAX || !(b.is_ascii_alphanumeric() || b == b'#') {
                return Err(Error::BadEntity);
            }
            self.entity[self.entity_len] = b;
            self.entity_len += 1;
            return Ok(());
        }
        let c = decode_entity(&self.entity[..self.entity_len]).ok_or(Error::BadEntity)?;
        self.state = State::Text;
        let mut utf8 = [0; 4];
        self.content(c.encode_utf8(&mut utf8).as_bytes(), sink)
    }

    fn capture(&self) -> Capture {
        if self.depth == 0 {
            return Capture::Outside;
        }
        match self.levels[self.depth - 1].el {
            El::Cap(_) => Capture::Text,
            El::CalendarData => Capture::Data,
            _ => Capture::Ignore,
        }
    }

    /// Character data (entities already decoded, CDATA unwrapped).
    fn content(&mut self, run: &[u8], sink: &mut Sink<'_>) -> Result<(), Error> {
        if run.is_empty() {
            return Ok(());
        }
        if run
            .iter()
            .any(|&b| b < 0x20 && !matches!(b, b'\t' | b'\n' | b'\r'))
        {
            return Err(Error::Malformed);
        }
        match self.capture() {
            Capture::Outside if run.iter().all(u8::is_ascii_whitespace) => Ok(()),
            Capture::Outside => Err(Error::Malformed),
            Capture::Ignore => Ok(()),
            Capture::Text if self.text.len() + run.len() > MAX_TEXT => Err(Error::TooLong),
            Capture::Text => {
                self.text.extend_from_slice(run);
                Ok(())
            }
            Capture::Data => self.data_run(run, sink),
        }
    }

    fn data_run(&mut self, run: &[u8], sink: &mut Sink<'_>) -> Result<(), Error> {
        self.data_total = self.data_total.saturating_add(run.len());
        if self.data_total > self.data_max {
            return Err(Error::DataTooLong);
        }
        let mut rest = run;
        while !rest.is_empty() {
            let take = (DATA_CAP - self.data.len()).min(rest.len());
            self.data.extend_from_slice(&rest[..take]);
            rest = &rest[take..];
            if self.data.len() == DATA_CAP {
                self.flush_data(sink)?;
            }
        }
        Ok(())
    }

    /// Hands on every complete character held; a character cut in two waits for its rest.
    fn flush_data(&mut self, sink: &mut Sink<'_>) -> Result<(), Error> {
        let valid = match std::str::from_utf8(&self.data) {
            Ok(_) => self.data.len(),
            Err(e) if e.error_len().is_none() => e.valid_up_to(),
            Err(_) => return Err(Error::BadUtf8),
        };
        if valid > 0 {
            let piece = std::str::from_utf8(&self.data[..valid]).map_err(|_| Error::BadUtf8)?;
            sink(Event::Data(piece)).map_err(|_| Error::Rejected)?;
            self.data.drain(..valid);
        }
        Ok(())
    }

    fn handle_tag(&mut self, sink: &mut Sink<'_>) -> Result<(), Error> {
        let tag = std::mem::take(&mut self.tag);
        let result = self.tag_inner(&tag, sink);
        self.tag = tag;
        self.tag.clear();
        result
    }

    fn tag_inner(&mut self, tag: &[u8], sink: &mut Sink<'_>) -> Result<(), Error> {
        if let Some(rest) = tag.strip_prefix(b"/") {
            let name = rest.trim_ascii_end();
            valid_name(name)?;
            return self.close(fnv(name), sink);
        }
        let (body, empty) = match tag.strip_suffix(b"/") {
            Some(body) => (body, true),
            None => (tag, false),
        };
        let name_end = body
            .iter()
            .position(u8::is_ascii_whitespace)
            .unwrap_or(body.len());
        let (name, attrs) = body.split_at(name_end);
        valid_name(name)?;
        self.open(name, attrs, sink)?;
        if empty {
            self.close(fnv(name), sink)?;
        }
        Ok(())
    }

    fn bind(&mut self, prefix: &[u8], uri: &[u8]) -> Result<(), Error> {
        if prefix.len() > MAX_PREFIX || self.bound == MAX_NAMESPACES {
            return Err(Error::TooLong);
        }
        let ns = match uri {
            DAV => Ns::Dav,
            CALDAV => Ns::Caldav,
            _ => Ns::Other,
        };
        let slot = &mut self.bindings[self.bound];
        slot.prefix[..prefix.len()].copy_from_slice(prefix);
        slot.len = prefix.len() as u8;
        slot.ns = ns;
        self.bound += 1;
        Ok(())
    }

    fn resolve(&self, prefix: &[u8]) -> Result<Ns, Error> {
        let found = self.bindings[..self.bound]
            .iter()
            .rev()
            .find(|b| &b.prefix[..usize::from(b.len)] == prefix);
        match (found, prefix) {
            (Some(b), _) => Ok(b.ns),
            (None, b"" | b"xml") => Ok(Ns::Other),
            (None, _) => Err(Error::Malformed),
        }
    }

    fn open(&mut self, name: &[u8], attrs: &[u8], sink: &mut Sink<'_>) -> Result<(), Error> {
        if self.depth == MAX_DEPTH {
            return Err(Error::TooDeep);
        }
        if self.depth == 0 && self.seen_root {
            return Err(Error::Malformed);
        }
        let mark = self.bound;
        let mut list = Attrs(attrs);
        while let Some((attr, value)) = list.next_attr()? {
            if attr == b"xmlns" {
                self.bind(b"", value)?;
            } else if let Some(prefix) = attr.strip_prefix(b"xmlns:") {
                if prefix.is_empty() || prefix == b"xmlns" {
                    return Err(Error::Malformed);
                }
                self.bind(prefix, value)?;
            }
        }
        let (prefix, local) = split_name(name);
        let ns = self.resolve(prefix)?;
        let parent = if self.depth == 0 {
            El::Root
        } else {
            self.levels[self.depth - 1].el
        };
        let el = self.classify(parent, ns, local, attrs, sink)?;
        if matches!(el, El::Cap(_)) {
            self.text.clear();
        }
        self.levels[self.depth] = Level {
            el,
            name: fnv(name),
            mark: mark as u8,
        };
        self.depth += 1;
        self.seen_root = true;
        Ok(())
    }

    fn classify(
        &mut self,
        parent: El,
        ns: Ns,
        local: &[u8],
        attrs: &[u8],
        sink: &mut Sink<'_>,
    ) -> Result<El, Error> {
        let mut emit = |event: Event<'_>| sink(event).map_err(|_| Error::Rejected);
        let dav = ns == Ns::Dav;
        let caldav = ns == Ns::Caldav;
        Ok(match (parent, local) {
            (El::Root, b"multistatus") if dav => El::Multistatus,
            (El::Root, b"error") if dav => El::ErrorDoc,
            (El::Root, _) => return Err(Error::NotMultistatus),
            (El::Multistatus, b"response") if dav => {
                emit(Event::ResponseStart)?;
                El::Response
            }
            (El::Multistatus, b"sync-token") if dav => El::Cap(Cap::Prop(Prop::SyncToken)),
            (El::Response, b"href") if dav => El::Cap(Cap::Href),
            (El::Response, b"status") if dav => El::Cap(Cap::ResponseStatus),
            (El::Response, b"propstat") if dav => {
                emit(Event::PropstatStart)?;
                El::Propstat
            }
            (El::Propstat, b"prop") if dav => El::Prop,
            (El::Propstat, b"status") if dav => El::Cap(Cap::PropstatStatus),
            (El::Prop, b"current-user-principal") if dav => El::PrincipalProp,
            (El::Prop, b"calendar-home-set") if caldav => El::HomeSetProp,
            (El::Prop, b"displayname") if dav => El::Cap(Cap::Prop(Prop::DisplayName)),
            (El::Prop, b"sync-token") if dav => El::Cap(Cap::Prop(Prop::SyncToken)),
            (El::Prop, b"getetag") if dav => El::Cap(Cap::Prop(Prop::Etag)),
            (El::Prop, b"resourcetype") if dav => {
                self.resource = ResourceType::default();
                El::ResourceType
            }
            (El::Prop, b"supported-calendar-component-set") if caldav => El::ComponentSet,
            (El::Prop, b"current-user-privilege-set") if dav => El::PrivilegeSet,
            (El::Prop, b"calendar-data") if caldav => {
                self.data_total = 0;
                self.data.clear();
                emit(Event::DataStart)?;
                El::CalendarData
            }
            (El::PrincipalProp, b"href") if dav => El::Cap(Cap::Prop(Prop::CurrentUserPrincipal)),
            (El::HomeSetProp, b"href") if dav => El::Cap(Cap::Prop(Prop::CalendarHomeSet)),
            (El::ResourceType, b"collection") if dav => {
                self.resource.collection = true;
                El::Leaf
            }
            (El::ResourceType, b"calendar") if caldav => {
                self.resource.calendar = true;
                El::Leaf
            }
            (El::ComponentSet, b"comp") if caldav => {
                emit(Event::Component(component(attrs)?))?;
                El::Leaf
            }
            (El::PrivilegeSet, b"privilege") if dav => El::Privilege,
            (El::Privilege, _) if dav || caldav => {
                emit(Event::Privilege(privilege(ns, local)))?;
                El::Leaf
            }
            (El::ErrorDoc, _) if dav || caldav => {
                emit(Event::Condition(if dav && local == b"valid-sync-token" {
                    Condition::ValidSyncToken
                } else {
                    Condition::Other
                }))?;
                El::Leaf
            }
            _ => El::Skip,
        })
    }

    fn close(&mut self, name: u32, sink: &mut Sink<'_>) -> Result<(), Error> {
        if self.depth == 0 {
            return Err(Error::Malformed);
        }
        let level = self.levels[self.depth - 1];
        if level.name != name {
            return Err(Error::Malformed);
        }
        match level.el {
            El::Cap(cap) => self.emit_text(cap, sink)?,
            El::CalendarData => {
                self.flush_data(sink)?;
                if !self.data.is_empty() {
                    return Err(Error::BadUtf8);
                }
                sink(Event::DataEnd).map_err(|_| Error::Rejected)?;
            }
            El::ResourceType => {
                sink(Event::ResourceType(self.resource)).map_err(|_| Error::Rejected)?;
            }
            El::Response => sink(Event::ResponseEnd).map_err(|_| Error::Rejected)?,
            El::Propstat => sink(Event::PropstatEnd).map_err(|_| Error::Rejected)?,
            _ => {}
        }
        self.depth -= 1;
        self.bound = usize::from(level.mark);
        Ok(())
    }

    fn emit_text(&mut self, cap: Cap, sink: &mut Sink<'_>) -> Result<(), Error> {
        let text = std::str::from_utf8(self.text.trim_ascii()).map_err(|_| Error::BadUtf8)?;
        let event = match cap {
            Cap::Href => Event::Href(text),
            Cap::ResponseStatus => Event::ResponseStatus(status_code(text)?),
            Cap::PropstatStatus => Event::PropstatStatus(status_code(text)?),
            Cap::Prop(prop) => Event::Text(prop, text),
        };
        let sent = sink(event);
        self.text.clear();
        sent.map_err(|_| Error::Rejected)
    }
}

fn fnv(name: &[u8]) -> u32 {
    name.iter().fold(0x811c_9dc5, |hash, &b| {
        (hash ^ u32::from(b)).wrapping_mul(0x0100_0193)
    })
}

/// `prefix:local` (an empty prefix without a colon).
fn split_name(name: &[u8]) -> (&[u8], &[u8]) {
    match name.iter().position(|&b| b == b':') {
        Some(at) => (&name[..at], &name[at + 1..]),
        None => (b"", name),
    }
}

/// An XML name (at most one colon, as a namespace-aware name has).
fn valid_name(name: &[u8]) -> Result<(), Error> {
    let start = |b: u8| b.is_ascii_alphabetic() || b == b'_' || b >= 0x80;
    let rest = |b: u8| start(b) || b.is_ascii_digit() || matches!(b, b'-' | b'.');
    let (prefix, local) = split_name(name);
    let local_ok = local.first().is_some_and(|&b| start(b)) && local.iter().all(|&b| rest(b));
    let unprefixed = name.len() == local.len();
    let prefix_ok = unprefixed
        || (prefix.first().is_some_and(|&b| start(b)) && prefix.iter().all(|&b| rest(b)));
    if local_ok && prefix_ok {
        Ok(())
    } else {
        Err(Error::Malformed)
    }
}

/// An attribute's name and value as written.
type Attr<'a> = (&'a [u8], &'a [u8]);

/// The attributes of a start tag (the bytes after its name), one at a time.
struct Attrs<'a>(&'a [u8]);

impl<'a> Attrs<'a> {
    fn next_attr(&mut self) -> Result<Option<Attr<'a>>, Error> {
        let s = self.0.trim_ascii_start();
        if s.is_empty() {
            self.0 = s;
            return Ok(None);
        }
        let name_end = s
            .iter()
            .position(|&b| b == b'=' || b.is_ascii_whitespace())
            .ok_or(Error::Malformed)?;
        let name = &s[..name_end];
        valid_name(name)?;
        let rest = s[name_end..].trim_ascii_start();
        let rest = rest.strip_prefix(b"=").ok_or(Error::Malformed)?;
        let rest = rest.trim_ascii_start();
        let quote = *rest.first().ok_or(Error::Malformed)?;
        if quote != b'"' && quote != b'\'' {
            return Err(Error::Malformed);
        }
        let rest = &rest[1..];
        let end = rest
            .iter()
            .position(|&b| b == quote)
            .ok_or(Error::Malformed)?;
        let value = &rest[..end];
        let after = &rest[end + 1..];
        if value.contains(&b'<') || after.first().is_some_and(|b| !b.is_ascii_whitespace()) {
            return Err(Error::Malformed);
        }
        self.0 = after;
        Ok(Some((name, value)))
    }
}

/// The `name` attribute of a `comp` (a `comp` without one is `Other`).
fn component(attrs: &[u8]) -> Result<Component, Error> {
    let mut list = Attrs(attrs);
    while let Some((name, value)) = list.next_attr()? {
        if name == b"name" {
            return Ok(if value.eq_ignore_ascii_case(b"VEVENT") {
                Component::VEvent
            } else if value.eq_ignore_ascii_case(b"VTODO") {
                Component::VTodo
            } else if value.eq_ignore_ascii_case(b"VJOURNAL") {
                Component::VJournal
            } else {
                Component::Other
            });
        }
    }
    Ok(Component::Other)
}

fn privilege(ns: Ns, local: &[u8]) -> Privilege {
    match (ns, local) {
        (Ns::Dav, b"all") => Privilege::All,
        (Ns::Dav, b"read") => Privilege::Read,
        (Ns::Dav, b"write") => Privilege::Write,
        (Ns::Dav, b"write-content") => Privilege::WriteContent,
        (Ns::Dav, b"bind") => Privilege::Bind,
        (Ns::Dav, b"unbind") => Privilege::Unbind,
        _ => Privilege::Other,
    }
}

/// The five predefined entities and numeric references to a legal character.
fn decode_entity(name: &[u8]) -> Option<char> {
    let number = |digits: &[u8], radix: u32| -> Option<u32> {
        if digits.is_empty() {
            return None;
        }
        digits.iter().try_fold(0u32, |acc, &d| {
            let digit = char::from(d).to_digit(radix)?;
            acc.checked_mul(radix)?.checked_add(digit)
        })
    };
    let code = match name {
        b"lt" => return Some('<'),
        b"gt" => return Some('>'),
        b"amp" => return Some('&'),
        b"quot" => return Some('"'),
        b"apos" => return Some('\''),
        [b'#', b'x', digits @ ..] => number(digits, 16)?,
        [b'#', digits @ ..] => number(digits, 10)?,
        _ => return None,
    };
    let c = char::from_u32(code)?;
    let control = u32::from(c) < 0x20 && !matches!(c, '\t' | '\n' | '\r');
    (!control).then_some(c)
}

/// `HTTP/1.1 207 Multi-Status` gives 207.
fn status_code(line: &str) -> Result<u16, Error> {
    let rest = line.strip_prefix("HTTP/").ok_or(Error::BadStatus)?;
    let (version, rest) = rest.split_once(' ').ok_or(Error::BadStatus)?;
    let digits = rest.as_bytes().get(..3).ok_or(Error::BadStatus)?;
    let spaced = rest.as_bytes().get(3).is_none_or(|&b| b == b' ');
    if version.is_empty()
        || !version.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        || !digits.iter().all(u8::is_ascii_digit)
        || !spaced
    {
        return Err(Error::BadStatus);
    }
    let code = digits
        .iter()
        .fold(0u16, |acc, &d| acc * 10 + u16::from(d - b'0'));
    if (100..600).contains(&code) {
        Ok(code)
    } else {
        Err(Error::BadStatus)
    }
}
