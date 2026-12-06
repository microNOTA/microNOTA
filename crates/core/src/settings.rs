// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The settings a user makes on the page: the home networks and the time zone
//! and the device settings: the gesture timings, the idle time before sleep and the inverted theme.
//!
//! Every value is validated when it is made ([`Ssid::parse`], [`WifiPass::parse`],
//! [`ZoneName::parse`], [`NetworkInput::parse`]): a rejected input names its reason and no value
//! exists, so nothing is ever partly applied. Passwords live in a [`Secret`], whose
//! `Debug` and `Display` print `***`, so no log line or page can show one.

use std::fmt;

pub mod draw;
pub mod sending;
pub mod tree;

pub use draw::DrawMode;

use crate::auth::{PasswordHash, Tokens};
use crate::connect::{ConnSettings, Kind, Slot};
use crate::date::Clock;
use crate::nav::{RailMode, Shortcut};
use crate::organise::dayparts::Defaults;
use crate::outlet::settings::OutletForm;
use crate::params::{
    P_EVT_LEN, P_EVT_LEN_STEPS, P_FULL_REFRESH_EVERY, P_FULL_REFRESH_STEPS, P_HOLD, P_HOLD_STEPS,
    P_MORNING, P_MORNING_STEPS, P_NETWORKS_MAX, P_SLEEP_LIST, P_SLEEP_STEPS, P_SSID_MAX,
    P_TX_KEY_MAX, P_WIFI_PASS,
};
use crate::time::{Millis, UnixSecs};
use crate::transcribe::answer::Problem;
use crate::tz::TzRule;
use crate::tzdb;
use crate::update::keys::OwnerKey;
use crate::usage::Prices;
use crate::vocab::{VocabRefused, Vocabulary};
use crate::volume::VolumeLevel;

/// A value whose bytes can be overwritten before its memory is given back ([`Secret`]).
pub trait Wipe {
    /// Leaves an empty value and zeros everything the value had room for.
    fn wipe(&mut self);
}

impl Wipe for Vec<u8> {
    fn wipe(&mut self) {
        let room = self.capacity();
        self.fill(0);
        self.resize(room, 0);
        // Keeps the optimizer from dropping stores to memory that is freed right after.
        std::hint::black_box(&*self);
        self.clear();
    }
}

impl<T: Wipe> Wipe for Option<T> {
    fn wipe(&mut self) {
        if let Some(inner) = self.as_mut() {
            inner.wipe();
        }
        *self = None;
    }
}

impl Wipe for String {
    fn wipe(&mut self) {
        let mut bytes = std::mem::take(self).into_bytes();
        bytes.wipe();
    }
}

/// A value that must never be printed. `Debug` and `Display` show `***`; the value itself is
/// reached only through [`Secret::expose`]. The bytes are zeroed when it is dropped,
/// as far as safe code can: copies made through `expose` and `clone` are the
/// holder's to drop soon.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct Secret<T: Wipe>(T);

impl<T: Wipe> Secret<T> {
    pub const fn new(value: T) -> Secret<T> {
        Secret(value)
    }

    pub fn expose(&self) -> &T {
        &self.0
    }
}

impl<T: Wipe> Drop for Secret<T> {
    fn drop(&mut self) {
        self.0.wipe();
    }
}

impl<T: Wipe> fmt::Debug for Secret<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("***")
    }
}

impl<T: Wipe> fmt::Display for Secret<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("***")
    }
}

/// What the transcription API key row shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyState {
    NotSet,
    Set,
    Rejected,
    NoCredit,
}

impl KeyState {
    /// From what the storage holds: no key is `NOT SET` whatever problem is
    /// pending; else the pending service problem, else `SET`.
    pub const fn of(key_set: bool, problem: Option<Problem>) -> KeyState {
        match (key_set, problem) {
            (false, _) => KeyState::NotSet,
            (true, Some(Problem::KeyRejected)) => KeyState::Rejected,
            (true, Some(Problem::NoCredit)) => KeyState::NoCredit,
            (true, None) => KeyState::Set,
        }
    }
}

/// Checks an API key as entered on the page: 1 to `P_TX_KEY_MAX` printable ASCII
/// characters, no space. Nothing is trimmed. The rejection never contains the text.
pub fn validate_key(text: &str) -> Result<Secret<String>, Invalid> {
    if text.is_empty() {
        return Err(Invalid::KeyEmpty);
    }
    if !text.chars().all(|c| c.is_ascii_graphic()) {
        return Err(Invalid::KeyCharacters);
    }
    if text.len() > P_TX_KEY_MAX {
        return Err(Invalid::KeyLength { chars: text.len() });
    }
    Ok(Secret::new(text.to_string()))
}

/// Why a setting was rejected. The texts are for the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Invalid {
    SsidEmpty,
    SsidTooLong {
        bytes: usize,
    },
    SsidControlCharacter,
    PassCharacters,
    PassLength {
        chars: usize,
    },
    /// A new name when `P_NETWORKS_MAX` networks are saved.
    NetworksFull,
    UnknownZone,
    /// Setup without a zone in the form and none saved.
    ZoneMissing,
    KeyEmpty,
    KeyLength {
        chars: usize,
    },
    KeyCharacters,
    /// A task or event edit of the page: the title is empty.
    TitleEmpty,
    /// A text of an edit with `chars` characters; `max` is the most allowed.
    TextLong {
        chars: usize,
        max: usize,
    },
    DateInvalid,
    TimeInvalid,
    /// A time of day with no date.
    TimeWithoutDate,
    PriorityRange,
    UnknownProject,
    UnknownTag,
    /// The event ends before it starts, or has an end and no start.
    EndInvalid,
    /// A vocabulary edit of the page.
    Vocab(VocabRefused),
}

impl fmt::Display for Invalid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Invalid::SsidEmpty => write!(f, "the network name is empty"),
            Invalid::SsidTooLong { bytes } => write!(
                f,
                "the network name is {bytes} bytes long; at most {P_SSID_MAX} are allowed"
            ),
            Invalid::SsidControlCharacter => {
                write!(f, "the network name contains a control character")
            }
            Invalid::PassCharacters => write!(
                f,
                "the password may contain only letters, digits, spaces and ASCII punctuation"
            ),
            Invalid::PassLength { chars } => write!(
                f,
                "the password has {chars} characters; it must be empty (open network) or {} to {}",
                P_WIFI_PASS.0, P_WIFI_PASS.1
            ),
            Invalid::NetworksFull => write!(
                f,
                "{P_NETWORKS_MAX} networks are saved already; remove one first"
            ),
            Invalid::UnknownZone => write!(f, "unknown time zone"),
            Invalid::ZoneMissing => write!(f, "no time zone is chosen"),
            Invalid::Vocab(why) => write!(f, "{why}"),
            Invalid::KeyEmpty => write!(f, "the key is empty"),
            Invalid::KeyLength { chars } => write!(
                f,
                "the key has {chars} characters; at most {P_TX_KEY_MAX} are allowed"
            ),
            Invalid::KeyCharacters => write!(
                f,
                "the key may contain only printable ASCII characters, no spaces"
            ),
            Invalid::TitleEmpty => write!(f, "the title is empty"),
            Invalid::TextLong { chars, max } => {
                write!(
                    f,
                    "the text has {chars} characters; at most {max} are allowed"
                )
            }
            Invalid::DateInvalid => write!(f, "that date does not exist"),
            Invalid::TimeInvalid => write!(f, "that time of day does not exist"),
            Invalid::TimeWithoutDate => write!(f, "a time of day needs a date"),
            Invalid::PriorityRange => write!(f, "the priority is 0 to 5"),
            Invalid::UnknownProject => write!(f, "that project does not exist"),
            Invalid::UnknownTag => write!(f, "that tag does not exist"),
            Invalid::EndInvalid => write!(f, "the end must be after the start"),
        }
    }
}

impl std::error::Error for Invalid {}

/// A home network name: 1 to `P_SSID_MAX` bytes, no control characters. `Debug` hides the name
/// (the `trace` build prints events and effects; a network name is not for a log).
#[derive(Clone, PartialEq, Eq)]
pub struct Ssid(String);

impl fmt::Debug for Ssid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Ssid(<{} bytes>)", self.0.len())
    }
}

