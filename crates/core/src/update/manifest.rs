// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Manifest format 2, the offer and the page's list: `releases` reads
//! GitHub's list, `json` is the bounded tokenizer under both readers; `ManifestReader` takes only `format`, `version`, `board`, `chip` and
//! `ota` (a manifest without them is an error, so ignored); `offer` picks the newest release of the channel that is newer than the
//! running version, not failed and fits (`Manifest::fit`); `page_list` is the newest `P_UPD_LIST` with downgrades marked. No state:
//! the channel is an argument, so a new one applies at the next look.

pub mod json;
pub mod releases;

use self::json::{Event, JsonError, Tokenizer};
use self::releases::{Release, FIRMWARE_ASSET};
use crate::params::{UpdateChannel, K_BOARD_ID, P_UPD_LIST};
use crate::update::version::Version;

/// The manifest's `chip` for this board.
pub const CHIP: &str = "esp32s3";
/// The manifest format this reader takes.
pub const FORMAT: u64 = 2;
/// The most bytes of a manifest read (it lists the parts and the debug files too).
pub const MAX_MANIFEST_READ: usize = 64 * 1024;

/// What the device keeps of `ota`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ota {
    pub size: u64,
    pub sha256: [u8; 32],
    pub data_generation: u32,
    pub min_updater: u32,
}

/// What the device keeps of a manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    pub version: Version,
    pub board: String,
    pub chip: String,
    pub ota: Ota,
}

/// Why a manifest is ignored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManifestError {
    Json(JsonError),
    /// Valid JSON that is not an object.
    Shape,
    /// This field is missing, of the wrong type or has a value the device cannot use.
    Field(&'static str),
}

impl From<JsonError> for ManifestError {
    fn from(e: JsonError) -> ManifestError {
        ManifestError::Json(e)
    }
}

/// Reads one `manifest.json`: `feed` its pieces in order, then `finish`.
pub struct ManifestReader {
    tok: Tokenizer,
    fold: Fold,
}

impl Default for ManifestReader {
    fn default() -> ManifestReader {
        ManifestReader::new()
    }
}

impl ManifestReader {
    pub fn new() -> ManifestReader {
        ManifestReader {
            tok: Tokenizer::new(MAX_MANIFEST_READ),
            fold: Fold::default(),
        }
    }

    pub fn feed(&mut self, chunk: &[u8]) -> Result<(), ManifestError> {
        let fold = &mut self.fold;
        Ok(self.tok.feed(chunk, &mut |ev| fold.on(ev))?)
    }

