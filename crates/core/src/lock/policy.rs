// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The lock's policy: which
//! patterns and PINs setup refuses (`check_pattern`, `check_pin`: `P_PIN_LEN` digits, not trivial), the counter that is
//! written **before** an entry is checked (`begin` → `Pending` → `written` → `Armed` → `verify` or `check` (a `Check` to run on a worker) → `Checked` → `finish`: the
//! types make the order the only one that compiles), the pattern only below `P_DLOCK_PATTERN_TRIES` failures (`open_pin`
//! gives its tries up), titles only with `TITLES` on and no failure, the waits as absolute UTC (`lock.until`; a clock not set, or a stored time further off than the full wait,
//! means the full wait again and a new anchor), tries left, the wipe at `lock.wipe`, and the `lock.*` encodings (PBKDF2 hashes
//! with a salt, `K_LOCK_ITER`). Pure: the caller passes the clock, the salts and the NVS values and writes what `Writes` says.
//! Nothing secret prints: `Debug` of a record, a hash, a raw value or an entry shows no value.

use std::fmt;

use super::input::{Pattern, Pin};
use crate::auth::hash::{ct_eq, pbkdf2_sha256, DIGEST_LEN};
use crate::params::{
    dlock_wait, K_LOCK_ITER, P_DLOCK_N_RANGE, P_DLOCK_PATTERN_TRIES, P_DLOCK_WARN, P_PIN_LEN,
};
use crate::ports::SettingsError;
use crate::time::{Millis, UnixSecs};

/// The NVS keys of the lock.
pub const KEY_PAT: &str = "lock.pat";
pub const KEY_PIN: &str = "lock.pin";
pub const KEY_N: &str = "lock.n";
pub const KEY_FAIL: &str = "lock.fail";
pub const KEY_UNTIL: &str = "lock.until";
pub const KEY_WIPE: &str = "lock.wipe";
pub const KEY_TITLES: &str = "lock.titles";

/// Bytes of a salt; the platform fills it from the random generator.
pub const SALT_LEN: usize = 16;
/// The highest wipe threshold a setting may hold; the counter itself saturates at `u8::MAX`.
pub const WIPE_MAX: u8 = 99;

const PAT_BYTES: usize = SALT_LEN + DIGEST_LEN;
const PIN_BYTES: usize = 1 + PAT_BYTES;

pub type Salt = [u8; SALT_LEN];

/// Why setup refuses what the owner entered (the screens say it).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// The pattern's length is outside `P_DLOCK_N`'s range.
    PatternLength,
    /// One symbol repeated, or a strict alternation of two.
    PatternTrivial,
    /// Not `P_PIN_LEN` digits.
    PinLength,
    /// Four equal digits, or digits that each go one up or each go one down.
    PinTrivial,
}

/// Refuses a pattern of the wrong length, one symbol repeated and a strict alternation of two.
pub fn check_pattern(pattern: &Pattern) -> Result<(), Refusal> {
    let s = pattern.symbols();
    if !(P_DLOCK_N_RANGE.0..=P_DLOCK_N_RANGE.1).contains(&s.len()) {
        return Err(Refusal::PatternLength);
    }
    let repeated = s.iter().all(|x| *x == s[0]);
    let alternating = s[0] != s[1] && s.iter().enumerate().all(|(i, x)| *x == s[i % 2]);
    if repeated || alternating {
        return Err(Refusal::PatternTrivial);
    }
    Ok(())
}

/// Refuses a PIN of the wrong length, four equal digits and a run one up or one down (`1234`, `9876`); a PIN of
/// `P_PIN_LEN` digits is always stronger than a pattern (a const assert in `params`).
pub fn check_pin(pin: &Pin) -> Result<(), Refusal> {
    let d = pin.digits();
    if d.len() != P_PIN_LEN {
        return Err(Refusal::PinLength);
    }
    let steps: Vec<i16> = d
        .windows(2)
        .map(|w| i16::from(w[1]) - i16::from(w[0]))
        .collect();
    if steps.iter().all(|s| *s == 0)
        || steps.iter().all(|s| *s == 1)
        || steps.iter().all(|s| *s == -1)
    {
        return Err(Refusal::PinTrivial);
    }
    Ok(())
}

/// The wipe's setting: off, or the failure that wipes (`lock.wipe`, 0 = off).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Wipe(Option<u8>);