impl Ssid {
    pub fn parse(name: &str) -> Result<Ssid, Invalid> {
        if name.is_empty() {
            return Err(Invalid::SsidEmpty);
        }
        if name.len() > P_SSID_MAX {
            return Err(Invalid::SsidTooLong { bytes: name.len() });
        }
        if name.chars().any(char::is_control) {
            return Err(Invalid::SsidControlCharacter);
        }
        Ok(Ssid(name.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Ssid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A home network password: empty (an open network) or `P_WIFI_PASS` printable ASCII characters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WifiPass(Secret<String>);

impl WifiPass {
    /// The password of an open network.
    pub const OPEN: WifiPass = WifiPass(Secret::new(String::new()));

    pub fn parse(pass: &str) -> Result<WifiPass, Invalid> {
        if !pass.bytes().all(|b| (0x20..=0x7e).contains(&b)) {
            return Err(Invalid::PassCharacters);
        }
        let chars = pass.len();
        if chars != 0 && !(P_WIFI_PASS.0..=P_WIFI_PASS.1).contains(&chars) {
            return Err(Invalid::PassLength { chars });
        }
        Ok(WifiPass(Secret::new(pass.to_string())))
    }

    pub fn is_open(&self) -> bool {
        self.0.expose().is_empty()
    }

    pub fn expose(&self) -> &str {
        self.0.expose()
    }
}

/// A saved home network.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Network {
    pub ssid: Ssid,
    pub pass: WifiPass,
}

/// The saved home networks, at most `P_NETWORKS_MAX`, in the order they were added; no name
/// twice. An empty list means the device is not set up.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Networks(Vec<Network>);

impl Networks {
    pub fn new() -> Networks {
        Networks(Vec::new())
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn iter(&self) -> std::slice::Iter<'_, Network> {
        self.0.iter()
    }

    /// Names are compared exactly.
    pub fn get(&self, ssid: &Ssid) -> Option<&Network> {
        self.0.iter().find(|n| &n.ssid == ssid)
    }

    /// Saves `input` ([`NetworkInput::resolve`] against the entry of the same name): a known
    /// name keeps its place and gets the new password, a new name goes last. A new name with
    /// `P_NETWORKS_MAX` saved is refused and nothing changes.
    pub fn save(&mut self, input: NetworkInput) -> Result<(), Invalid> {
        let at = self.0.iter().position(|n| &n.ssid == input.ssid());
        match at {
            Some(i) => self.0[i] = input.resolve(self.0.get(i)),
            None if self.0.len() >= P_NETWORKS_MAX => return Err(Invalid::NetworksFull),
            None => self.0.push(input.resolve(None)),
        }
        Ok(())
    }

    /// Whether `ssid` was saved.
    pub fn remove(&mut self, ssid: &Ssid) -> bool {
        let before = self.0.len();
        self.0.retain(|n| &n.ssid != ssid);
        self.0.len() != before
    }
}

/// One access point of a scan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Seen<'a> {
    pub ssid: &'a str,
    pub bssid: [u8; 6],
    pub channel: u8,
    pub rssi: i8,
}

/// A saved network that a scan found, at its access point with the strongest signal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sighting {
    /// Position in [`Networks::iter`].
    pub network: usize,
    pub bssid: [u8; 6],
    pub channel: u8,
    pub rssi: i8,
}

impl Networks {
    /// The saved networks among the scan results, strongest signal first; equal signals keep the
    /// saved order. A saved network the scan did not find is not in the list (a hidden network
    /// cannot be used).
    pub fn sightings(&self, scan: &[Seen<'_>]) -> Vec<Sighting> {
        let mut list: Vec<Sighting> = self
            .0
            .iter()
            .enumerate()
            .filter_map(|(network, saved)| {
                scan.iter()
                    .filter(|ap| ap.ssid == saved.ssid.as_str())
                    .max_by_key(|ap| ap.rssi)
                    .map(|ap| Sighting {
                        network,
                        bssid: ap.bssid,
                        channel: ap.channel,
                        rssi: ap.rssi,
                    })
            })
            .collect();
        crate::sorted::by_key(&mut list, |s| std::cmp::Reverse(s.rssi));
        list
    }

    /// The saved network at `index` of [`Networks::iter`].
    pub fn at(&self, index: usize) -> Option<&Network> {
        self.0.get(index)
    }
}

impl<'a> IntoIterator for &'a Networks {
    type Item = &'a Network;
    type IntoIter = std::slice::Iter<'a, Network>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

/// A home network as entered on the page: the password field may be left empty.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetworkInput {
    ssid: Ssid,
    pass: WifiPass,
}

impl NetworkInput {
    /// Both fields are validated before anything exists: one bad field rejects the whole input.
    pub fn parse(ssid: &str, pass: &str) -> Result<NetworkInput, Invalid> {
        let ssid = Ssid::parse(ssid)?;
        let pass = WifiPass::parse(pass)?;
        Ok(NetworkInput { ssid, pass })
    }

    pub fn ssid(&self) -> &Ssid {
        &self.ssid
    }

    /// The network to save. An empty password field for the name already saved keeps the saved
    /// password; for another name it means an open network.
    pub fn resolve(self, stored: Option<&Network>) -> Network {
        let pass = match stored {
            Some(old) if self.pass.is_open() && old.ssid == self.ssid => old.pass.clone(),
            _ => self.pass,
        };
        Network {
            ssid: self.ssid,
            pass,
        }
    }
}

/// A time zone of the [`tzdb`] table, kept by its canonical name (an alias is resolved).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ZoneName(&'static str);

impl ZoneName {
    pub fn parse(name: &str) -> Result<ZoneName, Invalid> {
        tzdb::canonical(name)
            .map(ZoneName)
            .ok_or(Invalid::UnknownZone)
    }

    pub fn as_str(self) -> &'static str {
        self.0
    }

    /// The POSIX rule text, for the C library's `TZ`.
    pub fn rule_text(self) -> &'static str {
        tzdb::rule_text(self.0).unwrap_or("UTC0")
    }

    pub fn rule(self) -> TzRule {
        // Every name of the table parses (tests/tzdb_table.rs); UTC is the spec's fallback.
        tzdb::lookup(self.0).unwrap_or(crate::tz::UTC)
    }
}

impl fmt::Display for ZoneName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

/// A validated change from the page, applied by the application and written by the executor
/// (`Effect::PersistSettings`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingsChange {
    /// Resolved against the saved networks when it is written ([`Networks::save`]).
    SaveNetwork(NetworkInput),
    /// Removing a name that is not saved changes nothing.
    RemoveNetwork(Ssid),
    SetZone(ZoneName),
    /// The playback volume, stored as its index.
    Volume(VolumeLevel),
    /// `P_HOLD`, one of `P_HOLD_STEPS`.
    Hold(Millis),
    /// `P_SLEEP_LIST`, one of `P_SLEEP_STEPS`.
    Sleep(Millis),
    /// The inverted theme.
    Invert(bool),
    /// The `RAIL` setting.
    Rail(RailMode),
    /// The Home shortcut of A short.
    ShortcutA(Shortcut),
    /// The Home shortcut of B short.
    ShortcutB(Shortcut),
    /// The tutorial was seen.
    TutorialSeen(bool),
    /// Partial updates between full refreshes, one of `P_FULL_REFRESH_STEPS`.
    Refresh(u8),
    /// `TRANSCRIBE`.
    Transcribe(bool),
    /// The API key from the page, already validated ([`validate_key`]); saving it clears a
    /// pending service problem. `Debug` shows `***`.
    SetApiKey(Secret<String>),
    RemoveApiKey,
    /// The pending service problem: set when the service refuses the key or the credit, cleared
    /// by the page's retry.
    TxProblem(Option<Problem>),
    /// `ORGANISE`: on by default.
    Organise(bool),
    /// The `ADVANCED` toggle: off by default and after a reset.
    Advanced(bool),
    /// `EVENT LENGTH`, one of `P_EVT_LEN_STEPS`.
    EventLen(Millis),
    /// `MORNING`, one of `P_MORNING_STEPS`.
    Morning(Clock),
    /// The id of the `zone.reread` the page may still undo (`zre`); `None`
    /// removes it, at the next zone change and after the undo.
    ZoneReread(Option<u32>),
    /// `REMINDERS`: off, or on since the moment it was turned on.
    Reminders(Reminders),
    /// `BAT SAVER`: on by default.
    BatterySaver(bool),
    /// `DRAW MODE`: `NORMAL` by default and after a reset.
    Draw(DrawMode),
    /// A save of the page's Outlet group; the URL passed `OutletUrl::parse`.
    Outlet(OutletForm),
    /// The outlet token from the page, already checked (`outlet::settings::validate_token`) and write-only.
    /// `Debug` shows `***`.
    SetOutletToken(Secret<String>),
    RemoveOutletToken,
    /// The page password, already hashed; `Debug` shows `<hidden>`.
    SetPassword(PasswordHash),
    /// Removes the password and, with it, every API token (`pwh` and `apitok`).
    RemovePassword,
    /// The API tokens as they are after a make or a revoke, their *used* times included; an empty
    /// set removes the key.
    ApiTokens(Tokens),
    /// A save of the page's Prices group, or its reset to the reference: the
    /// three prices as they are after the save, each already checked by `usage::parse_price`.
    Prices(Prices),
    /// The vocabulary list as it is after an edit or an import (`vocab`); an
    /// empty list removes the key. `Debug` shows the count only.
    Vocab(Vocabulary),
    /// The first setup is done (`setup.done`): written once by the page when the
    /// password and the zone are set, cleared only by the factory reset.
    SetupDone,
    /// The owner's own signing key on an open device (`key.owner`): the 776 key fields, already read by `OwnerKey::parse`.
    SetOwnerKey(OwnerKey),
    /// Removes `key.owner`.
    RemoveOwnerKey,
    /// A connection row's settings as they are after a save of the page's Connections group, or `None` for Disconnect:
    /// the row's blob goes and, with it, the row's own secret. `Debug` shows the kind only.
    Connection {
        slot: Slot,
        settings: Option<Box<ConnSettings>>,
    },
    /// A CalDAV connection made from the page: the row's settings and its app password, which is stored
    /// first (a cut leaves a secret with no row, never a row with no secret). `Debug` shows the kind only and `***`.
    ConnectCalDav {
        slot: Slot,
        settings: Box<ConnSettings>,
        password: Secret<String>,
    },
    /// A Google or Microsoft connection made by a sign-in: the row that owns the sign-in with its refresh token,
    /// stored first, and the Tasks row on the same account when one sign-in serves both. `Debug` shows the kind only and `***`.
    ConnectOAuth {
        slot: Slot,
        settings: Box<ConnSettings>,
        refresh: Secret<String>,
        tasks: Option<Box<ConnSettings>>,
    },
    /// A renewed refresh token, written once at the end of the phase that got it; the Tasks row on the
    /// Calendar row's account writes the Calendar row's key. `Debug` shows `***`.
    ConnSecret {
        slot: Slot,
        secret: Secret<String>,
    },
    /// The page's save of a provider's client app, already checked by `ClientIds::apply`: an empty `id`
    /// removes the id, the tenant and the stored secret; `secret` (Google's, write-only) is stored when given and left as it is
    /// when `None`. `Debug` shows `***` for the secret.
    ClientApp {
        kind: Kind,
        id: String,
        tenant: String,
        secret: Option<Secret<String>>,
    },
}