    pub fn finish(mut self) -> Result<Manifest, ManifestError> {
        let fold = &mut self.fold;
        self.tok.finish(&mut |ev| fold.on(ev))?;
        self.fold.build()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Key {
    #[default]
    Other,
    Format,
    Version,
    Board,
    Chip,
    Ota,
    File,
    Size,
    Sha256,
    DataGeneration,
    MinUpdater,
}

impl Key {
    fn of(key: Option<&str>) -> Key {
        match key {
            Some("format") => Key::Format,
            Some("version") => Key::Version,
            Some("board") => Key::Board,
            Some("chip") => Key::Chip,
            Some("ota") => Key::Ota,
            Some("file") => Key::File,
            Some("size") => Key::Size,
            Some("sha256") => Key::Sha256,
            Some("data_generation") => Key::DataGeneration,
            Some("min_updater") => Key::MinUpdater,
            _ => Key::Other,
        }
    }
}

/// Events folded into the fields; `depth` 1 is the manifest, 2 the `ota` object.
#[derive(Default)]
struct Fold {
    depth: usize,
    key: Key,
    in_ota: bool,
    seen_object: bool,
    not_object: bool,
    format: Option<u64>,
    version: Option<String>,
    board: Option<String>,
    chip: Option<String>,
    file: Option<String>,
    size: Option<u64>,
    sha256: Option<String>,
    data_generation: Option<u64>,
    min_updater: Option<u64>,
}

impl Fold {
    fn on(&mut self, ev: Event<'_>) {
        match ev {
            Event::ObjStart => {
                if self.depth == 0 {
                    self.seen_object = true;
                } else if self.depth == 1 && self.key == Key::Ota {
                    self.in_ota = true;
                }
                self.depth += 1;
            }
            Event::ArrStart => {
                self.not_object |= self.depth == 0;
                self.depth += 1;
            }
            Event::ObjEnd | Event::ArrEnd => {
                self.depth = self.depth.saturating_sub(1);
                if self.depth == 1 {
                    self.in_ota = false;
                }
            }
            Event::Key(key) => {
                if self.depth == 1 || (self.depth == 2 && self.in_ota) {
                    self.key = Key::of(key);
                }
            }
            Event::Str(s) => self.scalar(s, None),
            Event::Num(n) => self.scalar(None, n),
            Event::Bool(_) | Event::Null => self.scalar(None, None),
        }
    }

    fn scalar(&mut self, text: Option<&str>, num: Option<u64>) {
        self.not_object |= self.depth == 0;
        let text = text.map(str::to_owned);
        match (self.depth, self.in_ota, self.key) {
            (1, _, Key::Format) => self.format = num,
            (1, _, Key::Version) => self.version = text,
            (1, _, Key::Board) => self.board = text,
            (1, _, Key::Chip) => self.chip = text,
            (2, true, Key::File) => self.file = text,
            (2, true, Key::Size) => self.size = num,
            (2, true, Key::Sha256) => self.sha256 = text,
            (2, true, Key::DataGeneration) => self.data_generation = num,
            (2, true, Key::MinUpdater) => self.min_updater = num,
            _ => {}
        }
    }

    fn build(self) -> Result<Manifest, ManifestError> {
        if !self.seen_object || self.not_object {
            return Err(ManifestError::Shape);
        }
        let field = ManifestError::Field;
        if self.format != Some(FORMAT) {
            return Err(field("format"));
        }
        let version = self
            .version
            .and_then(|v| Version::parse(&v).ok())
            .ok_or(field("version"))?;
        let board = self.board.filter(|b| !b.is_empty()).ok_or(field("board"))?;
        let chip = self.chip.filter(|c| !c.is_empty()).ok_or(field("chip"))?;
        if self.file.as_deref() != Some(FIRMWARE_ASSET) {
            return Err(field("ota.file"));
        }
        let size = self.size.filter(|s| *s > 0).ok_or(field("ota.size"))?;
        let sha256 = self
            .sha256
            .as_deref()
            .and_then(hex32)
            .ok_or(field("ota.sha256"))?;
        let data_generation = self
            .data_generation
            .and_then(|n| u32::try_from(n).ok())
            .ok_or(field("ota.data_generation"))?;
        let min_updater = self
            .min_updater
            .and_then(|n| u32::try_from(n).ok())
            .ok_or(field("ota.min_updater"))?;
        Ok(Manifest {
            version,
            board,
            chip,
            ota: Ota {
                size,
                sha256,
                data_generation,
                min_updater,
            },
        })
    }
}

fn hex32(text: &str) -> Option<[u8; 32]> {
    if text.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (byte, pair) in out.iter_mut().zip(text.as_bytes().chunks(2)) {
        let hi = (pair[0] as char).to_digit(16)?;
        let lo = (pair[1] as char).to_digit(16)?;
        *byte = (hi << 4 | lo) as u8;
    }
    Some(out)
}

/// What the running device is, for `Manifest::fit`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Device<'a> {
    pub board: &'a str,
    pub chip: &'a str,
    /// B's version, read from its image (`K_UPDATER_VERSION` of the B on the flash).
    pub updater: u32,
    /// `upd.gen`: the highest data generation this device has run.
    pub data_gen: u32,
}

impl Device<'static> {
    pub fn this(updater: u32, data_gen: u32) -> Device<'static> {
        Device {
            board: K_BOARD_ID,
            chip: CHIP,
            updater,
            data_gen,
        }
    }
}

