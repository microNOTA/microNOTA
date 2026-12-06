// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The card's three NVS keys: `card.on` (u8, 1 = encryption is on), `card.key` (blob, the 16
//! secret bytes, nothing else) and `card.plain` (u8, 1 = the owner chose "Use plain for now": a plain card is mounted while encryption is on). [`CardSetting::load`] decodes outside bytes without a panic: a key of the wrong kind or length is
//! absent, and `card.on` without a usable key reads as off. [`Write`] is one change to one key; the turn-on writes the key first and
//! `card.on` after it, the turn-off clears `card.on` first and the key after it, so a cut between them never leaves a device that says
//! "on" without its key. The key is stored only here and in the recovery code the owner wrote down (the secret's `Debug` prints `(..)`).

use super::secret::CardSecret;

/// `card.on`.
pub const KEY_ON: &str = "card.on";
/// `card.key`.
pub const KEY_KEY: &str = "card.key";
/// `card.plain`.
pub const KEY_PLAIN: &str = "card.plain";

/// The three entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    On,
    Key,
    Plain,
}

impl Key {
    pub const ALL: [Key; 3] = [Key::On, Key::Key, Key::Plain];

    /// The NVS key (at most 15 bytes).
    pub const fn name(self) -> &'static str {
        match self {
            Key::On => KEY_ON,
            Key::Key => KEY_KEY,
            Key::Plain => KEY_PLAIN,
        }
    }
}

/// A stored value.
#[derive(Clone, PartialEq, Eq)]
pub enum Value {
    U8(u8),
    Blob(Vec<u8>),
}

// A blob here is the card's secret: only its size is ever shown.
impl std::fmt::Debug for Value {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Value::U8(n) => write!(f, "U8({n})"),
            Value::Blob(bytes) => write!(f, "Blob({} B)", bytes.len()),
        }
    }
}

/// The write failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KvError;

/// The entries of the settings namespace. `get` answers `None` for an absent key; a value of another kind is as good as absent.
pub trait Kv {
    fn get(&mut self, key: Key) -> Option<Value>;
    fn put(&mut self, key: Key, value: Value) -> Result<(), KvError>;
    fn erase(&mut self, key: Key) -> Result<(), KvError>;
}

/// One change to one key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Write {
    On(bool),
    /// `None` destroys the key.
    Key(Option<CardSecret>),
    /// The owner's "Use plain for now".
    Plain(bool),
}

impl Write {
    pub const fn key(&self) -> Key {
        match self {
            Write::On(_) => Key::On,
            Write::Key(_) => Key::Key,
            Write::Plain(_) => Key::Plain,
        }
    }

    /// What the key holds afterwards; `None` erases it.
    #[must_use]
    pub fn value(&self) -> Option<Value> {
        match self {
            Write::On(on) => Some(Value::U8(u8::from(*on))),
            Write::Plain(plain) => Some(Value::U8(u8::from(*plain))),
            Write::Key(secret) => secret
                .as_ref()
                .map(|secret| Value::Blob(secret.expose().to_vec())),
        }
    }

    pub fn commit(&self, kv: &mut dyn Kv) -> Result<(), KvError> {
        match self.value() {
            Some(value) => kv.put(self.key(), value),
            None => kv.erase(self.key()),
        }
    }
}

/// What the keys hold decoded.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CardSetting {
    on: bool,
    secret: Option<CardSecret>,
    plain: bool,
}

impl CardSetting {
    pub fn load(kv: &mut dyn Kv) -> CardSetting {
        let on = matches!(kv.get(Key::On), Some(Value::U8(1)));
        let secret = match kv.get(Key::Key) {
            Some(Value::Blob(bytes)) => <[u8; 16]>::try_from(bytes.as_slice())
                .ok()
                .map(CardSecret::from_bytes),
            _ => None,
        };
        let plain = matches!(kv.get(Key::Plain), Some(Value::U8(1)));
        CardSetting { on, secret, plain }
    }

    /// Encryption is on: the key is there and `card.on` says so.
    #[must_use]
    pub fn encrypted(&self) -> bool {
        self.on && self.secret.is_some()
    }

    /// The key the card is mounted with, when encryption is on.
    #[must_use]
    pub fn secret(&self) -> Option<&CardSecret> {
        self.secret.as_ref().filter(|_| self.on)
    }

    /// The owner chose "Use plain for now" (and no other choice was made since).
    #[must_use]
    pub fn plain_chosen(&self) -> bool {
        self.plain
    }

    /// A plain card may be mounted: encryption is off, or the owner chose to use it plain for now.
    #[must_use]
    pub fn allow_plain(&self) -> bool {
        !self.encrypted() || self.plain
    }

    /// The writes of the turn-on, in this order: the plain choice goes first (a cut leaves a plain card refused, never mounted by
    /// mistake), the key before the flag.
    #[must_use]
    pub fn turn_on(secret: CardSecret) -> [Write; 3] {
        [
            Write::Plain(false),
            Write::Key(Some(secret)),
            Write::On(true),
        ]
    }

    /// The writes of the turn-off, in this order: the flag first, the key after it, the plain choice last (it means nothing without
    /// encryption).
    #[must_use]
    pub fn turn_off() -> [Write; 3] {
        [Write::On(false), Write::Key(None), Write::Plain(false)]
    }

    /// The write of "Format encrypted" on the stored key: nothing but the plain choice goes, before the erase.
    #[must_use]
    pub fn format_kept() -> [Write; 1] {
        [Write::Plain(false)]
    }

    /// The write of "Use plain for now".
    #[must_use]
    pub fn use_plain() -> [Write; 1] {
        [Write::Plain(true)]
    }

    pub fn apply(&mut self, write: &Write) {
        match write {
            Write::On(on) => self.on = *on,
            Write::Key(secret) => self.secret = secret.clone(),
            Write::Plain(plain) => self.plain = *plain,
        }
    }

    /// Applies each write here and stores it, stopping at the first that fails.
    pub fn commit(&mut self, writes: &[Write], kv: &mut dyn Kv) -> Result<(), KvError> {
        for write in writes {
            write.commit(kv)?;
            self.apply(write);
        }
        Ok(())
    }
}