/// A device setting as the settings storage keeps it: the number, not the index
/// into the step list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoredUi {
    /// `hold`, milliseconds.
    Hold(u16),
    /// `slp`, seconds.
    Sleep(u8),
    /// `inv`, 0 or 1.
    Invert(u8),
    /// `rail`, [`RailMode::code`].
    Rail(u8),
    /// `sha`, [`Shortcut::code`].
    ShortcutA(u8),
    /// `shb`, [`Shortcut::code`].
    ShortcutB(u8),
    /// `tut`, 0 or 1.
    Tutorial(u8),
    /// `rfr`, partial updates between full refreshes.
    Refresh(u8),
    /// `adv`, 0 or 1.
    Advanced(u8),
    /// `evlen`, the index into `P_EVT_LEN_STEPS`.
    EventLen(u8),
    /// `morn`, the index into `P_MORNING_STEPS`.
    Morning(u8),
    /// `rem`, seconds: `0` off, `n` on since UNIX second `n`; absent is on.
    Reminders(u32),
    /// `bsav`, 0 or 1; absent is on.
    BatterySaver(u8),
    /// `draw`, [`DrawMode::code`]; absent is `NORMAL`.
    Draw(u8),
}

impl SettingsChange {
    /// What a store writes for a device setting. `None` for any other change and for a value
    /// outside its step list, which would read back as the default.
    pub fn stored_ui(&self) -> Option<StoredUi> {
        match self {
            SettingsChange::Hold(v) if P_HOLD_STEPS.contains(v) => {
                u16::try_from(v.get()).ok().map(StoredUi::Hold)
            }
            SettingsChange::Sleep(v) if P_SLEEP_STEPS.contains(v) => {
                u8::try_from(v.get() / 1000).ok().map(StoredUi::Sleep)
            }
            SettingsChange::Invert(on) => Some(StoredUi::Invert(u8::from(*on))),
            SettingsChange::Rail(mode) => Some(StoredUi::Rail(mode.code())),
            SettingsChange::ShortcutA(s) => Some(StoredUi::ShortcutA(s.code())),
            SettingsChange::ShortcutB(s) => Some(StoredUi::ShortcutB(s.code())),
            SettingsChange::TutorialSeen(seen) => Some(StoredUi::Tutorial(u8::from(*seen))),
            SettingsChange::Refresh(v) if P_FULL_REFRESH_STEPS.contains(v) => {
                Some(StoredUi::Refresh(*v))
            }
            SettingsChange::Advanced(on) => Some(StoredUi::Advanced(u8::from(*on))),
            SettingsChange::EventLen(v) => index_of(&P_EVT_LEN_STEPS, v).map(StoredUi::EventLen),
            SettingsChange::Morning(v) => index_of(&P_MORNING_STEPS, v).map(StoredUi::Morning),
            SettingsChange::Reminders(v) => v.stored().map(StoredUi::Reminders),
            SettingsChange::BatterySaver(on) => Some(StoredUi::BatterySaver(u8::from(*on))),
            SettingsChange::Draw(mode) => Some(StoredUi::Draw(mode.code())),
            _ => None,
        }
    }

    /// A device setting (one the [`UiSettings`] hold).
    pub const fn is_ui(&self) -> bool {
        matches!(
            self,
            SettingsChange::Hold(_)
                | SettingsChange::Sleep(_)
                | SettingsChange::Invert(_)
                | SettingsChange::Rail(_)
                | SettingsChange::ShortcutA(_)
                | SettingsChange::ShortcutB(_)
                | SettingsChange::TutorialSeen(_)
                | SettingsChange::Refresh(_)
                | SettingsChange::Advanced(_)
                | SettingsChange::EventLen(_)
                | SettingsChange::Morning(_)
                | SettingsChange::Reminders(_)
                | SettingsChange::BatterySaver(_)
                | SettingsChange::Draw(_)
        )
    }
}

/// The device settings rows that step through a list; the volume has its own
/// type ([`VolumeLevel::next`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiRow {
    Hold,
    Sleep,
    Invert,
    Rail,
    ShortcutA,
    ShortcutB,
    Refresh,
    Advanced,
    EventLen,
    Morning,
    BatterySaver,
    Draw,
}

/// The stored numbers of the device settings, as the storage read them; `None` for
/// a key never written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StoredUiValues {
    pub hold: Option<u16>,
    pub sleep: Option<u8>,
    pub invert: Option<u8>,
    pub rail: Option<u8>,
    pub shortcut_a: Option<u8>,
    pub shortcut_b: Option<u8>,
    pub tutorial: Option<u8>,
    pub refresh: Option<u8>,
    pub advanced: Option<u8>,
    pub event_len: Option<u8>,
    pub morning: Option<u8>,
    pub reminders: Option<u32>,
    pub battery_saver: Option<u8>,
    pub draw: Option<u8>,
}

/// The device settings, with the values the
/// screens and the classifier run with. The defaults are the reference values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UiSettings {
    pub hold: Millis,
    pub sleep: Millis,
    pub invert: bool,
    pub rail: RailMode,
    /// The Home shortcuts of A short and B short.
    pub shortcuts: [Shortcut; 2],
    pub tutorial_seen: bool,
    /// Partial updates between full refreshes.
    pub refresh: u8,
    /// `ADVANCED`: shows the `ADVANCED ›` sub-menu.
    pub advanced: bool,
    /// `EVENT LENGTH`: what an event with a start and no end lasts.
    pub event_len: Millis,
    /// `MORNING`: "morning", a day without a time, the weekend's cut-off.
    pub morning: Clock,
    /// `REMINDERS`.
    pub reminders: Reminders,
    /// `BAT SAVER`: no sync session and no clock sync start by themselves at
    /// or below `P_BAT_SAVER`.
    pub battery_saver: bool,
    /// `DRAW MODE`: how a partial refresh drives the panel.
    pub draw: DrawMode,
}

impl Default for UiSettings {
    fn default() -> Self {
        UiSettings::DEFAULT
    }
}

/// `REMINDERS` (the `rem` key): off, or on since a moment. Reminders
/// that fell due before that moment, while it was off, are neither alerted nor missed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reminders {
    /// The key is absent: on since ever (the default).
    Always,
    Off,
    /// Turned on at this instant.
    Since(UnixSecs),
}

impl Reminders {
    pub const fn is_off(self) -> bool {
        matches!(self, Reminders::Off)
    }

    /// Whether a reminder due at `at` is the device's to alert or to count as missed.
    pub fn covers(self, at: UnixSecs) -> bool {
        match self {
            Reminders::Always => true,
            Reminders::Off => false,
            Reminders::Since(since) => at >= since,
        }
    }

    /// The row's press: on becomes off, off becomes on since `now`. A clock that is not set
    /// gives `1`, so no reminder is hidden: nothing is alerted without a clock anyway.
    pub fn toggled(self, now: Option<UnixSecs>) -> Reminders {
        if self.is_off() {
            let since = now.map_or(1, |n| n.get().clamp(1, i64::from(u32::MAX)));
            Reminders::Since(UnixSecs::new(since))
        } else {
            Reminders::Off
        }
    }

    /// What `rem` holds; `None` for the default, which is the absent key and is never written.
    fn stored(self) -> Option<u32> {
        match self {
            Reminders::Always => None,
            Reminders::Off => Some(0),
            Reminders::Since(at) => u32::try_from(at.get()).ok().filter(|&n| n > 0),
        }
    }

    fn from_stored(stored: Option<u32>) -> Reminders {
        match stored {
            None => Reminders::Always,
            Some(0) => Reminders::Off,
            Some(n) => Reminders::Since(UnixSecs::new(i64::from(n))),
        }
    }
}

fn from_list(steps: &[Millis], stored: Option<u64>, default: Millis) -> Millis {
    stored
        .map(Millis::new)
        .filter(|value| steps.contains(value))
        .unwrap_or(default)
}

/// The step after `current`, wrapping; a value outside the list restarts at the first step.
fn next_step<T: Copy + PartialEq>(steps: &[T], current: T) -> T {
    let next = steps
        .iter()
        .position(|&step| step == current)
        .map_or(0, |i| (i + 1) % steps.len());
    steps[next]
}

/// The stored index of `value` in its step list; `None` for a value outside it.
fn index_of<T: PartialEq>(steps: &[T], value: &T) -> Option<u8> {
    steps
        .iter()
        .position(|step| step == value)
        .and_then(|i| u8::try_from(i).ok())
}

/// The step a stored index names; absent or outside the list reads as the default.
fn at_index<T: Copy>(steps: &[T], stored: Option<u8>, default: T) -> T {
    stored
        .and_then(|i| steps.get(usize::from(i)).copied())
        .unwrap_or(default)
}

