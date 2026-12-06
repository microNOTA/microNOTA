// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Build-time configuration.
//!
//! `firmware/build.rs` reads `pocketnota.local.toml` (git-ignored) with [`BuildConfig::parse`]
//! and generates constants; the firmware rebuilds a [`BuildConfig`] from them with
//! [`BuildConfig::new`]. Secrets never leave this type through `Debug` or an error message.
//!
//! The file format is a strict subset of TOML: `key = "text"`, `key = 'literal text'` and
//! `key = ["a", "b"]` on one line, `#` comments, and the escapes `\\ \" \n \r \t` in `"` strings.
//! Unknown keys, duplicate keys and wrong value types are errors.

use std::fmt;

use crate::ports::Settings;
use crate::settings::{validate_key, Invalid as KeyInvalid, NetworkInput, Secret, ZoneName};

pub const DEFAULT_NTP_SERVERS: [&str; 3] =
    ["pool.ntp.org", "time.cloudflare.com", "time.google.com"];
/// `CONFIG_LWIP_SNTP_MAX_SERVERS`.
pub const MAX_NTP_SERVERS: usize = 3;
pub const SSID_MAX_BYTES: usize = 32;
pub const PASSWORD_MIN_BYTES: usize = 8;
pub const PASSWORD_MAX_BYTES: usize = 64;
/// The longest `tx_service_url` of a developer build (the release image holds `K_TX_HOST`).
pub const TX_URL_MAX_BYTES: usize = 200;

const KEYS: [&str; 10] = [
    "wifi_ssid",
    "wifi_password",
    "tz",
    "ntp_servers",
    "log_level",
    "tx_api_key",
    "tx_service_url",
    "release_url",
    "conn_stale_minutes",
    "conn_browser_port",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
    Error,
    Warn,
    Info,
    Debug,
}

impl LogLevel {
    pub const fn as_str(self) -> &'static str {
        match self {
            LogLevel::Error => "error",
            LogLevel::Warn => "warn",
            LogLevel::Info => "info",
            LogLevel::Debug => "debug",
        }
    }

    pub fn parse(text: &str) -> Option<LogLevel> {
        [
            LogLevel::Error,
            LogLevel::Warn,
            LogLevel::Info,
            LogLevel::Debug,
        ]
        .into_iter()
        .find(|level| level.as_str() == text)
    }
}

/// Why a configuration was rejected. Never contains a configured value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError {
    /// 1-based line in the file; `None` for values that did not come from a file.
    pub line: Option<usize>,
    pub kind: ConfigErrorKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigErrorKind {
    Syntax(&'static str),
    UnknownKey(String),
    DuplicateKey(&'static str),
    WrongType {
        key: &'static str,
        expected: &'static str,
    },
    Invalid {
        key: &'static str,
        reason: &'static str,
    },
    UnknownZone,
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(line) = self.line {
            write!(f, "line {line}: ")?;
        }
        match &self.kind {
            ConfigErrorKind::Syntax(what) => write!(f, "syntax error: {what}"),
            ConfigErrorKind::UnknownKey(key) => write!(f, "unknown key `{key}`"),
            ConfigErrorKind::DuplicateKey(key) => write!(f, "`{key}` is set twice"),
            ConfigErrorKind::WrongType { key, expected } => {
                write!(f, "`{key}` must be {expected}")
            }
            ConfigErrorKind::Invalid { key, reason } => write!(f, "`{key}` {reason}"),
            ConfigErrorKind::UnknownZone => {
                write!(
                    f,
                    "`tz` is not a zone name of the table (e.g. Europe/Berlin)"
                )
            }
        }
    }
}

impl std::error::Error for ConfigError {}

/// The validated build configuration.
#[derive(Clone, PartialEq, Eq)]
pub struct BuildConfig {
    wifi_ssid: Option<String>,
    wifi_password: Option<String>,
    tz: Option<ZoneName>,
    ntp_servers: Vec<String>,
    log_level: LogLevel,
    tx_api_key: Option<Secret<String>>,
    tx_service_url: Option<String>,
    release_url: Option<String>,
    conn_stale_minutes: Option<u32>,
    conn_browser_port: Option<u16>,
}

/// Prints `<redacted>` for a value that is set and `<none>` for one that is not.
struct Redacted(bool);

impl fmt::Debug for Redacted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if self.0 { "<redacted>" } else { "<none>" })
    }
}

impl fmt::Debug for BuildConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BuildConfig")
            .field("wifi_ssid", &Redacted(self.wifi_ssid.is_some()))
            .field("wifi_password", &Redacted(self.wifi_password.is_some()))
            .field("tz", &self.tz)
            .field("ntp_servers", &self.ntp_servers)
            .field("log_level", &self.log_level)
            .field("tx_api_key", &Redacted(self.tx_api_key.is_some()))
            .field("tx_service_url", &Redacted(self.tx_service_url.is_some()))
            .field("release_url", &Redacted(self.release_url.is_some()))
            .field("conn_stale_minutes", &self.conn_stale_minutes)
            .field("conn_browser_port", &self.conn_browser_port)
            .finish()
    }
}

impl Default for BuildConfig {
    fn default() -> Self {
        BuildConfig {
            wifi_ssid: None,
            wifi_password: None,
            tz: None,
            ntp_servers: DEFAULT_NTP_SERVERS.iter().map(|s| s.to_string()).collect(),
            log_level: LogLevel::Info,
            tx_api_key: None,
            tx_service_url: None,
            release_url: None,
            conn_stale_minutes: None,
            conn_browser_port: None,
        }
    }
}

type Invalid = ConfigErrorKind;

fn check_ssid(ssid: &str) -> Result<Option<String>, Invalid> {
    if ssid.len() > SSID_MAX_BYTES {
        return Err(ConfigErrorKind::Invalid {
            key: "wifi_ssid",
            reason: "must be at most 32 bytes",
        });
    }
    Ok((!ssid.is_empty()).then(|| ssid.to_string()))
}

