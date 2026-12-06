// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The update's NVS keys, in one place: `Key` names each `upd.*` entry and its kind, `UpdState` is what they
//! hold decoded (`load`), `Write` is one change to one key (`value` is what `commit` puts, `None` erases), `Kv` is the port the platform and
//! the sim implement over the settings namespace. Every decoder reads outside bytes: a wrong kind, a cut or a damaged value gives the
//! key's default and never a panic. A key an older version ignores does not raise `K_DATA_GEN`; B writes only these keys.

use super::super::manifest::json::MAX_TEXT;
use super::super::manifest::releases::Release;
use super::super::version::Version;
use crate::params::{UpdateChannel, P_UPD_CHANNEL};
use crate::time::UnixSecs;

/// Failed versions kept; the oldest goes first.
pub const MAX_FAILED: usize = 8;
/// Card files reported and remembered by their SHA-256; the oldest goes first.
pub const MAX_BAD_FILES: usize = 4;

/// The `upd.*` entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    /// The last look's UTC (u32 stamp, 0 = never).
    Look,
    /// How the last look ended (u8, `LookStatus::code`). The page shows a failure with its reason.
    Result,
    /// The channel (u8: 0 stable, 1 preview).
    Chan,
    /// The highest data generation this device has run (u32).
    Gen,
    /// Failed versions, at most `MAX_FAILED` (blob: tags joined by `\n`).
    Fail,
    /// The offered release (str: `version|published stamp|notes url`).
    Offer,
    /// SHA-256s of card files already reported, at most `MAX_BAD_FILES` (blob: 32 bytes each).
    Bad,
}

/// How a key is stored in the NVS.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    U8,
    U32,
    Blob,
    Str,
}

/// A stored value.
#[derive(Clone, PartialEq, Eq)]
pub enum Value {
    U8(u8),
    U32(u32),
    Blob(Vec<u8>),
    Str(String),
}

// A value is a time, a version or a hash: nothing secret, but the size is all a log needs.
impl std::fmt::Debug for Value {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Value::U8(n) => write!(f, "U8({n})"),
            Value::U32(n) => write!(f, "U32({n})"),
            Value::Blob(b) => write!(f, "Blob({} B)", b.len()),
            Value::Str(s) => write!(f, "Str({} B)", s.len()),
        }
    }
}

impl Key {
    pub const ALL: [Key; 7] = [
        Key::Look,
        Key::Result,
        Key::Chan,
        Key::Gen,
        Key::Fail,
        Key::Offer,
        Key::Bad,
    ];

    /// The NVS key (at most 15 bytes).
    pub const fn name(self) -> &'static str {
        match self {
            Key::Look => "upd.look",
            Key::Result => "upd.res",
            Key::Chan => "upd.chan",
            Key::Gen => "upd.gen",
            Key::Fail => "upd.fail",
            Key::Offer => "upd.offer",
            Key::Bad => "upd.bad",
        }
    }

    pub const fn kind(self) -> Kind {
        match self {
            Key::Result | Key::Chan => Kind::U8,
            Key::Look | Key::Gen => Kind::U32,
            Key::Fail | Key::Bad => Kind::Blob,
            Key::Offer => Kind::Str,
        }
    }
}

/// The write failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KvError;

/// The `upd.*` entries of the settings namespace. `get` answers `None` for an absent key; a value of another kind than `Key::kind` is
/// as good as absent to the decoders.
pub trait Kv {
    fn get(&mut self, key: Key) -> Option<Value>;
    fn put(&mut self, key: Key, value: Value) -> Result<(), KvError>;
    fn erase(&mut self, key: Key) -> Result<(), KvError>;
}

/// Why the last look failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LookFailure {
    /// No answer: not reachable, a timeout, a refused connection.
    NoAnswer,
    /// An answer that is no release list.
    BadAnswer,
}

/// How the last look ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LookStatus {
    Answered,
    Failed(LookFailure),
}

impl LookStatus {
    pub const fn code(self) -> u8 {
        match self {
            LookStatus::Answered => 1,
            LookStatus::Failed(LookFailure::NoAnswer) => 2,
            LookStatus::Failed(LookFailure::BadAnswer) => 3,
        }
    }

    pub const fn from_code(code: u8) -> Option<LookStatus> {
        match code {
            1 => Some(LookStatus::Answered),
            2 => Some(LookStatus::Failed(LookFailure::NoAnswer)),
            3 => Some(LookStatus::Failed(LookFailure::BadAnswer)),
            _ => None,
        }
    }
}

/// The versions marked failed on this device: never offered again.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FailedList(Vec<Version>);

impl FailedList {
    pub fn versions(&self) -> &[Version] {
        &self.0
    }

    pub fn contains(&self, version: &Version) -> bool {
        self.0.contains(version)
    }