impl Wipe {
    pub const OFF: Wipe = Wipe(None);

    /// A threshold from `P_DLOCK_WARN` (so the warning comes first) to [`WIPE_MAX`].
    pub const fn at(threshold: u8) -> Option<Wipe> {
        if threshold as u32 >= P_DLOCK_WARN && threshold <= WIPE_MAX {
            Some(Wipe(Some(threshold)))
        } else {
            None
        }
    }

    pub const fn threshold(self) -> Option<u8> {
        self.0
    }

    const fn stored(self) -> u8 {
        match self.0 {
            Some(t) => t,
            None => 0,
        }
    }

    const fn from_stored(value: u8) -> Option<Wipe> {
        if value == 0 {
            Some(Wipe::OFF)
        } else {
            Wipe::at(value)
        }
    }
}

/// Tries left before the wipe: from the `P_DLOCK_WARN`th failure on, while the wipe is on.
pub fn tries_left(failures: u32, wipe: Wipe) -> Option<u32> {
    let threshold = u32::from(wipe.threshold()?);
    (failures >= P_DLOCK_WARN).then(|| threshold.saturating_sub(failures))
}

/// A salted PBKDF2 hash of a pattern's or PIN's bytes.
#[derive(Clone, PartialEq, Eq)]
struct Hashed {
    salt: Salt,
    hash: [u8; DIGEST_LEN],
}

impl Hashed {
    fn make(salt: Salt, secret: &[u8]) -> Hashed {
        Hashed {
            salt,
            hash: pbkdf2_sha256(secret, &salt, K_LOCK_ITER),
        }
    }

    fn matches(&self, secret: &[u8]) -> bool {
        ct_eq(&pbkdf2_sha256(secret, &self.salt, K_LOCK_ITER), &self.hash)
    }

    fn to_bytes(&self) -> Vec<u8> {
        [self.salt.as_slice(), self.hash.as_slice()].concat()
    }

    fn from_bytes(bytes: &[u8]) -> Option<Hashed> {
        let (salt, hash) = bytes.split_at_checked(SALT_LEN)?;
        Some(Hashed {
            salt: salt.try_into().ok()?,
            hash: hash.try_into().ok()?,
        })
    }
}

/// What the owner entered, to be checked against the record.
#[derive(Clone, PartialEq, Eq)]
pub enum Entry {
    Pattern(Pattern),
    Pin(Pin),
}

impl fmt::Debug for Entry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Entry::Pattern(p) => write!(f, "Entry::{p:?}"),
            Entry::Pin(p) => write!(f, "Entry::{p:?}"),
        }
    }
}

/// The wait before the next entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Wait {
    pub remaining: Millis,
    /// The clock was not set, or behind the stored time: the full wait applies again.
    pub restarted: bool,
}

/// The NVS values to write; `None` leaves the key as it is. `until` 0 clears it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Writes {
    pub fail: Option<u8>,
    pub until: Option<u32>,
}

impl Writes {
    pub fn is_empty(&self) -> bool {
        self.fail.is_none() && self.until.is_none()
    }

    /// What the NVS holds afterwards (the sim's and the tests' store).
    pub fn apply(&self, raw: &mut Raw) {
        raw.fail = self.fail.or(raw.fail);
        raw.until = self.until.or(raw.until);
    }
}

/// The counter is up and an entry may be checked once the caller has written it.
#[derive(Debug)]
#[must_use = "write the counter, then call written()"]
pub struct Pending(());

impl Pending {
    /// The caller's write of [`Writes`] returned Ok: only now may the entry be checked.
    pub fn written(self) -> Armed {
        Armed(())
    }
}

/// The counter is in the encrypted settings.
#[derive(Debug)]
#[must_use]
pub struct Armed(());

/// An entry was checked; [`LockRecord::finish`] gives the outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub struct Checked(bool);

/// The slow part of an entry's check, made once the counter is stored (`LockRecord::check`): the executor runs it on a worker
/// thread and gives the answer back to the application, which finishes the entry. It holds the stored hash and what was entered,
/// so it can leave the `app` thread; nothing of it prints.
#[derive(Clone, PartialEq, Eq)]
pub struct Check {
    /// `None`: a lock that never opens (`LockRecord::sealed`).
    hashed: Option<Hashed>,
    entry: Entry,
    /// The pattern is still taken (fewer failures than `P_DLOCK_PATTERN_TRIES` before this one).
    allowed: bool,
}