fn check_password(password: &str) -> Result<Option<String>, Invalid> {
    if password.is_empty() {
        return Ok(None);
    }
    if !(PASSWORD_MIN_BYTES..=PASSWORD_MAX_BYTES).contains(&password.len()) {
        return Err(ConfigErrorKind::Invalid {
            key: "wifi_password",
            reason: "must be empty (open network) or 8 to 64 bytes",
        });
    }
    Ok(Some(password.to_string()))
}

fn check_tz(name: &str) -> Result<Option<ZoneName>, Invalid> {
    if name.is_empty() {
        return Ok(None);
    }
    ZoneName::parse(name)
        .map(Some)
        .map_err(|_| ConfigErrorKind::UnknownZone)
}

fn check_ntp_servers(servers: &[String]) -> Result<Vec<String>, Invalid> {
    let invalid = |reason| ConfigErrorKind::Invalid {
        key: "ntp_servers",
        reason,
    };
    if servers.is_empty() || servers.len() > MAX_NTP_SERVERS {
        return Err(invalid("needs 1 to 3 servers"));
    }
    let host_ok = |host: &String| {
        !host.is_empty()
            && host.len() <= 253
            && host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
    };
    if !servers.iter().all(host_ok) {
        return Err(invalid(
            "must list host names (letters, digits, `.` and `-`)",
        ));
    }
    Ok(servers.to_vec())
}

fn check_log_level(level: &str) -> Result<LogLevel, Invalid> {
    LogLevel::parse(level).ok_or(ConfigErrorKind::Invalid {
        key: "log_level",
        reason: "must be error, warn, info or debug",
    })
}

/// An empty key means nothing to pre-fill. The reason never contains the key.
fn check_tx_key(key: &str) -> Result<Option<Secret<String>>, Invalid> {
    if key.is_empty() {
        return Ok(None);
    }
    validate_key(key)
        .map(Some)
        .map_err(|why| ConfigErrorKind::Invalid {
            key: "tx_api_key",
            reason: match why {
                KeyInvalid::KeyLength { .. } => "is longer than P_TX_KEY_MAX",
                _ => "must be printable ASCII characters without spaces",
            },
        })
}

/// An empty address means the service's own (`K_TX_HOST`).
fn check_tx_url(url: &str) -> Result<Option<String>, Invalid> {
    check_url("tx_service_url", url)
}

fn check_url(key: &'static str, url: &str) -> Result<Option<String>, Invalid> {
    if url.is_empty() {
        return Ok(None);
    }
    let usable = url
        .strip_prefix("https://")
        .is_some_and(|rest| !rest.is_empty())
        && url.len() <= TX_URL_MAX_BYTES
        && url.bytes().all(|b| b.is_ascii_graphic());
    if usable {
        Ok(Some(url.to_string()))
    } else {
        Err(ConfigErrorKind::Invalid {
            key,
            reason: "must be an https:// address of printable ASCII characters, at most 200 bytes",
        })
    }
}

/// A shorter `P_CONN_STALE` for a developer's board run: whole minutes, at least one and shorter than the parameter.
/// An empty text means the parameter itself.
fn check_conn_stale(text: &str) -> Result<Option<u32>, Invalid> {
    if text.is_empty() {
        return Ok(None);
    }
    let longest = crate::params::P_CONN_STALE.get() / 60_000;
    let minutes = text
        .bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| text.parse::<u32>().ok())
        .flatten()
        .filter(|minutes| (1..longest).contains(&u64::from(*minutes)));
    minutes.map(Some).ok_or(ConfigErrorKind::Invalid {
        key: "conn_stale_minutes",
        reason: "must be a whole number of minutes, at least 1 and shorter than P_CONN_STALE",
    })
}

/// The plain-`http` port of the connectors' LAN stand-in the browser is sent to (a developer build's): 1 to 65535; empty is none.
fn check_conn_browser_port(text: &str) -> Result<Option<u16>, Invalid> {
    if text.is_empty() {
        return Ok(None);
    }
    text.bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| text.parse::<u16>().ok())
        .flatten()
        .filter(|port| *port != 0)
        .map(Some)
        .ok_or(ConfigErrorKind::Invalid {
            key: "conn_browser_port",
            reason: "must be a port number from 1 to 65535",
        })
}

impl BuildConfig {
    /// Validates and assembles a configuration. An empty `wifi_ssid` means no time sync; an
    /// empty `wifi_password` means an open network, an empty `tz` none.
    pub fn new(
        wifi_ssid: &str,
        wifi_password: &str,
        tz: &str,
        ntp_servers: &[String],
        log_level: &str,
    ) -> Result<BuildConfig, ConfigError> {
        let at_no_line = |kind| ConfigError { line: None, kind };
        Ok(BuildConfig {
            wifi_ssid: check_ssid(wifi_ssid).map_err(at_no_line)?,
            wifi_password: check_password(wifi_password).map_err(at_no_line)?,
            tz: check_tz(tz).map_err(at_no_line)?,
            ntp_servers: check_ntp_servers(ntp_servers).map_err(at_no_line)?,
            log_level: check_log_level(log_level).map_err(at_no_line)?,
            tx_api_key: None,
            tx_service_url: None,
            release_url: None,
            conn_stale_minutes: None,
            conn_browser_port: None,
        })
    }

    /// Adds the transcription pre-fill; an empty text means none.
    pub fn with_transcription(
        mut self,
        api_key: &str,
        service_url: &str,
    ) -> Result<BuildConfig, ConfigError> {
        let at_no_line = |kind| ConfigError { line: None, kind };
        self.tx_api_key = check_tx_key(api_key).map_err(at_no_line)?;
        self.tx_service_url = check_tx_url(service_url).map_err(at_no_line)?;
        Ok(self)
    }