    /// This list with `version` last (a repeat moves to the end); the oldest goes beyond `MAX_FAILED`.
    pub fn with(&self, version: Version) -> FailedList {
        let mut list: Vec<Version> = self.0.iter().filter(|v| **v != version).cloned().collect();
        list.push(version);
        let extra = list.len().saturating_sub(MAX_FAILED);
        list.drain(..extra);
        FailedList(list)
    }

    pub fn encode(&self) -> Vec<u8> {
        let texts: Vec<String> = self.0.iter().map(Version::to_string).collect();
        texts.join("\n").into_bytes()
    }

    /// The valid versions of a stored list (a damaged line is dropped), a repeat once, the last `MAX_FAILED`.
    pub fn decode(bytes: &[u8]) -> FailedList {
        let Ok(text) = std::str::from_utf8(bytes) else {
            return FailedList::default();
        };
        let mut list = FailedList::default();
        for version in text.split('\n').filter_map(|t| Version::parse(t).ok()) {
            list = list.with(version);
        }
        list
    }
}

/// SHA-256s of card files that failed their check and were reported.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BadFiles(Vec<[u8; 32]>);

impl BadFiles {
    pub fn contains(&self, sha256: &[u8; 32]) -> bool {
        self.0.contains(sha256)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn with(&self, sha256: [u8; 32]) -> BadFiles {
        let mut list: Vec<[u8; 32]> = self.0.iter().filter(|s| **s != sha256).copied().collect();
        list.push(sha256);
        let extra = list.len().saturating_sub(MAX_BAD_FILES);
        list.drain(..extra);
        BadFiles(list)
    }

    pub fn encode(&self) -> Vec<u8> {
        self.0.concat()
    }

    /// Whole 32-byte hashes only; the last `MAX_BAD_FILES`.
    pub fn decode(bytes: &[u8]) -> BadFiles {
        let mut list = BadFiles::default();
        for chunk in bytes.chunks_exact(32) {
            let mut sha = [0u8; 32];
            sha.copy_from_slice(chunk);
            list = list.with(sha);
        }
        list
    }
}

/// The release the last look offered: what Home's mark, the `UPDATE` row and the page show. Not the asset URLs: a download
/// asks GitHub again, and a URL that may carry a token is never kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredOffer {
    pub version: Version,
    pub published: Option<UnixSecs>,
    pub notes_url: Option<String>,
}

impl StoredOffer {
    pub fn of(release: &Release) -> StoredOffer {
        StoredOffer {
            version: release.version.clone(),
            published: release.published,
            notes_url: release.notes_url.clone().filter(|u| plain_url(u)),
        }
    }

    pub fn encode(&self) -> String {
        let stamp = self.published.map_or(0, UnixSecs::to_stamp);
        format!(
            "{}|{stamp}|{}",
            self.version,
            self.notes_url.as_deref().unwrap_or("")
        )
    }

    /// `None` for a text that holds no version; a damaged time or URL is dropped, the version stays.
    pub fn decode(text: &str) -> Option<StoredOffer> {
        let mut parts = text.splitn(3, '|');
        let version = Version::parse(parts.next()?).ok()?;
        let published = parts
            .next()
            .and_then(|s| s.parse::<u32>().ok())
            .and_then(UnixSecs::from_stamp);
        let notes_url = parts.next().filter(|u| plain_url(u)).map(str::to_owned);
        Some(StoredOffer {
            version,
            published,
            notes_url,
        })
    }
}

/// An `https` link of visible ASCII without the characters the page would have to escape; the same rule as the release list's.
fn plain_url(url: &str) -> bool {
    url.len() <= MAX_TEXT
        && url.starts_with("https://")
        && url
            .bytes()
            .all(|b| (0x21..=0x7e).contains(&b) && !b"\"'<>\\`".contains(&b))
}

/// Everything the update keeps in the NVS, decoded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdState {
    /// `None`: never looked (or the clock was not set).
    pub look: Option<UnixSecs>,
    /// `None`: no look yet.
    pub result: Option<LookStatus>,
    pub channel: UpdateChannel,
    pub data_gen: u32,
    pub failed: FailedList,
    pub offer: Option<StoredOffer>,
    pub bad_files: BadFiles,
}

impl Default for UpdState {
    fn default() -> UpdState {
        UpdState {
            look: None,
            result: None,
            channel: P_UPD_CHANNEL,
            data_gen: 0,
            failed: FailedList::default(),
            offer: None,
            bad_files: BadFiles::default(),
        }
    }
}

/// One change to one key; `UpdState::apply` mirrors it in memory, `commit` stores it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Write {
    Look(Option<UnixSecs>),
    Result(LookStatus),
    Chan(UpdateChannel),
    Gen(u32),
    Fail(FailedList),
    Offer(Option<StoredOffer>),
    Bad(BadFiles),
}