impl fmt::Debug for Check {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Check({:?})", self.entry)
    }
}

impl Check {
    /// The PBKDF2 compare: this is the work that takes seconds on the board.
    pub fn run(&self) -> Checked {
        let ok = self
            .hashed
            .as_ref()
            .is_some_and(|hashed| match &self.entry {
                Entry::Pattern(p) => self.allowed && hashed.matches(&p.to_bytes()),
                Entry::Pin(p) => hashed.matches(&p.to_bytes()),
            });
        Checked(ok)
    }
}

#[derive(Debug)]
pub enum Begin {
    /// An entry may be checked once `writes` is stored.
    Try { pending: Pending, writes: Writes },
    /// The wait is running: nothing is counted, nothing is checked (`writes` may anchor it).
    Wait { wait: Wait, writes: Writes },
    /// A pattern after `P_DLOCK_PATTERN_TRIES` failures: nothing is counted; show the combination lock.
    PinRequired,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// The entry was right: the counter and the wait are cleared.
    Unlocked { writes: Writes },
    /// The entry was wrong; `wait` is the one it starts, `tries_left` the warning when it applies.
    Failed {
        writes: Writes,
        failures: u32,
        wait: Option<Wait>,
        tries_left: Option<u32>,
    },
    /// The wrong entry reached the threshold: do the factory reset with the card.
    Wipe,
}

/// The lock: two hashes, the pattern's length, the counter, the wait, the wipe and `TITLES`.
#[derive(Clone, PartialEq, Eq)]
pub struct LockRecord {
    pat: Hashed,
    pin: Hashed,
    pin_len: u8,
    n: u8,
    fail: u8,
    until: Option<UnixSecs>,
    wipe: Wipe,
    titles: bool,
    /// A record that is damaged or unreadable: nothing entered matches it (`LockRecord::sealed`).
    sealed: bool,
}

impl fmt::Debug for LockRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "LockRecord(n {}, fail {})", self.n, self.fail)
    }
}

impl LockRecord {
    /// A new lock from a checked pattern and PIN; each gets its own salt. `titles`: the switch `TITLES`.
    pub fn setup(
        pattern: &Pattern,
        pattern_salt: Salt,
        pin: &Pin,
        pin_salt: Salt,
        wipe: Wipe,
        titles: bool,
    ) -> Result<LockRecord, Refusal> {
        check_pattern(pattern)?;
        let n = pattern.symbols().len();
        check_pin(pin)?;
        Ok(LockRecord {
            pat: Hashed::make(pattern_salt, &pattern.to_bytes()),
            pin: Hashed::make(pin_salt, &pin.to_bytes()),
            pin_len: u8::try_from(pin.digits().len()).unwrap_or(u8::MAX),
            n: u8::try_from(n).unwrap_or(u8::MAX),
            fail: 0,
            until: None,
            wipe,
            titles,
            sealed: false,
        })
    }

    /// What a device with a damaged or unreadable lock record gets: a lock that never opens. The wheels
    /// are the only mode (the pattern's tries are used up), nothing entered matches, and the wipe is off, so no entry destroys data.
    /// The way out is the factory reset from outside (a flash, `espflash erase-flash`).
    pub fn sealed() -> LockRecord {
        let none = Hashed {
            salt: [0; SALT_LEN],
            hash: [0; DIGEST_LEN],
        };
        LockRecord {
            pat: none.clone(),
            pin: none,
            pin_len: u8::try_from(P_PIN_LEN).unwrap_or(u8::MAX),
            n: u8::try_from(P_DLOCK_N_RANGE.0).unwrap_or(u8::MAX),
            fail: u8::try_from(P_DLOCK_PATTERN_TRIES).unwrap_or(u8::MAX),
            until: None,
            wipe: Wipe::OFF,
            titles: false,
            sealed: true,
        }
    }

    /// A lock that never opens (damaged or unreadable keys).
    pub fn is_sealed(&self) -> bool {
        self.sealed
    }