    /// Adds the developer's shorter connector stale time in minutes (0: none); see [`BuildConfig::conn_stale`].
    pub fn with_conn_stale_minutes(mut self, minutes: u32) -> Result<BuildConfig, ConfigError> {
        let text = if minutes == 0 {
            String::new()
        } else {
            minutes.to_string()
        };
        self.conn_stale_minutes =
            check_conn_stale(&text).map_err(|kind| ConfigError { line: None, kind })?;
        Ok(self)
    }

    /// Adds the plain-`http` port of the connectors' LAN stand-in (0: none); see [`BuildConfig::conn_browser_port`].
    pub fn with_conn_browser_port(mut self, port: u16) -> Result<BuildConfig, ConfigError> {
        let text = if port == 0 {
            String::new()
        } else {
            port.to_string()
        };
        self.conn_browser_port =
            check_conn_browser_port(&text).map_err(|kind| ConfigError { line: None, kind })?;
        Ok(self)
    }

    /// Adds the release source of a developer build (the update's stand-in); an empty text means GitHub's own.
    pub fn with_release_url(mut self, url: &str) -> Result<BuildConfig, ConfigError> {
        self.release_url =
            check_url("release_url", url).map_err(|kind| ConfigError { line: None, kind })?;
        Ok(self)
    }

    /// Reads the file format described in the module documentation. Keys that are absent keep
    /// their defaults, so an empty file gives [`BuildConfig::default`].
    pub fn parse(text: &str) -> Result<BuildConfig, ConfigError> {
        let mut seen: Vec<(&'static str, usize, Value)> = Vec::new();
        for (index, raw) in text.lines().enumerate() {
            let line = index + 1;
            let at = |kind| ConfigError {
                line: Some(line),
                kind,
            };
            let Some((key, value)) =
                parse_line(raw).map_err(|what| at(ConfigErrorKind::Syntax(what)))?
            else {
                continue;
            };
            let Some(known) = KEYS.iter().find(|k| **k == key) else {
                return Err(at(ConfigErrorKind::UnknownKey(key)));
            };
            if seen.iter().any(|(k, _, _)| k == known) {
                return Err(at(ConfigErrorKind::DuplicateKey(known)));
            }
            seen.push((known, line, value));
        }

        let mut config = BuildConfig::default();
        for (key, line, value) in seen {
            let at = |kind| ConfigError {
                line: Some(line),
                kind,
            };
            let wrong = |expected| at(ConfigErrorKind::WrongType { key, expected });
            match (key, value) {
                ("wifi_ssid", Value::Text(v)) => config.wifi_ssid = check_ssid(&v).map_err(at)?,
                ("wifi_password", Value::Text(v)) => {
                    config.wifi_password = check_password(&v).map_err(at)?
                }
                ("tz", Value::Text(v)) => config.tz = check_tz(&v).map_err(at)?,
                ("ntp_servers", Value::List(v)) => {
                    config.ntp_servers = check_ntp_servers(&v).map_err(at)?
                }
                ("log_level", Value::Text(v)) => {
                    config.log_level = check_log_level(&v).map_err(at)?
                }
                ("tx_api_key", Value::Text(v)) => {
                    config.tx_api_key = check_tx_key(&v).map_err(at)?
                }
                ("tx_service_url", Value::Text(v)) => {
                    config.tx_service_url = check_tx_url(&v).map_err(at)?
                }
                ("release_url", Value::Text(v)) => {
                    config.release_url = check_url("release_url", &v).map_err(at)?
                }
                ("conn_stale_minutes", Value::Text(v)) => {
                    config.conn_stale_minutes = check_conn_stale(&v).map_err(at)?
                }
                ("conn_browser_port", Value::Text(v)) => {
                    config.conn_browser_port = check_conn_browser_port(&v).map_err(at)?
                }
                ("ntp_servers", _) => return Err(wrong("a list of strings")),
                _ => return Err(wrong("a string")),
            }
        }
        Ok(config)
    }

    pub fn wifi_ssid(&self) -> Option<&str> {
        self.wifi_ssid.as_deref()
    }

    pub fn wifi_password(&self) -> Option<&str> {
        self.wifi_password.as_deref()
    }

    /// Time sync is attempted only when a network name is configured.
    pub fn has_credentials(&self) -> bool {
        self.wifi_ssid.is_some()
    }

    /// The zone to copy into an empty settings store (developer pre-fill).
    pub fn tz(&self) -> Option<ZoneName> {
        self.tz
    }

    pub fn ntp_servers(&self) -> &[String] {
        &self.ntp_servers
    }

    pub fn log_level(&self) -> LogLevel {
        self.log_level
    }

    /// The key to copy into an empty `txkey` (developer pre-fill).
    pub fn tx_api_key(&self) -> Option<&Secret<String>> {
        self.tx_api_key.as_ref()
    }

    /// The service address of a developer build (the LAN fake's); `None` = `K_TX_HOST`.
    pub fn tx_service_url(&self) -> Option<&str> {
        self.tx_service_url.as_deref()
    }

    /// The release source of a developer build (the update's stand-in); `None` = GitHub's.
    pub fn release_url(&self) -> Option<&str> {
        self.release_url.as_deref()
    }

    /// A developer build's shorter time after which a button wake reads the connections (`None`: `P_CONN_STALE`). Only a
    /// build with the cargo feature `fake-service` hands it to the application, and the file is read only with
    /// `dev-prefill`: a product build holds the default.
    pub fn conn_stale(&self) -> Option<crate::time::Millis> {
        self.conn_stale_minutes
            .map(|minutes| crate::time::Millis::new(u64::from(minutes) * 60_000))
    }

    /// The plain-`http` port of the connectors' LAN stand-in, which the browser is sent to (`None`: Microsoft's own sign-in). Only a
    /// build with the cargo feature `fake-service` uses it, with the host and TLS port of `tx_service_url`.
    pub fn conn_browser_port(&self) -> Option<u16> {
        self.conn_browser_port
    }

    /// Rust source with one constant per setting, for `include!` in the firmware. Strings are
    /// written with `{:?}`, which escapes everything a Rust literal needs.
    pub fn to_rust_source(&self) -> String {
        let option = |value: &Option<String>| match value {
            Some(text) => format!("Some({text:?})"),
            None => "None".to_string(),
        };
        let servers: Vec<String> = self.ntp_servers.iter().map(|s| format!("{s:?}")).collect();
        format!(
            "// @generated by firmware/build.rs from the build configuration; never committed.\n\
             pub const WIFI_SSID: Option<&str> = {};\n\
             pub const WIFI_PASSWORD: Option<&str> = {};\n\
             pub const TZ: &str = {:?};\n\
             pub const NTP_SERVERS: &[&str] = &[{}];\n\
             pub const LOG_LEVEL: &str = {:?};\n\
             pub const TX_API_KEY: Option<&str> = {};\n\
             pub const TX_SERVICE_URL: Option<&str> = {};\n\
             pub const RELEASE_URL: Option<&str> = {};\n\
             pub const CONN_STALE_MINUTES: Option<u32> = {:?};\n\
             pub const CONN_BROWSER_PORT: Option<u16> = {:?};\n",
            option(&self.wifi_ssid),
            option(&self.wifi_password),
            self.tz.map_or("", ZoneName::as_str),
            servers.join(", "),
            self.log_level.as_str(),
            option(&self.tx_api_key.as_ref().map(|key| key.expose().clone())),
            option(&self.tx_service_url),
            option(&self.release_url),
            self.conn_stale_minutes,
            self.conn_browser_port,
        )
    }
}

/// What the pre-fill did with one setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrefillStep {
    /// The build configuration holds no value.
    NotConfigured,
    Copied,
    /// The store already holds a value (set on the page): left alone.
    Kept,
    /// The value or the store was not usable; nothing was written.
    Refused,
}

