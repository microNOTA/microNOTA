// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! GitHub's `releases` answer, read in pieces: of each release only the tag, name, draft and
//! pre-release flags, published time, `html_url` and the two assets `manifest.json` and `FIRMWARE.BIN` (url, size) are kept, at most
//! `MAX_KEPT` releases. A draft, a release without both assets, without a valid tag or with a URL that is not `https` is skipped.

use super::json::{Event, JsonError, Tokenizer};
use crate::time::UnixSecs;
use crate::tz::days_from_civil;
use crate::update::version::Version;

/// The most releases kept (a look asks for `per_page=10`; some room for a longer answer).
pub const MAX_KEPT: usize = 32;
/// The most bytes of one answer read (the release notes are the bulk of it, and are dropped).
pub const MAX_LIST_BYTES: usize = 512 * 1024;
/// The largest `manifest.json` asset worth fetching.
pub const MAX_MANIFEST_BYTES: u64 = 64 * 1024;
/// The release name longer than this is dropped (the page shows the tag then).
pub const MAX_NAME: usize = 128;
/// The asset names of a release the device uses.
pub const MANIFEST_ASSET: &str = "manifest.json";
pub const FIRMWARE_ASSET: &str = "FIRMWARE.BIN";

/// A release file: where to fetch it and how big GitHub says it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asset {
    pub url: String,
    pub size: u64,
}

/// A published release that carries the release files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub tag: String,
    pub version: Version,
    pub name: Option<String>,
    pub prerelease: bool,
    pub published: Option<UnixSecs>,
    /// The release's notes on GitHub.
    pub notes_url: Option<String>,
    pub manifest: Asset,
    pub firmware: Asset,
}

/// Why the answer is no release list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListError {
    Json(JsonError),
    /// Valid JSON that is not an array (GitHub's error answers are objects).
    NotAList,
}

impl From<JsonError> for ListError {
    fn from(e: JsonError) -> ListError {
        ListError::Json(e)
    }
}

/// Reads one answer: `feed` its pieces in order, then `finish`.
pub struct ListReader {
    tok: Tokenizer,
    fold: Fold,
}

impl Default for ListReader {
    fn default() -> ListReader {
        ListReader::new()
    }
}

impl ListReader {
    pub fn new() -> ListReader {
        ListReader {
            tok: Tokenizer::new(MAX_LIST_BYTES),
            fold: Fold::default(),
        }
    }

    pub fn feed(&mut self, chunk: &[u8]) -> Result<(), ListError> {
        let fold = &mut self.fold;
        Ok(self.tok.feed(chunk, &mut |ev| fold.on(ev))?)
    }