    /// The lock the application is told at start from what the settings gave: no keys is no lock, a record that was read is the
    /// lock, and a record that is damaged (`Corrupt`) or could not be read **closes the device** instead of opening it.
    pub fn at_start(read: Result<Raw, SettingsError>) -> Option<LockRecord> {
        match read.map(|raw| LockRecord::from_raw(&raw)) {
            Ok(Ok(record)) => record,
            Ok(Err(Corrupt)) | Err(_) => Some(LockRecord::sealed()),
        }
    }

    /// The pattern's length (`lock.n`) and the PIN's: the screens need both.
    pub fn pattern_len(&self) -> usize {
        usize::from(self.n)
    }

    pub fn pin_len(&self) -> usize {
        usize::from(self.pin_len)
    }

    pub fn failures(&self) -> u32 {
        u32::from(self.fail)
    }

    pub fn wipe(&self) -> Wipe {
        self.wipe
    }

    pub fn tries_left(&self) -> Option<u32> {
        tries_left(self.failures(), self.wipe)
    }

    /// The switch `TITLES` as set up.
    pub fn titles(&self) -> bool {
        self.titles
    }

    /// Whether the lock screen and a reminder may show titles: `TITLES` on and no failure since the last unlock.
    pub fn titles_shown(&self) -> bool {
        self.titles && self.fail == 0
    }

    /// Whether the lock screen takes the pattern; otherwise it is the combination lock.
    pub fn pattern_allowed(&self) -> bool {
        u32::from(self.fail) < P_DLOCK_PATTERN_TRIES
    }

    /// The long chord opened the PIN: the pattern's remaining tries are given up. Write `Writes` before
    /// the combination lock shows; empty when the pattern was already out.
    pub fn open_pin(&mut self) -> Writes {
        if !self.pattern_allowed() {
            return Writes::default();
        }
        self.fail = u8::try_from(P_DLOCK_PATTERN_TRIES).unwrap_or(u8::MAX);
        Writes {
            fail: Some(self.fail),
            until: None,
        }
    }

    /// The wait that holds at `now` (`None`: the clock is not set), with the write that anchors it when the stored time is
    /// missing or implausible. The wake path asks this to show the remaining time; `begin` asks it first.
    pub fn waiting(&mut self, now: Option<UnixSecs>) -> Option<(Wait, Writes)> {
        let full = dlock_wait(self.failures())?;
        let Some(now) = now else {
            let wait = Wait {
                remaining: full,
                restarted: true,
            };
            return Some((wait, Writes::default()));
        };
        let anchor = UnixSecs::new(now.get().saturating_add(secs(full)));
        match self.until {
            Some(until) if until.get() <= anchor.get() => {
                let left = u64::try_from(until.get().saturating_sub(now.get())).ok()?;
                (left > 0).then(|| {
                    (
                        Wait {
                            remaining: Millis::from_secs(left),
                            restarted: false,
                        },
                        Writes::default(),
                    )
                })
            }
            _ => {
                self.until = Some(anchor);
                let writes = Writes {
                    fail: None,
                    until: Some(anchor.to_stamp()),
                };
                Some((
                    Wait {
                        remaining: full,
                        restarted: true,
                    },
                    writes,
                ))
            }
        }
    }

    /// Step 1 of an entry: counts it (or reports the wait, or that a pattern is no longer taken). **Write `writes` before
    /// the entry is checked.**
    pub fn begin(&mut self, now: Option<UnixSecs>, entry: &Entry) -> Begin {
        if let Some((wait, writes)) = self.waiting(now) {
            return Begin::Wait { wait, writes };
        }
        if matches!(entry, Entry::Pattern(_)) && !self.pattern_allowed() {
            return Begin::PinRequired;
        }
        self.fail = self.fail.saturating_add(1);
        let writes = Writes {
            fail: Some(self.fail),
            until: None,
        };
        Begin::Try {
            pending: Pending(()),
            writes,
        }
    }

    /// Step 2, after the write: the slow PBKDF2 check, made here (the host's tests and the sim).
    pub fn verify(&self, armed: Armed, entry: &Entry) -> Checked {
        self.check(armed, entry.clone()).run()
    }

    /// Step 2 for a caller that checks off the `app` thread: the work to run there; `finish` takes its answer.
    pub fn check(&self, _armed: Armed, entry: Entry) -> Check {
        let hashed = (!self.sealed).then(|| match &entry {
            Entry::Pattern(_) => self.pat.clone(),
            Entry::Pin(_) => self.pin.clone(),
        });
        Check {
            hashed,
            entry,
            allowed: u32::from(self.fail) <= P_DLOCK_PATTERN_TRIES,
        }
    }

