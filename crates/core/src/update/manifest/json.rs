// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A bounded, streaming JSON tokenizer for the release source's answers: bytes in pieces of
//! any size go in, events come out through a sink; nothing outside the nesting `MAX_DEPTH`, one text of `MAX_TEXT` bytes and the
//! total `limit` is ever held. A longer text arrives as `None`. Malformed input is an error and poisons the tokenizer, never a panic.

/// Containers inside containers; GitHub's release list is 5 deep.
pub const MAX_DEPTH: usize = 12;
/// The longest string or number kept; a longer one is reported as `None`.
pub const MAX_TEXT: usize = 256;

/// Why a text is no JSON this reader accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JsonError {
    /// A byte the grammar does not allow there.
    Syntax,
    /// A bad escape, or a surrogate escape without its partner.
    Escape,
    /// A string that is not UTF-8.
    Utf8,
    /// More than `MAX_DEPTH` containers inside each other.
    Depth,
    /// More bytes than the limit given to `Tokenizer::new`.
    TooLarge,
    /// The input ended inside a value.
    Truncated,
}

/// One token. Texts borrow the tokenizer's buffer and are valid for the call only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event<'a> {
    ObjStart,
    ObjEnd,
    ArrStart,
    ArrEnd,
    Key(Option<&'a str>),
    Str(Option<&'a str>),
    /// A number: `Some` for a non-negative integer that fits `u64`, `None` for any other number.
    Num(Option<u64>),
    Bool(bool),
    Null,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Value,
    ArrFirst,
    ObjFirst,
    Key,
    Colon,
    After,
    Done,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Esc {
    Plain,
    Slash,
    Hex { left: u8, acc: u16 },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Lex {
    None,
    Str { key: bool, esc: Esc },
    Atom,
}

pub struct Tokenizer {
    /// `true` for an object.
    stack: Vec<bool>,
    mode: Mode,
    lex: Lex,
    buf: Vec<u8>,
    over: bool,
    high: Option<u16>,
    seen: usize,
    limit: usize,
    dead: Option<JsonError>,
}

impl Tokenizer {
    pub fn new(limit: usize) -> Tokenizer {
        Tokenizer {
            stack: Vec::with_capacity(MAX_DEPTH),
            mode: Mode::Value,
            lex: Lex::None,
            buf: Vec::with_capacity(MAX_TEXT),
            over: false,
            high: None,
            seen: 0,
            limit,
            dead: None,
        }
    }

    /// Takes the next piece of the text; a piece may end anywhere, inside a string or an escape too.
    pub fn feed<F: FnMut(Event<'_>)>(
        &mut self,
        chunk: &[u8],
        sink: &mut F,
    ) -> Result<(), JsonError> {
        if let Some(e) = self.dead {
            return Err(e);
        }
        let result = self.run(chunk, sink);
        self.dead = result.err();
        result
    }

    /// Ends the text: it must hold exactly one complete value.
    pub fn finish<F: FnMut(Event<'_>)>(&mut self, sink: &mut F) -> Result<(), JsonError> {
        if let Some(e) = self.dead {
            return Err(e);
        }
        if self.lex == Lex::Atom && self.stack.is_empty() {
            self.end_atom(sink)?;
        }
        if self.mode == Mode::Done && self.lex == Lex::None {
            Ok(())
        } else {
            Err(JsonError::Truncated)
        }
    }

    fn run<F: FnMut(Event<'_>)>(&mut self, chunk: &[u8], sink: &mut F) -> Result<(), JsonError> {
        self.seen = self.seen.saturating_add(chunk.len());
        if self.seen > self.limit {
            return Err(JsonError::TooLarge);
        }
        for &b in chunk {
            self.byte(b, sink)?;
        }
        Ok(())
    }

    fn byte<F: FnMut(Event<'_>)>(&mut self, b: u8, sink: &mut F) -> Result<(), JsonError> {
        match self.lex {
            Lex::Str { key, esc } => self.string_byte(b, key, esc, sink),
            Lex::Atom if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'+' | b'.') => {
                self.push(b);
                Ok(())
            }
            Lex::Atom => {
                self.end_atom(sink)?;
                self.structural(b, sink)
            }
            Lex::None => self.structural(b, sink),
        }
    }

    fn structural<F: FnMut(Event<'_>)>(&mut self, b: u8, sink: &mut F) -> Result<(), JsonError> {
        if matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
            return Ok(());
        }
        match (self.mode, b) {
            (Mode::Colon, b':') => {
                self.mode = Mode::Value;
                Ok(())
            }
            (Mode::Key | Mode::ObjFirst, b'"') => {
                self.begin_string(true);
                Ok(())
            }
            (Mode::ObjFirst, b'}') | (Mode::After, b'}') => self.close(true, sink),
            (Mode::ArrFirst, b']') | (Mode::After, b']') => self.close(false, sink),
            (Mode::After, b',') => {
                self.mode = if self.stack.last() == Some(&true) {
                    Mode::Key
                } else {
                    Mode::Value
                };
                Ok(())
            }
            (Mode::Value | Mode::ArrFirst, _) => self.value(b, sink),
            _ => Err(JsonError::Syntax),
        }
    }

    fn value<F: FnMut(Event<'_>)>(&mut self, b: u8, sink: &mut F) -> Result<(), JsonError> {
        match b {
            b'{' => self.open(true, sink),
            b'[' => self.open(false, sink),
            b'"' => {
                self.begin_string(false);
                Ok(())
            }
            b'-' | b'0'..=b'9' | b't' | b'f' | b'n' => {
                self.buf.clear();
                self.over = false;
                self.push(b);
                self.lex = Lex::Atom;
                Ok(())
            }
            _ => Err(JsonError::Syntax),
        }
    }

    fn open<F: FnMut(Event<'_>)>(&mut self, object: bool, sink: &mut F) -> Result<(), JsonError> {
        if self.stack.len() >= MAX_DEPTH {
            return Err(JsonError::Depth);
        }
        self.stack.push(object);
        self.mode = if object {
            Mode::ObjFirst
        } else {
            Mode::ArrFirst
        };
        sink(if object {
            Event::ObjStart
        } else {
            Event::ArrStart
        });
        Ok(())
    }

    fn close<F: FnMut(Event<'_>)>(&mut self, object: bool, sink: &mut F) -> Result<(), JsonError> {
        if self.stack.pop() != Some(object) {
            return Err(JsonError::Syntax);
        }
        self.after_value();
        sink(if object { Event::ObjEnd } else { Event::ArrEnd });
        Ok(())
    }

    fn after_value(&mut self) {
        self.mode = if self.stack.is_empty() {
            Mode::Done
        } else {
            Mode::After
        };
    }

    fn begin_string(&mut self, key: bool) {
        self.buf.clear();
        self.over = false;
        self.high = None;
        self.lex = Lex::Str {
            key,
            esc: Esc::Plain,
        };
    }

    fn push(&mut self, b: u8) {
        if self.buf.len() < MAX_TEXT {
            self.buf.push(b);
        } else {
            self.over = true;
        }
    }

    fn push_char(&mut self, c: char) {
        let mut utf8 = [0u8; 4];
        for &b in c.encode_utf8(&mut utf8).as_bytes() {
            self.push(b);
        }
    }

    fn string_byte<F: FnMut(Event<'_>)>(
        &mut self,
        b: u8,
        key: bool,
        esc: Esc,
        sink: &mut F,
    ) -> Result<(), JsonError> {
        match esc {
            Esc::Plain => {
                if self.high.is_some() && b != b'\\' {
                    return Err(JsonError::Escape);
                }
                match b {
                    b'"' => self.end_string(key, sink),
                    b'\\' => {
                        self.lex = Lex::Str {
                            key,
                            esc: Esc::Slash,
                        };
                        Ok(())
                    }
                    0..=0x1f => Err(JsonError::Syntax),
                    _ => {
                        self.push(b);
                        Ok(())
                    }
                }
            }
            Esc::Slash => {
                if self.high.is_some() && b != b'u' {
                    return Err(JsonError::Escape);
                }
                let c = match b {
                    b'"' => '"',
                    b'\\' => '\\',
                    b'/' => '/',
                    b'b' => '\u{8}',
                    b'f' => '\u{c}',
                    b'n' => '\n',
                    b'r' => '\r',
                    b't' => '\t',
                    b'u' => {
                        self.lex = Lex::Str {
                            key,
                            esc: Esc::Hex { left: 4, acc: 0 },
                        };
                        return Ok(());
                    }
                    _ => return Err(JsonError::Escape),
                };
                self.push_char(c);
                self.lex = Lex::Str {
                    key,
                    esc: Esc::Plain,
                };
                Ok(())
            }
            Esc::Hex { left, acc } => {
                let digit = (b as char).to_digit(16).ok_or(JsonError::Escape)? as u16;
                let acc = acc << 4 | digit;
                if left > 1 {
                    self.lex = Lex::Str {
                        key,
                        esc: Esc::Hex {
                            left: left - 1,
                            acc,
                        },
                    };
                    return Ok(());
                }
                self.lex = Lex::Str {
                    key,
                    esc: Esc::Plain,
                };
                self.unit(acc)
            }
        }
    }

    /// One `\uXXXX`: surrogates must come as a high one followed by a low one.
    fn unit(&mut self, u: u16) -> Result<(), JsonError> {
        let c = match (self.high.take(), u) {
            (Some(high), 0xDC00..=0xDFFF) => {
                0x1_0000 + (u32::from(high - 0xD800) << 10) + u32::from(u - 0xDC00)
            }
            (Some(_), _) | (None, 0xDC00..=0xDFFF) => return Err(JsonError::Escape),
            (None, 0xD800..=0xDBFF) => {
                self.high = Some(u);
                return Ok(());
            }
            (None, _) => u32::from(u),
        };
        self.push_char(char::from_u32(c).ok_or(JsonError::Escape)?);
        Ok(())
    }

    fn end_string<F: FnMut(Event<'_>)>(
        &mut self,
        key: bool,
        sink: &mut F,
    ) -> Result<(), JsonError> {
        self.lex = Lex::None;
        let text = if self.over {
            None
        } else {
            Some(std::str::from_utf8(&self.buf).map_err(|_| JsonError::Utf8)?)
        };
        sink(if key {
            Event::Key(text)
        } else {
            Event::Str(text)
        });
        self.buf.clear();
        self.over = false;
        if key {
            self.mode = Mode::Colon;
        } else {
            self.after_value();
        }
        Ok(())
    }

    fn end_atom<F: FnMut(Event<'_>)>(&mut self, sink: &mut F) -> Result<(), JsonError> {
        self.lex = Lex::None;
        let event = classify(&self.buf, self.over)?;
        sink(event);
        self.buf.clear();
        self.over = false;
        self.after_value();
        Ok(())
    }
}

fn classify(atom: &[u8], over: bool) -> Result<Event<'static>, JsonError> {
    if !over {
        match atom {
            b"true" => return Ok(Event::Bool(true)),
            b"false" => return Ok(Event::Bool(false)),
            b"null" => return Ok(Event::Null),
            _ => {}
        }
    }
    let number = if over {
        atom.first()
            .is_some_and(|b| *b == b'-' || b.is_ascii_digit())
    } else {
        is_number(atom)
    };
    if !number {
        return Err(JsonError::Syntax);
    }
    let whole = !over && atom.iter().all(u8::is_ascii_digit);
    let value = if whole {
        std::str::from_utf8(atom).ok().and_then(|s| s.parse().ok())
    } else {
        None
    };
    Ok(Event::Num(value))
}

/// `-?(0|[1-9][0-9]*)(\.[0-9]+)?([eE][+-]?[0-9]+)?`
fn is_number(atom: &[u8]) -> bool {
    fn digits(rest: &[u8]) -> Option<&[u8]> {
        let n = rest.iter().take_while(|b| b.is_ascii_digit()).count();
        (n > 0).then(|| &rest[n..])
    }
    let rest = atom.strip_prefix(b"-").unwrap_or(atom);
    let mut rest = match rest.split_first() {
        Some((b'0', tail)) => tail,
        Some((b'1'..=b'9', _)) => match digits(rest) {
            Some(tail) => tail,
            None => return false,
        },
        _ => return false,
    };
    if let Some(tail) = rest.strip_prefix(b".") {
        rest = match digits(tail) {
            Some(tail) => tail,
            None => return false,
        };
    }
    if let Some(tail) = rest.strip_prefix(b"e").or_else(|| rest.strip_prefix(b"E")) {
        let tail = tail
            .strip_prefix(b"+")
            .or_else(|| tail.strip_prefix(b"-"))
            .unwrap_or(tail);
        rest = match digits(tail) {
            Some(tail) => tail,
            None => return false,
        };
    }
    rest.is_empty()
}