/// The outcome of [`prefill`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Prefill {
    pub network: PrefillStep,
    pub zone: PrefillStep,
    pub key: PrefillStep,
}

/// Developer pre-fill (the transcription key): copies
/// the build configuration's network, zone and API key into a store that holds none. A saved
/// value is never overwritten, so the page wins.
pub fn prefill(config: &BuildConfig, settings: &mut impl Settings) -> Prefill {
    Prefill {
        network: prefill_network(config, settings),
        zone: prefill_zone(config, settings),
        key: prefill_key(config, settings),
    }
}

fn prefill_key(config: &BuildConfig, settings: &mut impl Settings) -> PrefillStep {
    let Some(key) = config.tx_api_key() else {
        return PrefillStep::NotConfigured;
    };
    match settings.api_key() {
        Ok(None) if settings.set_api_key(key.clone()).is_ok() => PrefillStep::Copied,
        Ok(Some(_)) => PrefillStep::Kept,
        _ => PrefillStep::Refused,
    }
}

fn prefill_network(config: &BuildConfig, settings: &mut impl Settings) -> PrefillStep {
    let Some(ssid) = config.wifi_ssid() else {
        return PrefillStep::NotConfigured;
    };
    let Ok(mut networks) = settings.networks() else {
        return PrefillStep::Refused;
    };
    if !networks.is_empty() {
        return PrefillStep::Kept;
    }
    let Ok(input) = NetworkInput::parse(ssid, config.wifi_password().unwrap_or_default()) else {
        return PrefillStep::Refused;
    };
    if networks.save(input).is_err() || settings.set_networks(&networks).is_err() {
        return PrefillStep::Refused;
    }
    PrefillStep::Copied
}

fn prefill_zone(config: &BuildConfig, settings: &mut impl Settings) -> PrefillStep {
    let Some(zone) = config.tz() else {
        return PrefillStep::NotConfigured;
    };
    match settings.zone() {
        Ok(None) if settings.set_zone(zone).is_ok() => PrefillStep::Copied,
        Ok(Some(_)) => PrefillStep::Kept,
        _ => PrefillStep::Refused,
    }
}

enum Value {
    Text(String),
    List(Vec<String>),
}

struct Cursor<'a> {
    chars: std::iter::Peekable<std::str::Chars<'a>>,
}

impl Cursor<'_> {
    fn skip_spaces(&mut self) {
        while self.chars.next_if(|c| *c == ' ' || *c == '\t').is_some() {}
    }

    fn at_end_or_comment(&mut self) -> bool {
        self.skip_spaces();
        matches!(self.chars.peek(), None | Some('#'))
    }

    fn string(&mut self) -> Result<String, &'static str> {
        let quote = self.chars.next().ok_or("expected a string")?;
        let mut out = String::new();
        loop {
            match self.chars.next() {
                None => return Err("unterminated string"),
                Some(c) if c == quote => return Ok(out),
                Some('\\') if quote == '"' => match self.chars.next() {
                    Some('\\') => out.push('\\'),
                    Some('"') => out.push('"'),
                    Some('n') => out.push('\n'),
                    Some('r') => out.push('\r'),
                    Some('t') => out.push('\t'),
                    _ => {
                        return Err(
                            "unsupported escape in string (use \\\\, \\\", \\n, \\r or \\t)",
                        )
                    }
                },
                Some(c) => out.push(c),
            }
        }
    }

    fn value(&mut self) -> Result<Value, &'static str> {
        self.skip_spaces();
        match self.chars.peek() {
            Some('"') | Some('\'') => Ok(Value::Text(self.string()?)),
            Some('[') => {
                self.chars.next();
                let mut items = Vec::new();
                loop {
                    self.skip_spaces();
                    match self.chars.peek() {
                        Some(']') => {
                            self.chars.next();
                            return Ok(Value::List(items));
                        }
                        Some('"') | Some('\'') => {
                            items.push(self.string()?);
                            self.skip_spaces();
                            match self.chars.next() {
                                Some(',') => {}
                                Some(']') => return Ok(Value::List(items)),
                                _ => return Err("expected `,` or `]` in the list"),
                            }
                        }
                        _ => return Err("expected a string or `]` in the list"),
                    }
                }
            }
            _ => Err("expected a quoted string or a list of quoted strings"),
        }
    }
}