    /// Step 3: the outcome, with the writes that clear the counter or start a wait.
    pub fn finish(&mut self, checked: Checked, now: Option<UnixSecs>) -> Outcome {
        if checked.0 {
            let had_wait = self.until.take().is_some();
            self.fail = 0;
            let writes = Writes {
                fail: Some(0),
                until: had_wait.then_some(0),
            };
            return Outcome::Unlocked { writes };
        }
        let failures = self.failures();
        if self
            .wipe
            .threshold()
            .is_some_and(|t| failures >= u32::from(t))
        {
            return Outcome::Wipe;
        }
        let wait = dlock_wait(failures).map(|full| self.start_wait(full, now));
        let writes = Writes {
            fail: None,
            until: wait.map(|_| self.until.map_or(0, UnixSecs::to_stamp)),
        };
        Outcome::Failed {
            writes,
            failures,
            wait,
            tries_left: self.tries_left(),
        }
    }

    fn start_wait(&mut self, full: Millis, now: Option<UnixSecs>) -> Wait {
        self.until = now.map(|n| UnixSecs::new(n.get().saturating_add(secs(full))));
        Wait {
            remaining: full,
            restarted: now.is_none(),
        }
    }

    /// The values of the seven keys.
    pub fn to_raw(&self) -> Raw {
        Raw {
            pat: Some(self.pat.to_bytes()),
            pin: Some([&[self.pin_len][..], &self.pin.to_bytes()].concat()),
            n: Some(self.n),
            fail: Some(self.fail),
            until: Some(self.until.map_or(0, UnixSecs::to_stamp)),
            wipe: Some(self.wipe.stored()),
            titles: Some(u8::from(self.titles)),
        }
    }

    /// `Ok(None)`: no lock. A lock with a missing or malformed hash, length, threshold or switch is `Corrupt`; a missing
    /// counter, time, wipe or switch reads as zero (off).
    pub fn from_raw(raw: &Raw) -> Result<Option<LockRecord>, Corrupt> {
        if raw.pat.is_none() && raw.pin.is_none() && raw.n.is_none() {
            return Ok(None);
        }
        let (Some(pat), Some(pin), Some(n)) = (&raw.pat, &raw.pin, raw.n) else {
            return Err(Corrupt);
        };
        let n_ok = (P_DLOCK_N_RANGE.0..=P_DLOCK_N_RANGE.1).contains(&usize::from(n));
        let pin_len = *pin.first().ok_or(Corrupt)?;
        if !n_ok
            || usize::from(pin_len) != P_PIN_LEN
            || pin.len() != PIN_BYTES
            || pat.len() != PAT_BYTES
        {
            return Err(Corrupt);
        }
        let titles = match raw.titles.unwrap_or(0) {
            0 => false,
            1 => true,
            _ => return Err(Corrupt),
        };
        Ok(Some(LockRecord {
            pat: Hashed::from_bytes(pat).ok_or(Corrupt)?,
            pin: Hashed::from_bytes(&pin[1..]).ok_or(Corrupt)?,
            pin_len,
            n,
            fail: raw.fail.unwrap_or(0),
            until: raw.until.and_then(UnixSecs::from_stamp),
            wipe: Wipe::from_stored(raw.wipe.unwrap_or(0)).ok_or(Corrupt)?,
            titles,
            sealed: false,
        }))
    }
}

fn secs(d: Millis) -> i64 {
    i64::try_from(d.get() / 1000).unwrap_or(i64::MAX)
}

/// The record in the NVS is not a lock this firmware wrote. The caller decides: it must not open the device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Corrupt;

/// The seven `lock.*` values as the encrypted NVS holds them (`None`: the key is absent).
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Raw {
    pub pat: Option<Vec<u8>>,
    pub pin: Option<Vec<u8>>,
    pub n: Option<u8>,
    pub fail: Option<u8>,
    pub until: Option<u32>,
    pub wipe: Option<u8>,
    pub titles: Option<u8>,
}

impl fmt::Debug for Raw {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let present = [self.pat.is_some(), self.pin.is_some(), self.n.is_some()];
        write!(f, "Raw(present {present:?})")
    }
}

#[cfg(test)]
mod tests;