impl UiSettings {
    pub const DEFAULT: UiSettings = UiSettings {
        hold: P_HOLD,
        sleep: P_SLEEP_LIST,
        invert: false,
        rail: RailMode::Auto,
        shortcuts: Shortcut::DEFAULTS,
        tutorial_seen: false,
        refresh: P_FULL_REFRESH_EVERY,
        advanced: false,
        event_len: P_EVT_LEN,
        morning: P_MORNING,
        reminders: Reminders::Always,
        battery_saver: true,
        draw: DrawMode::Normal,
    };

    /// The settings the stored numbers stand for (`hold` in ms, `slp` in seconds,
    /// `inv`, `tut` and `adv` 0 or 1, `rail`, `sha`, `shb` their codes, `rfr` a count). A value that is absent, outside
    /// its step list or not a known code reads as the default, so a
    /// step list can change without a migration.
    pub fn from_stored(stored: StoredUiValues) -> UiSettings {
        let shortcut = |code: Option<u8>, default: Shortcut| {
            code.and_then(Shortcut::from_code).unwrap_or(default)
        };
        UiSettings {
            hold: from_list(P_HOLD_STEPS, stored.hold.map(u64::from), P_HOLD),
            sleep: from_list(
                P_SLEEP_STEPS,
                stored.sleep.map(|s| u64::from(s) * 1000),
                P_SLEEP_LIST,
            ),
            invert: stored.invert == Some(1),
            rail: stored
                .rail
                .and_then(RailMode::from_code)
                .unwrap_or_default(),
            shortcuts: [
                shortcut(stored.shortcut_a, Shortcut::DEFAULTS[0]),
                shortcut(stored.shortcut_b, Shortcut::DEFAULTS[1]),
            ],
            tutorial_seen: stored.tutorial == Some(1),
            refresh: stored
                .refresh
                .filter(|v| P_FULL_REFRESH_STEPS.contains(v))
                .unwrap_or(P_FULL_REFRESH_EVERY),
            advanced: stored.advanced == Some(1),
            event_len: at_index(&P_EVT_LEN_STEPS, stored.event_len, P_EVT_LEN),
            morning: at_index(&P_MORNING_STEPS, stored.morning, P_MORNING),
            reminders: Reminders::from_stored(stored.reminders),
            battery_saver: stored.battery_saver != Some(0),
            draw: stored
                .draw
                .and_then(DrawMode::from_code)
                .unwrap_or_default(),
        }
    }

    /// The two values the organiser's check reads when a round runs (the memos
    /// checked after a change, never an item already stored).
    pub fn defaults(&self) -> Defaults {
        Defaults {
            event_len: self.event_len,
            morning: self.morning,
        }
    }

    /// The change that a press on the row makes: the next value of its list, wrapping; the
    /// toggle flips (the app applies it at once and persists it once settled).
    pub fn step(&self, row: UiRow) -> SettingsChange {
        match row {
            UiRow::Hold => SettingsChange::Hold(next_step(P_HOLD_STEPS, self.hold)),
            UiRow::Sleep => SettingsChange::Sleep(next_step(P_SLEEP_STEPS, self.sleep)),
            UiRow::Invert => SettingsChange::Invert(!self.invert),
            UiRow::Rail => SettingsChange::Rail(self.rail.next()),
            UiRow::ShortcutA => SettingsChange::ShortcutA(self.shortcuts[0].next()),
            UiRow::ShortcutB => SettingsChange::ShortcutB(self.shortcuts[1].next()),
            UiRow::Refresh => {
                SettingsChange::Refresh(next_step(P_FULL_REFRESH_STEPS, self.refresh))
            }
            UiRow::Advanced => SettingsChange::Advanced(!self.advanced),
            UiRow::EventLen => {
                SettingsChange::EventLen(next_step(&P_EVT_LEN_STEPS, self.event_len))
            }
            UiRow::Morning => SettingsChange::Morning(next_step(&P_MORNING_STEPS, self.morning)),
            UiRow::BatterySaver => SettingsChange::BatterySaver(!self.battery_saver),
            UiRow::Draw => SettingsChange::Draw(self.draw.next()),
        }
    }

    /// The settings after `change`; a change of something else is no change.
    pub fn with(&self, change: &SettingsChange) -> UiSettings {
        let mut next = *self;
        match change {
            SettingsChange::Hold(value) => next.hold = *value,
            SettingsChange::Sleep(value) => next.sleep = *value,
            SettingsChange::Invert(value) => next.invert = *value,
            SettingsChange::Rail(value) => next.rail = *value,
            SettingsChange::ShortcutA(value) => next.shortcuts[0] = *value,
            SettingsChange::ShortcutB(value) => next.shortcuts[1] = *value,
            SettingsChange::TutorialSeen(value) => next.tutorial_seen = *value,
            SettingsChange::Refresh(value) => next.refresh = *value,
            SettingsChange::Advanced(value) => next.advanced = *value,
            SettingsChange::EventLen(value) => next.event_len = *value,
            SettingsChange::Morning(value) => next.morning = *value,
            SettingsChange::Reminders(value) => next.reminders = *value,
            SettingsChange::BatterySaver(value) => next.battery_saver = *value,
            SettingsChange::Draw(value) => next.draw = *value,
            _ => {}
        }
        next
    }

    /// The changes that take `self` to `target`, one per setting that differs.
    pub fn changes_to(&self, target: &UiSettings) -> Vec<SettingsChange> {
        let mut changes = Vec::new();
        if self.hold != target.hold {
            changes.push(SettingsChange::Hold(target.hold));
        }
        if self.sleep != target.sleep {
            changes.push(SettingsChange::Sleep(target.sleep));
        }
        if self.invert != target.invert {
            changes.push(SettingsChange::Invert(target.invert));
        }
        if self.rail != target.rail {
            changes.push(SettingsChange::Rail(target.rail));
        }
        if self.shortcuts[0] != target.shortcuts[0] {
            changes.push(SettingsChange::ShortcutA(target.shortcuts[0]));
        }
        if self.shortcuts[1] != target.shortcuts[1] {
            changes.push(SettingsChange::ShortcutB(target.shortcuts[1]));
        }
        if self.tutorial_seen != target.tutorial_seen {
            changes.push(SettingsChange::TutorialSeen(target.tutorial_seen));
        }
        if self.refresh != target.refresh {
            changes.push(SettingsChange::Refresh(target.refresh));
        }
        if self.advanced != target.advanced {
            changes.push(SettingsChange::Advanced(target.advanced));
        }
        if self.event_len != target.event_len {
            changes.push(SettingsChange::EventLen(target.event_len));
        }
        if self.morning != target.morning {
            changes.push(SettingsChange::Morning(target.morning));
        }
        if self.reminders != target.reminders {
            changes.push(SettingsChange::Reminders(target.reminders));
        }
        if self.battery_saver != target.battery_saver {
            changes.push(SettingsChange::BatterySaver(target.battery_saver));
        }
        if self.draw != target.draw {
            changes.push(SettingsChange::Draw(target.draw));
        }
        changes
    }
}

/// The `wifi` NVS blob: `[2, count, (ssid_len, ssid…, pass_len, pass…) × count]`.
pub mod blob {
    use super::{Network, Networks, Secret, Ssid, WifiPass};
    use crate::params::{P_NETWORKS_MAX, P_SSID_MAX, P_WIFI_PASS};

    pub const VERSION: u8 = 2;
    /// The longest blob: version, count, and per network two lengths, the longest name and password.
    pub const MAX_LEN: usize = 2 + P_NETWORKS_MAX * (2 + P_SSID_MAX + P_WIFI_PASS.1);

    /// Why a stored blob was not accepted; the device then counts as not set up.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Damage {
        Empty,
        Version(u8),
        /// The lengths do not match the size of the blob.
        Length,
        /// A field fails the validation of the page, a name is there twice, or there are more
        /// than `P_NETWORKS_MAX` networks.
        Content,
    }

    /// The blob holds the passwords, so it is a [`Secret`] too.
    pub fn encode(networks: &Networks) -> Secret<Vec<u8>> {
        let mut out = Vec::with_capacity(MAX_LEN);
        out.push(VERSION);
        out.push(networks.len() as u8);
        for network in networks {
            let ssid = network.ssid.as_str().as_bytes();
            let pass = network.pass.expose().as_bytes();
            out.push(ssid.len() as u8);
            out.extend_from_slice(ssid);
            out.push(pass.len() as u8);
            out.extend_from_slice(pass);
        }
        Secret::new(out)
    }

    pub fn decode(bytes: &[u8]) -> Result<Networks, Damage> {
        let (&version, rest) = bytes.split_first().ok_or(Damage::Empty)?;
        if version != VERSION {
            return Err(Damage::Version(version));
        }
        let (&count, mut rest) = rest.split_first().ok_or(Damage::Length)?;
        if usize::from(count) > P_NETWORKS_MAX {
            return Err(Damage::Content);
        }
        let mut networks = Networks::new();
        for _ in 0..count {
            let (ssid, after) = field(rest)?;
            let (pass, after) = field(after)?;
            rest = after;
            let network = Network {
                ssid: Ssid::parse(text(ssid)?).map_err(|_| Damage::Content)?,
                pass: WifiPass::parse(text(pass)?).map_err(|_| Damage::Content)?,
            };
            if networks.get(&network.ssid).is_some() {
                return Err(Damage::Content);
            }
            networks.0.push(network);
        }
        if !rest.is_empty() {
            return Err(Damage::Length);
        }
        Ok(networks)
    }

    fn text(bytes: &[u8]) -> Result<&str, Damage> {
        std::str::from_utf8(bytes).map_err(|_| Damage::Content)
    }

    fn field(bytes: &[u8]) -> Result<(&[u8], &[u8]), Damage> {
        let (&len, rest) = bytes.split_first().ok_or(Damage::Length)?;
        let len = usize::from(len);
        if rest.len() < len {
            return Err(Damage::Length);
        }
        Ok(rest.split_at(len))
    }
}