/// `Ok(None)` for blank and comment lines.
fn parse_line(raw: &str) -> Result<Option<(String, Value)>, &'static str> {
    let mut cursor = Cursor {
        chars: raw.trim_start_matches('\u{feff}').chars().peekable(),
    };
    if cursor.at_end_or_comment() {
        return Ok(None);
    }
    let mut key = String::new();
    while let Some(c) = cursor
        .chars
        .next_if(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
    {
        key.push(c);
    }
    if key.is_empty() {
        return Err("expected a key");
    }
    cursor.skip_spaces();
    if cursor.chars.next() != Some('=') {
        return Err("expected `=` after the key");
    }
    let value = cursor.value()?;
    if !cursor.at_end_or_comment() {
        return Err("unexpected text after the value");
    }
    Ok(Some((key, value)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SSID: &str = "HomeNet-7731";
    const PASSWORD: &str = "correct-horse-battery";

    fn full_file() -> String {
        format!(
            "# comment\nwifi_ssid = \"{SSID}\"\nwifi_password = \"{PASSWORD}\"\n\
             tz = \"Europe/Berlin\"  # Berlin\n\
             ntp_servers = [\"a.example.org\", 'b.example.org']\nlog_level = \"debug\"\n"
        )
    }

    #[test]
    fn empty_file_gives_the_defaults() {
        assert_eq!(BuildConfig::parse("").unwrap(), BuildConfig::default());
        assert_eq!(
            BuildConfig::parse("\n# only a comment\n\n").unwrap(),
            BuildConfig::default()
        );
        let defaults = BuildConfig::default();
        assert!(!defaults.has_credentials());
        assert_eq!(defaults.tz(), None);
        assert_eq!(defaults.ntp_servers().len(), 3);
        assert_eq!(defaults.log_level(), LogLevel::Info);
    }

    #[test]
    fn full_file_is_read() {
        let config = BuildConfig::parse(&full_file()).unwrap();
        assert_eq!(config.wifi_ssid(), Some(SSID));
        assert_eq!(config.wifi_password(), Some(PASSWORD));
        assert_eq!(config.tz().map(ZoneName::as_str), Some("Europe/Berlin"));
        assert_eq!(config.ntp_servers(), ["a.example.org", "b.example.org"]);
        assert_eq!(config.log_level(), LogLevel::Debug);
        assert!(config.has_credentials());
    }

    #[test]
    fn crlf_line_ends_and_a_byte_order_mark_are_accepted() {
        let text = format!("\u{feff}{}", full_file().replace('\n', "\r\n"));
        assert_eq!(BuildConfig::parse(&text).unwrap().wifi_ssid(), Some(SSID));
    }

    #[test]
    fn empty_ssid_means_no_sync_and_empty_password_an_open_network() {
        let none = BuildConfig::parse("wifi_ssid = \"\"\nwifi_password = \"\"\n").unwrap();
        assert!(!none.has_credentials());
        assert_eq!(none.wifi_password(), None);
        let open = BuildConfig::parse("wifi_ssid = \"Cafe\"\n").unwrap();
        assert!(open.has_credentials());
        assert_eq!(open.wifi_password(), None);
    }

    #[test]
    fn strings_keep_hash_signs_quotes_and_backslashes() {
        let text = "wifi_ssid = \"a#b\"\nwifi_password = \"pa\\\"ss\\\\word#1\"\n";
        let config = BuildConfig::parse(text).unwrap();
        assert_eq!(config.wifi_ssid(), Some("a#b"));
        assert_eq!(config.wifi_password(), Some("pa\"ss\\word#1"));
        let literal = BuildConfig::parse("wifi_password = 'C:\\pass\\word'\n").unwrap();
        assert_eq!(literal.wifi_password(), Some("C:\\pass\\word"));
    }

    #[test]
    fn debug_never_shows_the_ssid_or_the_password() {
        let config = BuildConfig::parse(&full_file()).unwrap();
        for text in [format!("{config:?}"), format!("{config:#?}")] {
            assert!(!text.contains(SSID), "{text}");
            assert!(!text.contains(PASSWORD), "{text}");
            assert!(text.contains("<redacted>"), "{text}");
            assert!(text.contains("Europe/Berlin"), "{text}");
        }
        let none = format!("{:?}", BuildConfig::default());
        assert!(none.contains("wifi_ssid: <none>"), "{none}");
    }

    #[test]
    fn errors_never_contain_configured_values() {
        let cases = [
            format!("wifi_password = \"{PASSWORD}\" extra\n"),
            "wifi_password = \"short\"\n".to_string(),
            format!("wifi_ssid = \"{}\"\n", "x".repeat(33)),
            format!("wifi_password = \"{}\"\n", "y".repeat(65)),
            format!("wifi_password = \"{PASSWORD}\\q\"\n"),
            format!("wifi_password = [\"{PASSWORD}\"]\n"),
            format!("tz = \"{PASSWORD}\"\n"),
            format!("log_level = \"{PASSWORD}\"\n"),
            format!("ntp_servers = [\"{PASSWORD} x\"]\n"),
            format!("wifi_password = \"{PASSWORD}\"\nwifi_password = \"{PASSWORD}\"\n"),
            format!("wifi_password = \"{PASSWORD}"),
        ];
        for text in cases {
            let err = BuildConfig::parse(&text).unwrap_err();
            let shown = format!("{err} / {err:?}");
            assert!(!shown.contains(PASSWORD), "{text:?} -> {shown}");
            assert!(
                !shown.contains("yyyy") && !shown.contains("xxxx"),
                "{shown}"
            );
        }
    }

    #[test]
    fn an_unknown_zone_names_the_line_and_an_alias_is_accepted() {
        let err = BuildConfig::parse("\ntz = \"Mars/Base\"\n").unwrap_err();
        assert_eq!(err.line, Some(2));
        let shown = err.to_string();
        assert!(
            shown.starts_with("line 2: `tz` is not a zone name"),
            "{shown}"
        );
        assert!(!shown.contains("Mars"), "{shown}");
        assert_eq!(err.kind, ConfigErrorKind::UnknownZone);
        let alias = BuildConfig::parse("tz = \"UTC\"\n").unwrap();
        assert_eq!(alias.tz().map(ZoneName::as_str), Some("Etc/UTC"));
    }

    #[test]
    fn syntax_and_key_errors_name_the_line() {
        let cases = [
            ("wifi_ssid \"x\"\n", 1, "expected `=`"),
            ("\n= \"x\"\n", 2, "expected a key"),
            ("wifi_ssid = x\n", 1, "expected a quoted string"),
            ("wifi_ssid = \"x\" y\n", 1, "unexpected text"),
            ("wifi_ssid = \"x\n", 1, "unterminated"),
            ("ntp_servers = [\"a\" \"b\"]\n", 1, "expected `,`"),
            ("ntp_servers = [\"a\"\n", 1, "expected `,`"),
            ("colour = \"red\"\n", 1, "unknown key `colour`"),
            (
                "log_level = \"info\"\nlog_level = \"warn\"\n",
                2,
                "set twice",
            ),
            ("wifi_ssid = [\"a\"]\n", 1, "must be a string"),
            ("ntp_servers = \"a\"\n", 1, "must be a list of strings"),
        ];
        for (text, line, fragment) in cases {
            let err = BuildConfig::parse(text).unwrap_err();
            assert_eq!(err.line, Some(line), "{text:?}");
            assert!(err.to_string().contains(fragment), "{text:?} -> {err}");
        }
    }

    #[test]
    fn values_are_range_checked() {
        let bad = [
            "wifi_password = \"1234567\"\n",
            "log_level = \"trace\"\n",
            "ntp_servers = []\n",
            "ntp_servers = [\"a.org\", \"b.org\", \"c.org\", \"d.org\"]\n",
            "ntp_servers = [\"bad host\"]\n",
            "ntp_servers = [\"\"]\n",
            "tz = \"Mars/Base\"\n",
        ];
        for text in bad {
            assert!(BuildConfig::parse(text).is_err(), "{text:?}");
        }
        assert!(BuildConfig::parse("wifi_password = \"12345678\"\n").is_ok());
        assert!(BuildConfig::parse(&format!("wifi_ssid = \"{}\"\n", "s".repeat(32))).is_ok());
    }

    #[test]
    fn generated_source_has_one_constant_per_setting() {
        let source = BuildConfig::parse(&full_file()).unwrap().to_rust_source();
        for expected in [
            "pub const WIFI_SSID: Option<&str> = Some(\"HomeNet-7731\");",
            "pub const WIFI_PASSWORD: Option<&str> = Some(\"correct-horse-battery\");",
            "pub const TZ: &str = \"Europe/Berlin\";",
            "pub const NTP_SERVERS: &[&str] = &[\"a.example.org\", \"b.example.org\"];",
            "pub const LOG_LEVEL: &str = \"debug\";",
        ] {
            assert!(source.contains(expected), "{expected}\n{source}");
        }
        let defaults = BuildConfig::default().to_rust_source();
        assert!(defaults.contains("WIFI_SSID: Option<&str> = None;"));
        assert!(defaults.contains("WIFI_PASSWORD: Option<&str> = None;"));
    }

    #[test]
    fn special_characters_survive_into_valid_rust_literals() {
        let config = BuildConfig::parse("wifi_password = \"pa\\\"ss\\\\wor\\nd\"\n").unwrap();
        assert!(config
            .to_rust_source()
            .contains("Some(\"pa\\\"ss\\\\wor\\nd\")"));
    }

    #[test]
    fn new_rebuilds_what_the_generated_constants_hold() {
        let parsed = BuildConfig::parse(&full_file()).unwrap();
        let servers: Vec<String> = parsed.ntp_servers().to_vec();
        let rebuilt = BuildConfig::new(
            parsed.wifi_ssid().unwrap_or_default(),
            parsed.wifi_password().unwrap_or_default(),
            parsed.tz().map_or("", ZoneName::as_str),
            &servers,
            parsed.log_level().as_str(),
        );
        assert_eq!(rebuilt, Ok(parsed));
        let err = BuildConfig::new("", "", "Mars/Base", &servers, "info").unwrap_err();
        assert_eq!(err.line, None);
    }

    const API_KEY: &str = "sk-test-0123456789abcdef";
    const SERVICE_URL: &str = "https://192.168.1.5:8443";

    fn tx_file() -> String {
        format!("tx_api_key = \"{API_KEY}\"\ntx_service_url = \"{SERVICE_URL}\"\n")
    }

    #[test]
    fn the_transcription_key_and_address_are_read_and_empty_means_none() {
        let config = BuildConfig::parse(&tx_file()).unwrap();
        assert_eq!(
            config.tx_api_key().map(|k| k.expose().as_str()),
            Some(API_KEY)
        );
        assert_eq!(config.tx_service_url(), Some(SERVICE_URL));
        let empty = BuildConfig::parse("tx_api_key = \"\"\ntx_service_url = \"\"\n").unwrap();
        assert_eq!(empty, BuildConfig::default());
        assert!(BuildConfig::default().tx_api_key().is_none());
        assert_eq!(BuildConfig::default().tx_service_url(), None);
    }

    #[test]
    fn the_key_and_address_are_range_checked() {
        let long = "k".repeat(crate::params::P_TX_KEY_MAX + 1);
        let longest = "k".repeat(crate::params::P_TX_KEY_MAX);
        let url_too_long = format!("https://{}", "h".repeat(TX_URL_MAX_BYTES));
        for bad in [
            format!("tx_api_key = \"{long}\"\n"),
            "tx_api_key = \"has space\"\n".to_string(),
            "tx_api_key = \"tab\\tkey\"\n".to_string(),
            "tx_api_key = \"schlüssel\"\n".to_string(),
            "tx_service_url = \"http://192.168.1.5:8080\"\n".to_string(),
            "tx_service_url = \"https://\"\n".to_string(),
            "tx_service_url = \"https://a b\"\n".to_string(),
            format!("tx_service_url = \"{url_too_long}\"\n"),
            "tx_api_key = [\"sk-x\"]\n".to_string(),
        ] {
            assert!(BuildConfig::parse(&bad).is_err(), "{bad:?}");
        }
        assert!(BuildConfig::parse(&format!("tx_api_key = \"{longest}\"\n")).is_ok());
    }

    #[test]
    fn the_release_address_is_an_https_address_and_reaches_the_firmware() {
        let config = BuildConfig::parse(&format!("release_url = \"{SERVICE_URL}\"\n")).unwrap();
        assert_eq!(config.release_url(), Some(SERVICE_URL));
        assert!(config.to_rust_source().contains(&format!(
            "pub const RELEASE_URL: Option<&str> = Some(\"{SERVICE_URL}\");"
        )));
        assert!(!format!("{config:?}").contains("192.168"));
        let rebuilt = BuildConfig::default()
            .with_release_url(SERVICE_URL)
            .unwrap();
        assert_eq!(rebuilt.release_url(), Some(SERVICE_URL));
        assert_eq!(BuildConfig::default().release_url(), None);
        assert!(BuildConfig::default()
            .to_rust_source()
            .contains("RELEASE_URL: Option<&str> = None;"));
        for bad in ["http://192.168.1.5:8444", "https://", "https://a b"] {
            assert!(
                BuildConfig::parse(&format!("release_url = \"{bad}\"\n")).is_err(),
                "{bad}"
            );
            assert!(
                BuildConfig::default().with_release_url(bad).is_err(),
                "{bad}"
            );
        }
        let empty = BuildConfig::parse("release_url = \"\"\n").unwrap();
        assert_eq!(empty, BuildConfig::default());
    }

    #[test]
    fn the_connector_stale_time_can_only_be_shorter_than_the_parameter() {
        let config = BuildConfig::parse("conn_stale_minutes = \"10\"\n").unwrap();
        assert_eq!(config.conn_stale(), Some(crate::time::Millis::new(600_000)));
        assert!(config
            .to_rust_source()
            .contains("CONN_STALE_MINUTES: Option<u32> = Some(10);"));
        assert_eq!(BuildConfig::default().conn_stale(), None);
        assert!(BuildConfig::default()
            .to_rust_source()
            .contains("CONN_STALE_MINUTES: Option<u32> = None;"));
        let rebuilt = BuildConfig::default().with_conn_stale_minutes(10).unwrap();
        assert_eq!(rebuilt, config);
        assert_eq!(
            BuildConfig::default().with_conn_stale_minutes(0).unwrap(),
            BuildConfig::default()
        );
        let longest = crate::params::P_CONN_STALE.get() / 60_000;
        for bad in [
            "0",
            "-5",
            "ten",
            "1.5",
            &longest.to_string(),
            &(longest + 1).to_string(),
        ] {
            assert!(
                BuildConfig::parse(&format!("conn_stale_minutes = \"{bad}\"\n")).is_err(),
                "{bad}"
            );
        }
        assert!(BuildConfig::default()
            .with_conn_stale_minutes(u32::try_from(longest).unwrap())
            .is_err());
        assert!(BuildConfig::parse("conn_stale_minutes = \"\"\n")
            .is_ok_and(|c| c == BuildConfig::default()));
    }

    #[test]
    fn debug_and_errors_never_show_the_key_or_the_address() {
        let config = BuildConfig::parse(&tx_file()).unwrap();
        for text in [format!("{config:?}"), format!("{config:#?}")] {
            assert!(
                !text.contains(API_KEY) && !text.contains("0123456789"),
                "{text}"
            );
            assert!(!text.contains("192.168"), "{text}");
            assert!(text.contains("tx_api_key: <redacted>"), "{text}");
        }
        for text in [
            format!("tx_api_key = \"{API_KEY} extra\"\n"),
            format!("tx_api_key = \"{API_KEY} \"\n"),
            format!("tx_api_key = \"{API_KEY}\\q\"\n"),
            format!("tx_api_key = \"{}\"\n", "k".repeat(300)),
            format!("tx_service_url = \"{SERVICE_URL} x\"\n"),
            format!("tx_service_url = \"http://{SERVICE_URL}\"\n"),
        ] {
            let err = BuildConfig::parse(&text).unwrap_err();
            let shown = format!("{err} / {err:?}");
            assert!(
                !shown.contains(API_KEY) && !shown.contains("192.168"),
                "{shown}"
            );
            assert!(!shown.contains("kkkk"), "{shown}");
        }
    }

    #[test]
    fn the_generated_source_holds_the_key_and_address_and_the_defaults_none() {
        let source = BuildConfig::parse(&tx_file()).unwrap().to_rust_source();
        assert!(source.contains(&format!(
            "pub const TX_API_KEY: Option<&str> = Some(\"{API_KEY}\");"
        )));
        assert!(source.contains(&format!(
            "pub const TX_SERVICE_URL: Option<&str> = Some(\"{SERVICE_URL}\");"
        )));
        let defaults = BuildConfig::default().to_rust_source();
        assert!(defaults.contains("TX_API_KEY: Option<&str> = None;"));
        assert!(defaults.contains("TX_SERVICE_URL: Option<&str> = None;"));
        assert!(!defaults.contains("sk-"));
    }

    #[test]
    fn with_transcription_rebuilds_what_the_generated_constants_hold() {
        let parsed = BuildConfig::parse(&format!("{}{}", full_file(), tx_file())).unwrap();
        let servers: Vec<String> = parsed.ntp_servers().to_vec();
        let rebuilt = BuildConfig::new(
            parsed.wifi_ssid().unwrap_or_default(),
            parsed.wifi_password().unwrap_or_default(),
            parsed.tz().map_or("", ZoneName::as_str),
            &servers,
            parsed.log_level().as_str(),
        )
        .and_then(|config| config.with_transcription(API_KEY, SERVICE_URL));
        assert_eq!(rebuilt, Ok(parsed));
        let err = BuildConfig::default()
            .with_transcription("has space", "")
            .unwrap_err();
        assert_eq!(err.line, None);
        assert!(!err.to_string().contains("has space"));
    }

    #[derive(Default)]
    struct Store {
        networks: crate::settings::Networks,
        zone: Option<ZoneName>,
        key: Option<Secret<String>>,
        writes: usize,
        broken: bool,
    }

    impl Settings for Store {
        fn api_key(&mut self) -> Result<Option<Secret<String>>, crate::SettingsError> {
            if self.broken {
                return Err(crate::SettingsError::Storage);
            }
            Ok(self.key.clone())
        }
        fn set_api_key(&mut self, key: Secret<String>) -> Result<(), crate::SettingsError> {
            self.writes += 1;
            self.key = Some(key);
            Ok(())
        }

        fn volume(&mut self) -> Result<Option<u8>, crate::SettingsError> {
            Ok(None)
        }
        fn set_volume(&mut self, _: u8) -> Result<(), crate::SettingsError> {
            Ok(())
        }
        fn last_sync_failure(&mut self) -> Result<Option<u64>, crate::SettingsError> {
            Ok(None)
        }
        fn set_last_sync_failure(&mut self, _: u64) -> Result<(), crate::SettingsError> {
            Ok(())
        }
        fn networks(&mut self) -> Result<crate::settings::Networks, crate::SettingsError> {
            Ok(self.networks.clone())
        }
        fn set_networks(
            &mut self,
            networks: &crate::settings::Networks,
        ) -> Result<(), crate::SettingsError> {
            if self.broken {
                return Err(crate::SettingsError::Storage);
            }
            self.writes += 1;
            self.networks = networks.clone();
            Ok(())
        }
        fn zone(&mut self) -> Result<Option<ZoneName>, crate::SettingsError> {
            Ok(self.zone)
        }
        fn set_zone(&mut self, zone: ZoneName) -> Result<(), crate::SettingsError> {
            self.writes += 1;
            self.zone = Some(zone);
            Ok(())
        }

        fn ui_settings(&mut self) -> Result<crate::settings::UiSettings, crate::SettingsError> {
            Ok(crate::settings::UiSettings::DEFAULT)
        }

        fn set_ui_settings(
            &mut self,
            _: &crate::settings::SettingsChange,
        ) -> Result<(), crate::SettingsError> {
            Ok(())
        }
    }

    #[test]
    fn prefill_copies_into_an_empty_store() {
        let config = BuildConfig::parse(&full_file()).unwrap();
        let mut store = Store::default();
        let done = prefill(&config, &mut store);
        assert_eq!(done.network, PrefillStep::Copied);
        assert_eq!(done.zone, PrefillStep::Copied);
        assert_eq!(store.networks.len(), 1);
        assert_eq!(store.networks.at(0).unwrap().ssid.as_str(), SSID);
        assert_eq!(store.zone.map(ZoneName::as_str), Some("Europe/Berlin"));
    }

    #[test]
    fn prefill_never_overwrites_what_is_saved() {
        let config = BuildConfig::parse(&full_file()).unwrap();
        let mut store = Store::default();
        let other = NetworkInput::parse("Other", "otherpass1").unwrap();
        store.networks.save(other).unwrap();
        store.zone = Some(ZoneName::parse("Asia/Tokyo").unwrap());
        let done = prefill(&config, &mut store);
        assert_eq!(done.network, PrefillStep::Kept);
        assert_eq!(done.zone, PrefillStep::Kept);
        assert_eq!(store.writes, 0);
        assert_eq!(store.networks.len(), 1);
        assert_eq!(store.zone.map(ZoneName::as_str), Some("Asia/Tokyo"));
    }

    #[test]
    fn prefill_copies_the_key_into_an_empty_store_and_a_stored_key_wins() {
        let config = BuildConfig::parse(&tx_file()).unwrap();
        let mut store = Store::default();
        assert_eq!(prefill(&config, &mut store).key, PrefillStep::Copied);
        assert_eq!(
            store.key.as_ref().map(|k| k.expose().as_str()),
            Some(API_KEY)
        );
        assert_eq!(store.writes, 1);
        assert_eq!(
            prefill(&config, &mut store).key,
            PrefillStep::Kept,
            "second boot"
        );
        assert_eq!(store.writes, 1);

        let mut saved = Store {
            key: Some(Secret::new("sk-from-the-page".to_string())),
            ..Store::default()
        };
        assert_eq!(prefill(&config, &mut saved).key, PrefillStep::Kept);
        assert_eq!(saved.writes, 0);
        assert_eq!(
            saved.key.as_ref().map(|k| k.expose().as_str()),
            Some("sk-from-the-page")
        );

        let mut broken = Store {
            broken: true,
            ..Store::default()
        };
        assert_eq!(prefill(&config, &mut broken).key, PrefillStep::Refused);
        assert_eq!(broken.writes, 0);
    }

    #[test]
    fn prefill_without_values_or_with_unusable_ones_writes_nothing() {
        let mut store = Store::default();
        let done = prefill(&BuildConfig::default(), &mut store);
        assert_eq!(done.network, PrefillStep::NotConfigured);
        assert_eq!(done.zone, PrefillStep::NotConfigured);
        assert_eq!(done.key, PrefillStep::NotConfigured);
        assert_eq!(store.writes, 0);

        let non_ascii = BuildConfig::parse("wifi_ssid = \"Home\"\nwifi_password = \"pässword1\"\n");
        let done = prefill(&non_ascii.unwrap(), &mut store);
        assert_eq!(done.network, PrefillStep::Refused);
        assert!(store.networks.is_empty());

        store.broken = true;
        let config = BuildConfig::parse(&full_file()).unwrap();
        assert_eq!(prefill(&config, &mut store).network, PrefillStep::Refused);
        assert!(store.networks.is_empty());
    }
}