impl Write {
    pub fn key(&self) -> Key {
        match self {
            Write::Look(_) => Key::Look,
            Write::Result(_) => Key::Result,
            Write::Chan(_) => Key::Chan,
            Write::Gen(_) => Key::Gen,
            Write::Fail(_) => Key::Fail,
            Write::Offer(_) => Key::Offer,
            Write::Bad(_) => Key::Bad,
        }
    }

    /// What the key holds afterwards; `None` erases it.
    pub fn value(&self) -> Option<Value> {
        match self {
            Write::Look(at) => Some(Value::U32(at.map_or(0, UnixSecs::to_stamp))),
            Write::Result(status) => Some(Value::U8(status.code())),
            Write::Chan(channel) => Some(Value::U8(channel_code(*channel))),
            Write::Gen(generation) => Some(Value::U32(*generation)),
            Write::Fail(list) => Some(Value::Blob(list.encode())),
            Write::Offer(offer) => offer.as_ref().map(|o| Value::Str(o.encode())),
            Write::Bad(list) => Some(Value::Blob(list.encode())),
        }
    }

    pub fn commit(&self, kv: &mut dyn Kv) -> Result<(), KvError> {
        match self.value() {
            Some(value) => kv.put(self.key(), value),
            None => kv.erase(self.key()),
        }
    }
}

pub const fn channel_code(channel: UpdateChannel) -> u8 {
    match channel {
        UpdateChannel::Stable => 0,
        UpdateChannel::Preview => 1,
    }
}

/// An unknown code is the default channel.
pub const fn channel_of(code: u8) -> UpdateChannel {
    match code {
        0 => UpdateChannel::Stable,
        1 => UpdateChannel::Preview,
        _ => P_UPD_CHANNEL,
    }
}

impl UpdState {
    pub fn load(kv: &mut dyn Kv) -> UpdState {
        let mut state = UpdState::default();
        if let Some(Value::U32(stamp)) = kv.get(Key::Look) {
            state.look = UnixSecs::from_stamp(stamp);
        }
        if let Some(Value::U8(code)) = kv.get(Key::Result) {
            state.result = LookStatus::from_code(code);
        }
        if let Some(Value::U8(code)) = kv.get(Key::Chan) {
            state.channel = channel_of(code);
        }
        if let Some(Value::U32(generation)) = kv.get(Key::Gen) {
            state.data_gen = generation;
        }
        if let Some(Value::Blob(bytes)) = kv.get(Key::Fail) {
            state.failed = FailedList::decode(&bytes);
        }
        if let Some(Value::Str(text)) = kv.get(Key::Offer) {
            state.offer = StoredOffer::decode(&text);
        }
        if let Some(Value::Blob(bytes)) = kv.get(Key::Bad) {
            state.bad_files = BadFiles::decode(&bytes);
        }
        state
    }

    pub fn apply(&mut self, write: &Write) {
        match write {
            Write::Look(at) => self.look = *at,
            Write::Result(status) => self.result = Some(*status),
            Write::Chan(channel) => self.channel = *channel,
            Write::Gen(generation) => self.data_gen = *generation,
            Write::Fail(list) => self.failed = list.clone(),
            Write::Offer(offer) => self.offer = offer.clone(),
            Write::Bad(list) => self.bad_files = list.clone(),
        }
    }

    /// Applies `write` here and stores it.
    pub fn commit(&mut self, write: Write, kv: &mut dyn Kv) -> Result<(), KvError> {
        self.apply(&write);
        write.commit(kv)
    }

    /// `version` failed on this device: the write that adds it to `upd.fail`.
    pub fn mark_failed(&self, version: Version) -> Write {
        Write::Fail(self.failed.with(version))
    }

    /// The healthy start of a build with data generation `running`: `upd.gen` holds the highest generation this device has
    /// run, so a downgrade never lowers it. `None` when nothing changes.
    pub fn raise_gen(&self, running: u32) -> Option<Write> {
        (running > self.data_gen).then_some(Write::Gen(running))
    }

    /// The owner picked a channel: it applies at the next look, so only an offer the new channel could not see goes
    /// (a pre-release when the channel is stable).
    pub fn set_channel(&self, channel: UpdateChannel) -> Vec<Write> {
        let mut writes = vec![Write::Chan(channel)];
        let stale = channel == UpdateChannel::Stable
            && self
                .offer
                .as_ref()
                .is_some_and(|o| o.version.is_prerelease());
        if stale {
            writes.push(Write::Offer(None));
        }
        writes
    }

    /// A new owner key may make a reported card file pass: the list is forgotten (the owner-key change calls it).
    pub fn forget_bad_files(&self) -> Option<Write> {
        (!self.bad_files.is_empty()).then(|| Write::Bad(BadFiles::default()))
    }
}