#[cfg(test)]
mod tests {
    use super::blob::{self, Damage};
    use super::*;

    const PASS: &str = "correct horse battery";

    fn network(ssid: &str, pass: &str) -> Network {
        NetworkInput::parse(ssid, pass).unwrap().resolve(None)
    }

    fn seen<'a>(ssid: &'a str, bssid: u8, channel: u8, rssi: i8) -> Seen<'a> {
        Seen {
            ssid,
            bssid: [0, 0, 0, 0, 0, bssid],
            channel,
            rssi,
        }
    }

    fn saved(names: &[&str]) -> Networks {
        let mut list = Networks::new();
        for name in names {
            list.save(NetworkInput::parse(name, PASS).unwrap()).unwrap();
        }
        list
    }

    #[test]
    fn sightings_are_strongest_first_and_only_the_found_ones() {
        let list = saved(&["home", "phone", "office", "hidden"]);
        let scan = [
            seen("neighbour", 1, 1, -30),
            seen("office", 2, 11, -70),
            seen("home", 3, 6, -60),
            seen("phone", 4, 1, -45),
        ];
        let found = list.sightings(&scan);
        let order: Vec<usize> = found.iter().map(|s| s.network).collect();
        assert_eq!(order, [1, 0, 2], "phone, home, office; hidden is absent");
        assert_eq!(found[0].channel, 1);
        assert_eq!(found[1].bssid, [0, 0, 0, 0, 0, 3]);
    }

    #[test]
    fn a_name_on_several_access_points_uses_the_strongest() {
        let list = saved(&["home"]);
        let scan = [
            seen("home", 1, 1, -80),
            seen("home", 2, 6, -50),
            seen("home", 3, 11, -65),
        ];
        let found = list.sightings(&scan);
        assert_eq!(found.len(), 1);
        assert_eq!(
            (found[0].bssid[5], found[0].channel, found[0].rssi),
            (2, 6, -50)
        );
    }

    #[test]
    fn equal_signals_keep_the_saved_order_and_names_match_exactly() {
        let list = saved(&["b", "a", "Home"]);
        let scan = [
            seen("a", 1, 1, -50),
            seen("b", 2, 1, -50),
            seen("home", 3, 1, -10),
        ];
        let order: Vec<usize> = list.sightings(&scan).iter().map(|s| s.network).collect();
        assert_eq!(order, [0, 1], "b before a as saved; `home` is not `Home`");
        assert!(list.sightings(&[]).is_empty());
        assert_eq!(list.at(1).map(|n| n.ssid.as_str()), Some("a"));
    }

    #[test]
    fn ssid_limits() {
        assert_eq!(Ssid::parse(""), Err(Invalid::SsidEmpty));
        assert!(Ssid::parse("a").is_ok());
        assert!(Ssid::parse(&"x".repeat(32)).is_ok());
        assert_eq!(
            Ssid::parse(&"x".repeat(33)),
            Err(Invalid::SsidTooLong { bytes: 33 })
        );
        // Bytes, not characters: 11 three-byte characters are 33 bytes.
        assert_eq!(
            Ssid::parse(&"€".repeat(11)),
            Err(Invalid::SsidTooLong { bytes: 33 })
        );
        assert!(Ssid::parse("Café Wi-Fi ☕").is_ok());
        for bad in ["a\nb", "tab\there", "nul\0", "del\u{7f}", "c1\u{85}"] {
            assert_eq!(
                Ssid::parse(bad),
                Err(Invalid::SsidControlCharacter),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn password_limits() {
        assert!(WifiPass::parse("").unwrap().is_open());
        assert_eq!(
            WifiPass::parse("1234567"),
            Err(Invalid::PassLength { chars: 7 })
        );
        assert!(WifiPass::parse("12345678").is_ok());
        assert!(WifiPass::parse(&"p".repeat(63)).is_ok());
        assert_eq!(
            WifiPass::parse(&"p".repeat(64)),
            Err(Invalid::PassLength { chars: 64 })
        );
        assert!(WifiPass::parse(" !\"#$%&'()*+,-./:;<=>?@[\\]^_`{|}~").is_ok());
        for bad in [
            "passwörter",
            "tab\tinside!",
            "newline\nhere",
            "emoji 🙂 pass",
        ] {
            assert_eq!(
                WifiPass::parse(bad),
                Err(Invalid::PassCharacters),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn zones_are_known_names_and_aliases_resolve() {
        assert_eq!(
            ZoneName::parse("Europe/Berlin").unwrap().as_str(),
            "Europe/Berlin"
        );
        assert_eq!(
            ZoneName::parse("Asia/Calcutta").unwrap().as_str(),
            "Asia/Kolkata"
        );
        assert_eq!(ZoneName::parse("UTC").unwrap().rule(), crate::tz::UTC);
        for bad in [
            "",
            "Europe/Atlantis",
            "europe/berlin",
            "CET-1CEST,M3.5.0,M10.5.0/3",
        ] {
            assert_eq!(ZoneName::parse(bad), Err(Invalid::UnknownZone), "{bad:?}");
        }
    }

    #[test]
    fn a_bad_field_rejects_the_whole_input() {
        assert_eq!(
            NetworkInput::parse("Home", "short"),
            Err(Invalid::PassLength { chars: 5 })
        );
        assert_eq!(NetworkInput::parse("", PASS), Err(Invalid::SsidEmpty));
        assert_eq!(
            NetworkInput::parse(&"x".repeat(40), "bad\u{1}pass"),
            Err(Invalid::SsidTooLong { bytes: 40 }),
            "the first bad field is named"
        );
    }

    #[test]
    fn an_empty_password_for_the_same_name_keeps_the_stored_one() {
        let stored = network("Home", PASS);
        let kept = NetworkInput::parse("Home", "")
            .unwrap()
            .resolve(Some(&stored));
        assert_eq!(kept, stored);
        let replaced = NetworkInput::parse("Home", "new password")
            .unwrap()
            .resolve(Some(&stored));
        assert_eq!(replaced.pass.expose(), "new password");
        let other = NetworkInput::parse("Cafe", "")
            .unwrap()
            .resolve(Some(&stored));
        assert!(
            other.pass.is_open(),
            "another name with no password is open"
        );
        let first = NetworkInput::parse("Home", "").unwrap().resolve(None);
        assert!(first.pass.is_open());
        // Names are compared exactly.
        let case = NetworkInput::parse("home", "")
            .unwrap()
            .resolve(Some(&stored));
        assert!(case.pass.is_open());
    }

    fn list(entries: &[(&str, &str)]) -> Networks {
        let mut list = Networks::new();
        for (ssid, pass) in entries {
            list.save(NetworkInput::parse(ssid, pass).unwrap()).unwrap();
        }
        list
    }

    fn names(list: &Networks) -> Vec<&str> {
        list.iter().map(|n| n.ssid.as_str()).collect()
    }

    #[test]
    fn networks_keep_their_order_and_a_known_name_keeps_its_place() {
        let mut saved = list(&[("Home", PASS), ("Work", "work password"), ("Phone", "")]);
        assert_eq!(names(&saved), ["Home", "Work", "Phone"]);
        saved
            .save(NetworkInput::parse("Work", "another one").unwrap())
            .unwrap();
        assert_eq!(names(&saved), ["Home", "Work", "Phone"]);
        let work = saved.get(&Ssid::parse("Work").unwrap()).unwrap();
        assert_eq!(work.pass.expose(), "another one");
        saved
            .save(NetworkInput::parse("Work", "").unwrap())
            .unwrap();
        let work = saved.get(&Ssid::parse("Work").unwrap()).unwrap();
        assert_eq!(
            work.pass.expose(),
            "another one",
            "empty keeps the password"
        );
        let open = saved.get(&Ssid::parse("Phone").unwrap()).unwrap();
        assert!(open.pass.is_open());
    }

    #[test]
    fn the_sixth_new_name_is_refused_and_nothing_changes() {
        let mut saved = list(&[("a", ""), ("b", ""), ("c", ""), ("d", ""), ("e", PASS)]);
        assert_eq!(saved.len(), P_NETWORKS_MAX);
        let before = saved.clone();
        assert_eq!(
            saved.save(NetworkInput::parse("f", "").unwrap()),
            Err(Invalid::NetworksFull)
        );
        assert_eq!(saved, before);
        // A known name still updates when the list is full.
        assert_eq!(saved.save(NetworkInput::parse("e", "").unwrap()), Ok(()));
        assert_eq!(saved, before);
        assert!(Invalid::NetworksFull.to_string().contains('5'));
    }

    #[test]
    fn removing_one_leaves_the_others() {
        let mut saved = list(&[("Home", PASS), ("Work", ""), ("Phone", "")]);
        assert!(saved.remove(&Ssid::parse("Work").unwrap()));
        assert_eq!(names(&saved), ["Home", "Phone"]);
        assert!(!saved.remove(&Ssid::parse("Work").unwrap()));
        assert!(!saved.remove(&Ssid::parse("home").unwrap()), "exact names");
        assert!(saved.remove(&Ssid::parse("Home").unwrap()));
        assert!(saved.remove(&Ssid::parse("Phone").unwrap()));
        assert!(saved.is_empty());
    }

    #[test]
    fn the_blob_round_trips() {
        for n in [
            Networks::new(),
            list(&[("Home", PASS)]),
            list(&[("Open café", ""), ("Home", PASS)]),
            list(&[
                (&"s".repeat(32), &"p".repeat(63)),
                (&"t".repeat(32), &"q".repeat(63)),
                (&"u".repeat(32), &"r".repeat(63)),
                (&"v".repeat(32), &"w".repeat(63)),
                (&"x".repeat(32), &"y".repeat(63)),
            ]),
        ] {
            let bytes = blob::encode(&n);
            assert!(bytes.expose().len() <= blob::MAX_LEN);
            assert_eq!(blob::decode(bytes.expose()), Ok(n));
        }
        assert_eq!(blob::MAX_LEN, 2 + 5 * 97);
        let full = list(&[
            (&"s".repeat(32), &"p".repeat(63)),
            (&"t".repeat(32), &"q".repeat(63)),
            (&"u".repeat(32), &"r".repeat(63)),
            (&"v".repeat(32), &"w".repeat(63)),
            (&"x".repeat(32), &"y".repeat(63)),
        ]);
        assert_eq!(blob::encode(&full).expose().len(), blob::MAX_LEN);
        assert_eq!(
            blob::encode(&list(&[("ab", "12345678"), ("c", "")])).expose(),
            &[2, 2, 2, b'a', b'b', 8, b'1', b'2', b'3', b'4', b'5', b'6', b'7', b'8', 1, b'c', 0]
        );
        assert_eq!(blob::encode(&Networks::new()).expose(), &[2, 0]);
    }

    #[test]
    fn a_damaged_blob_is_not_a_list_of_networks() {
        let good = blob::encode(&list(&[("Home", PASS), ("Work", "")]))
            .expose()
            .clone();
        assert_eq!(blob::decode(&[]), Err(Damage::Empty));
        let mut version = good.clone();
        version[0] = 1;
        assert_eq!(blob::decode(&version), Err(Damage::Version(1)));
        for cut in 1..good.len() {
            assert!(blob::decode(&good[..cut]).is_err(), "cut at {cut}");
        }
        let mut longer = good.clone();
        longer.push(0);
        assert_eq!(blob::decode(&longer), Err(Damage::Length));
        let mut more = good.clone();
        more[1] = 3;
        assert!(blob::decode(&more).is_err(), "a count that is too big");
        assert_eq!(blob::decode(&[2, 6]), Err(Damage::Content), "six networks");
        assert_eq!(
            blob::decode(&[2, 1, 0, 0]),
            Err(Damage::Content),
            "empty name"
        );
        assert_eq!(
            blob::decode(&[2, 1, 1, b'a', 3, b'a', b'b', b'c']),
            Err(Damage::Content),
            "3-character password"
        );
        assert_eq!(
            blob::decode(&[2, 1, 2, 0xff, 0xfe, 0]),
            Err(Damage::Content),
            "not UTF-8"
        );
        assert_eq!(
            blob::decode(&[2, 2, 1, b'a', 0, 1, b'a', 0]),
            Err(Damage::Content),
            "a name twice"
        );
    }

    #[test]
    fn no_type_that_holds_a_password_prints_it() {
        let n = network("Home", PASS);
        let all = list(&[("Home", PASS), ("Work", PASS)]);
        let input = NetworkInput::parse("Home", PASS).unwrap();
        let printed = [
            format!("{:?}", Secret::new(PASS.to_string())),
            format!("{}", Secret::new(PASS.to_string())),
            format!("{:?}", n.pass),
            format!("{n:?}"),
            format!("{n:#?}"),
            format!("{input:?}"),
            format!("{:?}", SettingsChange::SaveNetwork(input.clone())),
            format!("{:?}", blob::encode(&all)),
            format!("{:?}", Some(n.clone())),
            format!("{all:?}"),
            format!("{all:#?}"),
        ];
        for text in &printed {
            assert!(!text.contains(PASS), "{text}");
            assert!(!text.contains("horse"), "{text}");
        }
        assert_eq!(printed[0], "***");
        for text in [&printed[3], &printed[9], &printed[10]] {
            assert!(
                !text.contains("Home") && !text.contains("Work"),
                "the name is not for a log: {text}"
            );
        }
        assert_eq!(format!("{}", n.ssid), "Home");
    }

    #[test]
    fn the_messages_name_the_limits() {
        assert!(Invalid::SsidTooLong { bytes: 33 }
            .to_string()
            .contains("32"));
        let pass = Invalid::PassLength { chars: 7 }.to_string();
        assert!(pass.contains("8") && pass.contains("63"), "{pass}");
    }

    mod ui {
        use super::super::*;

        fn ms(v: u64) -> Millis {
            Millis::new(v)
        }

        fn stored() -> StoredUiValues {
            StoredUiValues::default()
        }

        #[test]
        fn nothing_stored_reads_as_the_reference_values() {
            let d = UiSettings::from_stored(stored());
            assert_eq!(d, UiSettings::DEFAULT);
            assert_eq!(UiSettings::default(), d);
            assert_eq!(
                (
                    d.hold,
                    d.sleep,
                    d.invert,
                    d.rail,
                    d.shortcuts,
                    d.tutorial_seen
                ),
                (
                    ms(500),
                    ms(20_000),
                    false,
                    RailMode::Auto,
                    [Shortcut::Tasks, Shortcut::Calendar],
                    false
                )
            );
            assert_eq!(d.refresh, 80, "P_FULL_REFRESH_EVERY");
            assert!(!d.advanced, "ADVANCED is off when nothing is stored");
        }

        #[test]
        fn each_key_reads_its_own_value() {
            let one = |values: StoredUiValues| UiSettings::from_stored(values);
            assert_eq!(
                one(StoredUiValues {
                    refresh: Some(30),
                    ..stored()
                })
                .refresh,
                30
            );
            assert_eq!(
                one(StoredUiValues {
                    hold: Some(800),
                    ..stored()
                })
                .hold,
                ms(800)
            );
            assert_eq!(
                one(StoredUiValues {
                    sleep: Some(60),
                    ..stored()
                })
                .sleep,
                ms(60_000)
            );
            assert!(
                one(StoredUiValues {
                    invert: Some(1),
                    ..stored()
                })
                .invert
            );
            assert_eq!(
                one(StoredUiValues {
                    rail: Some(1),
                    ..stored()
                })
                .rail,
                RailMode::Slim
            );
            assert_eq!(
                one(StoredUiValues {
                    shortcut_a: Some(1),
                    shortcut_b: Some(7),
                    ..stored()
                })
                .shortcuts,
                [Shortcut::Memos, Shortcut::Off]
            );
            assert!(
                one(StoredUiValues {
                    tutorial: Some(1),
                    ..stored()
                })
                .tutorial_seen
            );
            assert!(
                one(StoredUiValues {
                    advanced: Some(1),
                    ..stored()
                })
                .advanced
            );
            let only_hold = one(StoredUiValues {
                hold: Some(400),
                ..stored()
            });
            assert_eq!(
                only_hold,
                UiSettings {
                    hold: ms(400),
                    ..UiSettings::DEFAULT
                }
            );
        }

        #[test]
        fn every_step_of_every_list_is_read_back() {
            for &h in P_HOLD_STEPS {
                let v = StoredUiValues {
                    hold: Some(h.get() as u16),
                    ..stored()
                };
                assert_eq!(UiSettings::from_stored(v).hold, h);
            }
            for &s in P_SLEEP_STEPS {
                let v = StoredUiValues {
                    sleep: Some((s.get() / 1000) as u8),
                    ..stored()
                };
                assert_eq!(UiSettings::from_stored(v).sleep, s);
            }
            for &r in P_FULL_REFRESH_STEPS {
                let v = StoredUiValues {
                    refresh: Some(r),
                    ..stored()
                };
                assert_eq!(UiSettings::from_stored(v).refresh, r);
            }
        }

        #[test]
        fn a_value_outside_its_list_reads_as_the_default() {
            let bad = StoredUiValues {
                hold: Some(501),
                sleep: Some(25),
                invert: Some(2),
                rail: Some(2),
                shortcut_a: Some(9),
                shortcut_b: Some(u8::MAX),
                tutorial: Some(2),
                refresh: Some(16),
                advanced: Some(2),
                event_len: Some(3),
                morning: Some(4),
                reminders: None,
                battery_saver: Some(2),
                draw: Some(3),
            };
            assert_eq!(UiSettings::from_stored(bad), UiSettings::DEFAULT);
            // 500 s is not 500 ms: the sleep key is in seconds.
            let v = StoredUiValues {
                sleep: Some(20),
                ..stored()
            };
            assert_eq!(UiSettings::from_stored(v).sleep, ms(20_000));
        }

        #[test]
        fn every_step_list_wraps() {
            for (row, steps, start) in [
                (UiRow::Hold, P_HOLD_STEPS, P_HOLD),
                (UiRow::Sleep, P_SLEEP_STEPS, P_SLEEP_LIST),
            ] {
                let mut now = UiSettings::DEFAULT;
                let mut seen = Vec::new();
                for _ in 0..steps.len() {
                    let change = now.step(row);
                    now = now.with(&change);
                    seen.push(match change {
                        SettingsChange::Hold(v) | SettingsChange::Sleep(v) => v,
                        other => panic!("{other:?}"),
                    });
                }
                assert_eq!(seen.last(), Some(&start), "{row:?} is back where it began");
                let mut distinct = seen.clone();
                distinct.sort();
                distinct.dedup();
                assert_eq!(distinct.len(), steps.len(), "{row:?} visits every step");
            }
        }

        #[test]
        fn the_rail_and_the_shortcuts_step_and_wrap() {
            let d = UiSettings::DEFAULT;
            assert_eq!(d.step(UiRow::Rail), SettingsChange::Rail(RailMode::Slim));
            let slim = d.with(&d.step(UiRow::Rail));
            assert_eq!(slim.step(UiRow::Rail), SettingsChange::Rail(RailMode::Auto));
            let start = UiSettings {
                shortcuts: [Shortcut::Menu, d.shortcuts[1]],
                ..d
            };
            let mut now = start;
            let mut seen = Vec::new();
            loop {
                let change = now.step(UiRow::ShortcutA);
                now = now.with(&change);
                seen.push(now.shortcuts[0]);
                if now.shortcuts[0] == Shortcut::Menu {
                    break;
                }
                assert!(seen.len() <= Shortcut::ALL.len());
            }
            assert_eq!(seen.len(), Shortcut::ALL.len());
            assert_eq!(now.shortcuts[1], d.shortcuts[1], "B is untouched");
        }

        #[test]
        fn the_refresh_count_steps_80_50_30_and_wraps() {
            let mut now = UiSettings::DEFAULT;
            let mut seen = Vec::new();
            for _ in 0..4 {
                let change = now.step(UiRow::Refresh);
                now = now.with(&change);
                seen.push(now.refresh);
            }
            assert_eq!(seen, [50, 30, 80, 50]);
            let odd = UiSettings {
                refresh: 16,
                ..UiSettings::DEFAULT
            };
            assert_eq!(odd.step(UiRow::Refresh), SettingsChange::Refresh(80));
        }

        #[test]
        fn the_toggle_flips_and_a_value_outside_the_list_restarts_the_list() {
            assert_eq!(
                UiSettings::DEFAULT.step(UiRow::Invert),
                SettingsChange::Invert(true)
            );
            let on = UiSettings {
                invert: true,
                ..UiSettings::DEFAULT
            };
            assert_eq!(on.step(UiRow::Invert), SettingsChange::Invert(false));
            assert_eq!(
                UiSettings::DEFAULT.step(UiRow::Advanced),
                SettingsChange::Advanced(true)
            );
            assert_eq!(
                SettingsChange::Advanced(true).stored_ui(),
                Some(StoredUi::Advanced(1))
            );
            let odd = UiSettings {
                sleep: ms(25_000),
                ..UiSettings::DEFAULT
            };
            assert_eq!(
                odd.step(UiRow::Sleep),
                SettingsChange::Sleep(P_SLEEP_STEPS[0])
            );
        }

        #[test]
        fn with_applies_only_the_device_settings() {
            let base = UiSettings::DEFAULT;
            assert_eq!(base.with(&SettingsChange::Hold(ms(800))).hold, ms(800));
            assert!(base.with(&SettingsChange::TutorialSeen(true)).tutorial_seen);
            assert_eq!(base.with(&SettingsChange::Refresh(30)).refresh, 30);
            assert_eq!(
                base.with(&SettingsChange::Volume(VolumeLevel::DEFAULT)),
                base
            );
            assert!(!SettingsChange::Volume(VolumeLevel::DEFAULT).is_ui());
            assert!(SettingsChange::Rail(RailMode::Slim).is_ui());
        }

        #[test]
        fn changes_to_lists_one_change_per_differing_setting() {
            let base = UiSettings::DEFAULT;
            assert_eq!(base.changes_to(&base), []);
            let target = UiSettings {
                hold: ms(800),
                rail: RailMode::Slim,
                shortcuts: [Shortcut::Memos, Shortcut::Calendar],
                tutorial_seen: true,
                ..base
            };
            assert_eq!(
                base.changes_to(&target),
                [
                    SettingsChange::Hold(ms(800)),
                    SettingsChange::Rail(RailMode::Slim),
                    SettingsChange::ShortcutA(Shortcut::Memos),
                    SettingsChange::TutorialSeen(true),
                ]
            );
        }

        #[test]
        fn the_stored_numbers_are_the_values_and_codes_not_the_indexes() {
            assert_eq!(
                SettingsChange::Hold(ms(600)).stored_ui(),
                Some(StoredUi::Hold(600))
            );
            assert_eq!(
                SettingsChange::Sleep(ms(30_000)).stored_ui(),
                Some(StoredUi::Sleep(30))
            );
            assert_eq!(
                SettingsChange::Invert(true).stored_ui(),
                Some(StoredUi::Invert(1))
            );
            assert_eq!(
                SettingsChange::Rail(RailMode::Slim).stored_ui(),
                Some(StoredUi::Rail(1))
            );
            assert_eq!(
                SettingsChange::ShortcutB(Shortcut::Web).stored_ui(),
                Some(StoredUi::ShortcutB(6))
            );
            assert_eq!(
                SettingsChange::TutorialSeen(true).stored_ui(),
                Some(StoredUi::Tutorial(1))
            );
            assert_eq!(
                SettingsChange::Refresh(50).stored_ui(),
                Some(StoredUi::Refresh(50))
            );
        }

        #[test]
        fn a_value_that_would_read_back_as_the_default_is_not_stored() {
            assert_eq!(SettingsChange::Hold(ms(501)).stored_ui(), None);
            assert_eq!(SettingsChange::Sleep(ms(25_000)).stored_ui(), None);
            assert_eq!(SettingsChange::Refresh(16).stored_ui(), None);
            assert_eq!(
                SettingsChange::Volume(VolumeLevel::DEFAULT).stored_ui(),
                None
            );
            assert_eq!(
                SettingsChange::SetZone(ZoneName::parse("UTC").expect("zone")).stored_ui(),
                None
            );
        }

        /// `evlen` and `morn` hold the index into their lists; absent or outside
        /// the list reads as 1 h and 09:00.
        #[test]
        fn the_defaults_are_stored_as_list_indices() {
            assert_eq!(
                SettingsChange::EventLen(P_EVT_LEN_STEPS[2]).stored_ui(),
                Some(StoredUi::EventLen(2))
            );
            assert_eq!(
                SettingsChange::Morning(P_MORNING_STEPS[0]).stored_ui(),
                Some(StoredUi::Morning(0))
            );
            assert_eq!(
                SettingsChange::EventLen(Millis::from_secs(45 * 60)).stored_ui(),
                None
            );
            let none = UiSettings::from_stored(StoredUiValues::default());
            assert_eq!((none.event_len, none.morning), (P_EVT_LEN, P_MORNING));
            let stored = StoredUiValues {
                event_len: Some(0),
                morning: Some(3),
                ..StoredUiValues::default()
            };
            let read = UiSettings::from_stored(stored);
            assert_eq!(read.event_len, P_EVT_LEN_STEPS[0]);
            assert_eq!(read.morning, P_MORNING_STEPS[3]);
            let wild = StoredUiValues {
                event_len: Some(200),
                morning: Some(4),
                ..StoredUiValues::default()
            };
            assert_eq!(UiSettings::from_stored(wild), UiSettings::DEFAULT);
        }

        /// `rem`: absent is on, `0` off, `n` on since `n`.
        #[test]
        fn reminders_are_stored_as_off_zero_or_the_moment_they_were_turned_on() {
            let at = UnixSecs::new(1_792_000_000);
            assert_eq!(UiSettings::DEFAULT.reminders, Reminders::Always);
            let read = |rem| {
                UiSettings::from_stored(StoredUiValues {
                    reminders: rem,
                    ..StoredUiValues::default()
                })
                .reminders
            };
            assert_eq!(read(None), Reminders::Always);
            assert_eq!(read(Some(0)), Reminders::Off);
            assert_eq!(read(Some(1_792_000_000)), Reminders::Since(at));
            assert_eq!(
                SettingsChange::Reminders(Reminders::Off).stored_ui(),
                Some(StoredUi::Reminders(0))
            );
            assert_eq!(
                SettingsChange::Reminders(Reminders::Since(at)).stored_ui(),
                Some(StoredUi::Reminders(1_792_000_000))
            );
            assert_eq!(
                SettingsChange::Reminders(Reminders::Always).stored_ui(),
                None
            );
            let out_of_range = Reminders::Since(UnixSecs::new(i64::from(u32::MAX) + 1));
            assert_eq!(SettingsChange::Reminders(out_of_range).stored_ui(), None);
        }

        #[test]
        fn a_reminder_is_covered_from_the_moment_reminders_were_turned_on() {
            let since = UnixSecs::new(1_000);
            assert!(Reminders::Always.covers(UnixSecs::new(0)));
            assert!(!Reminders::Off.covers(UnixSecs::new(5_000)));
            assert!(!Reminders::Since(since).covers(UnixSecs::new(999)));
            assert!(Reminders::Since(since).covers(since));
            assert!(Reminders::Since(since).covers(UnixSecs::new(1_001)));
        }

        /// `bsav`: absent is on, `0` off, any other number is on.
        #[test]
        fn battery_saver_is_on_unless_bsav_is_zero() {
            let read = |bsav| {
                UiSettings::from_stored(StoredUiValues {
                    battery_saver: bsav,
                    ..StoredUiValues::default()
                })
                .battery_saver
            };
            let default = UiSettings::DEFAULT;
            assert!(default.battery_saver);
            assert!(read(None));
            assert!(read(Some(1)));
            assert!(read(Some(2)));
            assert!(!read(Some(0)));
            assert_eq!(
                UiSettings::DEFAULT.step(UiRow::BatterySaver),
                SettingsChange::BatterySaver(false)
            );
            assert_eq!(
                SettingsChange::BatterySaver(false).stored_ui(),
                Some(StoredUi::BatterySaver(0))
            );
            assert_eq!(
                SettingsChange::BatterySaver(true).stored_ui(),
                Some(StoredUi::BatterySaver(1))
            );
            let off = UiSettings::DEFAULT.with(&SettingsChange::BatterySaver(false));
            assert!(SettingsChange::BatterySaver(false).is_ui());
            assert!(!off.battery_saver);
            assert_eq!(
                UiSettings::DEFAULT.changes_to(&off),
                [SettingsChange::BatterySaver(false)]
            );
        }

        /// `draw`: absent and any number that is no mode read `NORMAL`.
        #[test]
        fn draw_mode_is_normal_unless_draw_names_another() {
            let read = |draw| {
                UiSettings::from_stored(StoredUiValues {
                    draw,
                    ..StoredUiValues::default()
                })
                .draw
            };
            assert_eq!(UiSettings::DEFAULT.draw, DrawMode::Normal);
            assert_eq!(read(None), DrawMode::Normal);
            assert_eq!(read(Some(0)), DrawMode::Normal);
            assert_eq!(read(Some(1)), DrawMode::Fast);
            assert_eq!(read(Some(2)), DrawMode::SuperFast);
            assert_eq!(read(Some(3)), DrawMode::Normal);
            assert_eq!(
                UiSettings::DEFAULT.step(UiRow::Draw),
                SettingsChange::Draw(DrawMode::Fast)
            );
            assert_eq!(
                SettingsChange::Draw(DrawMode::SuperFast).stored_ui(),
                Some(StoredUi::Draw(2))
            );
            let fast = UiSettings::DEFAULT.with(&SettingsChange::Draw(DrawMode::Fast));
            assert!(SettingsChange::Draw(DrawMode::Fast).is_ui());
            assert_eq!(fast.draw, DrawMode::Fast);
            assert_eq!(
                UiSettings::DEFAULT.changes_to(&fast),
                [SettingsChange::Draw(DrawMode::Fast)]
            );
        }

        #[test]
        fn the_row_turns_reminders_off_and_back_on_since_now() {
            let now = UnixSecs::new(1_792_000_000);
            let on = Reminders::Always;
            assert_eq!(on.toggled(Some(now)), Reminders::Off);
            assert_eq!(Reminders::Since(now).toggled(None), Reminders::Off);
            assert_eq!(Reminders::Off.toggled(Some(now)), Reminders::Since(now));
            // No clock: nothing is hidden, since nothing can alert without one.
            assert_eq!(
                Reminders::Off.toggled(None),
                Reminders::Since(UnixSecs::new(1))
            );
            let change = SettingsChange::Reminders(Reminders::Off);
            let mut ui = UiSettings::DEFAULT;
            assert!(change.is_ui());
            assert_eq!(ui.with(&change).reminders, Reminders::Off);
            assert_eq!(ui.changes_to(&ui.with(&change)), [change]);
            ui.reminders = Reminders::Off;
            assert_eq!(UiSettings::DEFAULT.changes_to(&ui).len(), 1);
        }

        #[test]
        fn what_is_stored_reads_back_as_the_same_settings() {
            for row in [
                UiRow::Hold,
                UiRow::Sleep,
                UiRow::Invert,
                UiRow::Rail,
                UiRow::ShortcutA,
                UiRow::ShortcutB,
                UiRow::Refresh,
                UiRow::Advanced,
                UiRow::EventLen,
                UiRow::Morning,
                UiRow::BatterySaver,
                UiRow::Draw,
            ] {
                let mut now = UiSettings::DEFAULT;
                for _ in 0..9 {
                    let change = now.step(row);
                    now = now.with(&change);
                    let mut v = StoredUiValues::default();
                    match change.stored_ui() {
                        Some(StoredUi::Hold(x)) => v.hold = Some(x),
                        Some(StoredUi::Sleep(x)) => v.sleep = Some(x),
                        Some(StoredUi::Invert(x)) => v.invert = Some(x),
                        Some(StoredUi::Rail(x)) => v.rail = Some(x),
                        Some(StoredUi::ShortcutA(x)) => v.shortcut_a = Some(x),
                        Some(StoredUi::ShortcutB(x)) => v.shortcut_b = Some(x),
                        Some(StoredUi::Tutorial(x)) => v.tutorial = Some(x),
                        Some(StoredUi::Refresh(x)) => v.refresh = Some(x),
                        Some(StoredUi::Advanced(x)) => v.advanced = Some(x),
                        Some(StoredUi::EventLen(x)) => v.event_len = Some(x),
                        Some(StoredUi::Morning(x)) => v.morning = Some(x),
                        Some(StoredUi::Reminders(x)) => v.reminders = Some(x),
                        Some(StoredUi::BatterySaver(x)) => v.battery_saver = Some(x),
                        Some(StoredUi::Draw(x)) => v.draw = Some(x),
                        None => panic!("a stepped value is storable"),
                    }
                    assert_eq!(UiSettings::from_stored(v), now, "{row:?}");
                }
            }
        }
    }

    const KEY: &str = "sk-proj-Zq3x9TESTKEYnotreal0123456789";

    #[test]
    fn a_secret_prints_stars_whatever_it_holds() {
        let key = Secret::new(KEY.to_string());
        assert_eq!(format!("{key:?} {key} {key:#?}"), "*** *** ***");
        assert_eq!(key.expose(), KEY);
        let bytes = Secret::new(KEY.as_bytes().to_vec());
        assert_eq!(format!("{bytes:?}"), "***");
    }

    #[test]
    fn a_secret_wipes_its_value_when_it_is_dropped() {
        use std::cell::Cell;
        use std::rc::Rc;

        #[derive(Clone, PartialEq, Eq, Default)]
        struct Probe(Option<Rc<Cell<u32>>>);
        impl Wipe for Probe {
            fn wipe(&mut self) {
                if let Some(count) = &self.0 {
                    count.set(count.get() + 1);
                }
            }
        }
        let count = Rc::new(Cell::new(0));
        let secret = Secret::new(Probe(Some(Rc::clone(&count))));
        let copy = secret.clone();
        assert_eq!(count.get(), 0);
        drop(secret);
        assert_eq!(count.get(), 1);
        drop(copy);
        assert_eq!(count.get(), 2, "a clone is wiped too");
    }

    #[test]
    fn wiping_leaves_an_empty_value() {
        let mut text = String::from(KEY);
        text.wipe();
        assert!(text.is_empty());
        let mut bytes = KEY.as_bytes().to_vec();
        let room = bytes.capacity();
        bytes.wipe();
        assert!(bytes.is_empty() && bytes.capacity() == room);
        let mut none = Vec::<u8>::new();
        none.wipe();
        let mut maybe = Some(KEY.as_bytes().to_vec());
        maybe.wipe();
        assert_eq!(maybe, None);
        let mut absent: Option<Vec<u8>> = None;
        absent.wipe();
        assert_eq!(absent, None);
    }

    #[test]
    fn a_key_is_printable_ascii_without_spaces_up_to_the_limit() {
        assert_eq!(validate_key(KEY).unwrap().expose(), KEY);
        assert_eq!(validate_key("a").unwrap().expose(), "a");
        let longest = "k".repeat(P_TX_KEY_MAX);
        assert_eq!(validate_key(&longest).unwrap().expose(), &longest);
        let too_long = "k".repeat(P_TX_KEY_MAX + 1);
        assert_eq!(
            validate_key(&too_long).unwrap_err(),
            Invalid::KeyLength {
                chars: P_TX_KEY_MAX + 1
            }
        );
        assert_eq!(validate_key("").unwrap_err(), Invalid::KeyEmpty);
        for bad in [
            "sk proj", " sk", "sk ", "sk\n", "sk\t", "sk\u{7f}", "sk-ä", "sk-€", "sk\0", "\u{3000}",
        ] {
            assert_eq!(
                validate_key(bad).unwrap_err(),
                Invalid::KeyCharacters,
                "{bad:?}"
            );
        }
    }

    #[test]
    fn a_rejected_key_is_never_part_of_the_reason() {
        for bad in [
            "sk SECRETWORD",
            "SECRETWORD\n",
            &format!("{}SECRETWORD", "k".repeat(300)),
        ] {
            let reason = validate_key(bad).unwrap_err();
            let text = format!("{reason} {reason:?}");
            assert!(!text.contains("SECRETWORD"), "{text}");
        }
    }

    #[test]
    fn the_key_state_follows_the_key_and_the_pending_problem() {
        use KeyState::{NoCredit, NotSet, Rejected, Set};
        let table = [
            (false, None, NotSet),
            (false, Some(Problem::KeyRejected), NotSet),
            (false, Some(Problem::NoCredit), NotSet),
            (true, None, Set),
            (true, Some(Problem::KeyRejected), Rejected),
            (true, Some(Problem::NoCredit), NoCredit),
        ];
        for (key, problem, state) in table {
            assert_eq!(KeyState::of(key, problem), state, "{key} {problem:?}");
        }
    }

    #[test]
    fn a_change_that_carries_a_key_prints_no_key() {
        let change = SettingsChange::SetApiKey(validate_key(KEY).unwrap());
        for text in [format!("{change:?}"), format!("{change:#?}")] {
            assert!(!text.contains("Zq3x9") && !text.contains(KEY), "{text}");
            assert!(text.contains("***"));
        }
        assert_eq!(change.clone(), change);
        assert!(!change.is_ui());
        assert_eq!(change.stored_ui(), None);
    }
}
