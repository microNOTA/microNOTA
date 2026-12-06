// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Semantic versions and their order: `major.minor.patch[-pre-release][+build]`, a pre-release is older
//! than its release, identifiers compare as semver 2.0.0 §11 says. Build metadata is checked and dropped, so equal precedence is
//! equality and the order is total. Parsing text from outside (a tag, an image's version string) returns an error, never panics.

use std::cmp::Ordering;
use std::fmt;

/// The longest version text accepted (an image's field is 32 bytes; a tag is a little longer).
pub const MAX_LEN: usize = 64;

/// Why a text is no version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VersionError {
    /// Empty or longer than `MAX_LEN`.
    Length,
    /// Not `number.number.number`, a number with a leading zero, or one that does not fit.
    Core,
    /// A pre-release identifier that is empty, has a character outside `[0-9A-Za-z-]`, or is a number with a leading zero.
    PreRelease,
    /// Build metadata that is empty or has a character outside `[0-9A-Za-z-.]`.
    Build,
}

/// One dot-separated pre-release identifier: numbers sort below words (semver §11.4).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Ident {
    Num(u64),
    Word(String),
}

/// A version; `Ord` is the semver precedence.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Version {
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
    pre: Vec<Ident>,
}

impl Version {
    pub fn new(major: u32, minor: u32, patch: u32) -> Version {
        Version {
            major,
            minor,
            patch,
            pre: Vec::new(),
        }
    }

    /// Parses `1.2.3`, `1.2.3-rc.1`, `1.2.3+build`.
    pub fn parse(text: &str) -> Result<Version, VersionError> {
        if text.is_empty() || text.len() > MAX_LEN {
            return Err(VersionError::Length);
        }
        let (rest, build) = match text.split_once('+') {
            Some((rest, build)) => (rest, Some(build)),
            None => (text, None),
        };
        if let Some(build) = build {
            if !build
                .split('.')
                .all(|part| !part.is_empty() && part.bytes().all(is_ident_byte))
            {
                return Err(VersionError::Build);
            }
        }
        let (core, pre) = match rest.split_once('-') {
            Some((core, pre)) => (core, Some(pre)),
            None => (rest, None),
        };
        let mut numbers = core.split('.');
        let (major, minor, patch) = match (
            numbers.next(),
            numbers.next(),
            numbers.next(),
            numbers.next(),
        ) {
            (Some(a), Some(b), Some(c), None) => (number(a)?, number(b)?, number(c)?),
            _ => return Err(VersionError::Core),
        };
        let pre = match pre {
            Some(pre) => pre.split('.').map(ident).collect::<Result<Vec<_>, _>>()?,
            None => Vec::new(),
        };
        Ok(Version {
            major,
            minor,
            patch,
            pre,
        })
    }

    /// A release tag: `v0.1.0` or `0.1.0`.
    pub fn parse_tag(tag: &str) -> Result<Version, VersionError> {
        Version::parse(tag.strip_prefix('v').unwrap_or(tag))
    }

    pub fn is_prerelease(&self) -> bool {
        !self.pre.is_empty()
    }
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'-'
}

fn number(text: &str) -> Result<u32, VersionError> {
    if text.is_empty()
        || !text.bytes().all(|b| b.is_ascii_digit())
        || (text.len() > 1 && text.starts_with('0'))
    {
        return Err(VersionError::Core);
    }
    text.parse().map_err(|_| VersionError::Core)
}

fn ident(text: &str) -> Result<Ident, VersionError> {
    if text.is_empty() || !text.bytes().all(is_ident_byte) {
        return Err(VersionError::PreRelease);
    }
    if text.bytes().all(|b| b.is_ascii_digit()) {
        if text.len() > 1 && text.starts_with('0') {
            return Err(VersionError::PreRelease);
        }
        return text
            .parse()
            .map(Ident::Num)
            .map_err(|_| VersionError::PreRelease);
    }
    Ok(Ident::Word(text.to_owned()))
}

impl Ord for Version {
    fn cmp(&self, other: &Version) -> Ordering {
        let core =
            (self.major, self.minor, self.patch).cmp(&(other.major, other.minor, other.patch));
        core.then_with(|| match (self.pre.is_empty(), other.pre.is_empty()) {
            (true, true) => Ordering::Equal,
            (true, false) => Ordering::Greater,
            (false, true) => Ordering::Less,
            (false, false) => self.pre.cmp(&other.pre),
        })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Version) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for Ident {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Ident::Num(n) => write!(f, "{n}"),
            Ident::Word(w) => f.write_str(w),
        }
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        for (i, part) in self.pre.iter().enumerate() {
            write!(f, "{}{part}", if i == 0 { '-' } else { '.' })?;
        }
        Ok(())
    }
}

impl std::str::FromStr for Version {
    type Err = VersionError;

    fn from_str(text: &str) -> Result<Version, VersionError> {
        Version::parse(text)
    }
}