/// Why a release cannot be installed on this device; the page says it in plain words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// The manifest is not the release's (another version, another size than GitHub's asset).
    Inconsistent,
    Board,
    Chip,
    /// It needs a newer B than the device has: a USB install is needed.
    UpdaterTooOld,
    /// It cannot read the device's data.
    DataGeneration,
}

impl Manifest {
    /// Whether `release` (this manifest's) installs on `device`; the first reason that fails.
    pub fn fit(&self, release: &Release, device: &Device<'_>) -> Result<(), Refusal> {
        if self.version != release.version || self.ota.size != release.firmware.size {
            Err(Refusal::Inconsistent)
        } else if self.board != device.board {
            Err(Refusal::Board)
        } else if self.chip != device.chip {
            Err(Refusal::Chip)
        } else if self.ota.min_updater > device.updater {
            Err(Refusal::UpdaterTooOld)
        } else if self.ota.data_generation < device.data_gen {
            Err(Refusal::DataGeneration)
        } else {
            Ok(())
        }
    }
}

/// The releases a channel sees, newest first; one per version (the first of a repeated one).
fn in_channel(releases: &[Release], channel: UpdateChannel) -> Vec<&Release> {
    let mut seen: Vec<&Release> = Vec::new();
    for r in releases {
        let stable = !r.prerelease && !r.version.is_prerelease();
        if (channel == UpdateChannel::Preview || stable)
            && !seen.iter().any(|s| s.version == r.version)
        {
            seen.push(r);
        }
    }
    crate::sorted::by(&mut seen, |a, b| b.version.cmp(&a.version));
    seen
}

/// A release the device offers: its entry and the manifest that fits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    pub release: Release,
    pub manifest: Manifest,
}

/// The release source gave no answer; the look fails and is not retried before the next moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unreachable;

/// The offer: the newest release of `channel` newer than `running`, not in `failed`, whose manifest fits `device`.
/// `manifest_of` fetches and reads a release's manifest: `Ok(None)` for one that is ignored (bad answer), `Err` when
/// there is no answer at all (the look stops). Newest first, so the fewest fetches.
pub fn offer<F>(
    releases: &[Release],
    channel: UpdateChannel,
    running: &Version,
    failed: &[Version],
    device: &Device<'_>,
    mut manifest_of: F,
) -> Result<Option<Offer>, Unreachable>
where
    F: FnMut(&Release) -> Result<Option<Manifest>, Unreachable>,
{
    for release in in_channel(releases, channel) {
        if release.version <= *running {
            break;
        }
        if failed.contains(&release.version) {
            continue;
        }
        let Some(manifest) = manifest_of(release)? else {
            continue;
        };
        if manifest.fit(release, device).is_ok() {
            return Ok(Some(Offer {
                release: release.clone(),
                manifest,
            }));
        }
    }
    Ok(None)
}

/// How a listed release stands to the running version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Relation {
    Newer,
    Running,
    /// A downgrade: installing it asks for a confirmation.
    Older,
}

/// One row of the page's list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry<'a> {
    pub release: &'a Release,
    pub relation: Relation,
    /// Marked failed on this device: listed, not offered.
    pub failed: bool,
}

/// The newest `P_UPD_LIST` releases of `channel`. A manifest's refusal (`Manifest::fit`) comes when the owner picks one.
pub fn page_list<'a>(
    releases: &'a [Release],
    channel: UpdateChannel,
    running: &Version,
    failed: &[Version],
) -> Vec<Entry<'a>> {
    in_channel(releases, channel)
        .into_iter()
        .take(P_UPD_LIST)
        .map(|release| Entry {
            release,
            relation: match release.version.cmp(running) {
                std::cmp::Ordering::Greater => Relation::Newer,
                std::cmp::Ordering::Equal => Relation::Running,
                std::cmp::Ordering::Less => Relation::Older,
            },
            failed: failed.contains(&release.version),
        })
        .collect()
}