    pub fn finish(mut self) -> Result<Vec<Release>, ListError> {
        let fold = &mut self.fold;
        self.tok.finish(&mut |ev| fold.on(ev))?;
        if self.fold.listed && !self.fold.not_list {
            Ok(self.fold.kept)
        } else {
            Err(ListError::NotAList)
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Rk {
    #[default]
    Other,
    Tag,
    Name,
    Draft,
    Prerelease,
    Published,
    Html,
    Assets,
}

impl Rk {
    fn of(key: Option<&str>) -> Rk {
        match key {
            Some("tag_name") => Rk::Tag,
            Some("name") => Rk::Name,
            Some("draft") => Rk::Draft,
            Some("prerelease") => Rk::Prerelease,
            Some("published_at") => Rk::Published,
            Some("html_url") => Rk::Html,
            Some("assets") => Rk::Assets,
            _ => Rk::Other,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Ak {
    #[default]
    Other,
    Name,
    Url,
    Size,
    State,
}

impl Ak {
    fn of(key: Option<&str>) -> Ak {
        match key {
            Some("name") => Ak::Name,
            Some("browser_download_url") => Ak::Url,
            Some("size") => Ak::Size,
            Some("state") => Ak::State,
            _ => Ak::Other,
        }
    }
}

enum Val<'a> {
    Str(Option<&'a str>),
    Num(Option<u64>),
    Bool(bool),
    Null,
}

#[derive(Default)]
struct Cur {
    tag: Option<String>,
    name: Option<String>,
    draft: Option<bool>,
    prerelease: Option<bool>,
    published: Option<UnixSecs>,
    html: Option<String>,
    manifest: Option<Asset>,
    firmware: Option<Asset>,
}

#[derive(Default)]
struct CurAsset {
    name: Option<String>,
    url: Option<String>,
    size: Option<u64>,
    state: Option<String>,
}

/// The events folded into releases; `depth` counts open containers (the list 1, a release 2, its `assets` 3, an asset 4).
#[derive(Default)]
struct Fold {
    depth: usize,
    rk: Rk,
    ak: Ak,
    in_assets: bool,
    in_asset: bool,
    listed: bool,
    not_list: bool,
    cur: Cur,
    asset: CurAsset,
    kept: Vec<Release>,
}

impl Fold {
    fn on(&mut self, ev: Event<'_>) {
        match ev {
            Event::ArrStart => {
                if self.depth == 0 {
                    self.listed = true;
                } else if self.depth == 2 && self.rk == Rk::Assets {
                    self.in_assets = true;
                }
                self.depth += 1;
            }
            Event::ObjStart => {
                match self.depth {
                    0 => self.not_list = true,
                    1 => {
                        self.cur = Cur::default();
                        self.rk = Rk::Other;
                    }
                    3 if self.in_assets => {
                        self.in_asset = true;
                        self.asset = CurAsset::default();
                        self.ak = Ak::Other;
                    }
                    _ => {}
                }
                self.depth += 1;
            }
            Event::ArrEnd => {
                self.depth = self.depth.saturating_sub(1);
                if self.depth == 2 {
                    self.in_assets = false;
                }
            }
            Event::ObjEnd => {
                self.depth = self.depth.saturating_sub(1);
                match self.depth {
                    3 if self.in_asset => self.end_asset(),
                    1 => self.end_release(),
                    _ => {}
                }
            }
            Event::Key(key) => match self.depth {
                2 => self.rk = Rk::of(key),
                4 if self.in_asset => self.ak = Ak::of(key),
                _ => {}
            },
            Event::Str(s) => self.scalar(Val::Str(s)),
            Event::Num(n) => self.scalar(Val::Num(n)),
            Event::Bool(b) => self.scalar(Val::Bool(b)),
            Event::Null => self.scalar(Val::Null),
        }
    }

    fn scalar(&mut self, v: Val<'_>) {
        match (self.depth, self.in_asset) {
            (0, _) => self.not_list = true,
            (2, _) => self.release_field(v),
            (4, true) => self.asset_field(v),
            _ => {}
        }
    }

    fn release_field(&mut self, v: Val<'_>) {
        let cur = &mut self.cur;
        match (self.rk, v) {
            (Rk::Tag, Val::Str(Some(s))) => cur.tag = Some(s.to_owned()),
            (Rk::Name, Val::Str(Some(s))) if s.len() <= MAX_NAME => cur.name = Some(s.to_owned()),
            (Rk::Draft, Val::Bool(b)) => cur.draft = Some(b),
            (Rk::Prerelease, Val::Bool(b)) => cur.prerelease = Some(b),
            (Rk::Published, Val::Str(Some(s))) => cur.published = parse_time(s),
            (Rk::Html, Val::Str(Some(s))) if https_url(s) => cur.html = Some(s.to_owned()),
            _ => {}
        }
    }

    fn asset_field(&mut self, v: Val<'_>) {
        let a = &mut self.asset;
        match (self.ak, v) {
            (Ak::Name, Val::Str(Some(s))) => a.name = Some(s.to_owned()),
            (Ak::Url, Val::Str(Some(s))) if https_url(s) => a.url = Some(s.to_owned()),
            (Ak::Size, Val::Num(Some(n))) => a.size = Some(n),
            (Ak::State, Val::Str(Some(s))) => a.state = Some(s.to_owned()),
            _ => {}
        }
    }

    fn end_asset(&mut self) {
        self.in_asset = false;
        let a = std::mem::take(&mut self.asset);
        if a.state.as_deref().is_some_and(|s| s != "uploaded") {
            return;
        }
        let (Some(name), Some(url), Some(size)) = (a.name, a.url, a.size) else {
            return;
        };
        let slot = match name.as_str() {
            MANIFEST_ASSET => &mut self.cur.manifest,
            FIRMWARE_ASSET => &mut self.cur.firmware,
            _ => return,
        };
        slot.get_or_insert(Asset { url, size });
    }

    fn end_release(&mut self) {
        let cur = std::mem::take(&mut self.cur);
        if self.kept.len() >= MAX_KEPT || cur.draft != Some(false) {
            return;
        }
        let (Some(tag), Some(prerelease), Some(manifest), Some(firmware)) =
            (cur.tag, cur.prerelease, cur.manifest, cur.firmware)
        else {
            return;
        };
        let Ok(version) = Version::parse_tag(&tag) else {
            return;
        };
        if manifest.size == 0 || manifest.size > MAX_MANIFEST_BYTES || firmware.size == 0 {
            return;
        }
        self.kept.push(Release {
            tag,
            version,
            name: cur.name,
            prerelease,
            published: cur.published,
            notes_url: cur.html,
            manifest,
            firmware,
        });
    }
}

/// `https://` and then visible ASCII only, without the characters that end an attribute or a tag.
fn https_url(url: &str) -> bool {
    url.len() > "https://".len()
        && url.starts_with("https://")
        && url
            .bytes()
            .all(|b| b.is_ascii_graphic() && !b"\"'<>\\`".contains(&b))
}

/// `YYYY-MM-DDTHH:MM:SSZ`, a real date and time; anything else is no time (the release still counts).
fn parse_time(text: &str) -> Option<UnixSecs> {
    let b = text.as_bytes();
    if b.len() != 20 || b[4] != b'-' || b[7] != b'-' || b[10] != b'T' || b[13] != b':' {
        return None;
    }
    if b[16] != b':' || b[19] != b'Z' {
        return None;
    }
    let num = |from: usize, to: usize| -> Option<i64> {
        let part = &b[from..to];
        part.iter()
            .all(u8::is_ascii_digit)
            .then(|| part.iter().fold(0, |n, d| n * 10 + i64::from(d - b'0')))
    };
    let (year, month, day) = (num(0, 4)?, num(5, 7)?, num(8, 10)?);
    let (hour, minute, second) = (num(11, 13)?, num(14, 16)?, num(17, 19)?);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    if hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let first = days_from_civil(year, month as u8, 1);
    let next = if month == 12 {
        days_from_civil(year + 1, 1, 1)
    } else {
        days_from_civil(year, month as u8 + 1, 1)
    };
    if day > next - first {
        return None;
    }
    let days = first + day - 1;
    Some(UnixSecs::new(
        days * 86_400 + hour * 3600 + minute * 60 + second,
    ))
}
