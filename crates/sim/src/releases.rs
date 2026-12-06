// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The release source and the update's NVS of the simulation: [`FakeReleases`] answers the look the way
//! GitHub and the manifests would (a list, a manifest per release, or no answer), counts every request, and [`MemUpd`] holds the `upd.*`
//! keys so a test can "sleep": drop the `Flow`, keep the store, build a new `Flow` from it at the next wake. Clones share their state.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use nota_core::params::K_BOARD_ID;
use nota_core::time::UnixSecs;
use nota_core::update::flow::store::{Key, Kv, KvError, LookFailure, Value};
use nota_core::update::flow::ReleaseSource;
use nota_core::update::manifest::releases::{Asset, Release};
use nota_core::update::manifest::{Manifest, Ota, Unreachable, CHIP};
use nota_core::update::version::{Version, VersionError};

/// What the source was asked.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Requests {
    pub lists: u32,
    pub manifests: u32,
}

#[derive(Debug)]
struct Releases {
    list: Result<Vec<Release>, LookFailure>,
    /// Releases whose manifest has no answer (ends the look).
    silent: Vec<Version>,
    /// Releases whose manifest is no good (skipped).
    ignored: Vec<Version>,
    data_generation: u32,
    min_updater: u32,
    asked: Requests,
    /// The size and SHA-256 a published image gives its release and manifest (`publish_image`).
    images: Vec<(Version, u64, [u8; 32])>,
}

/// The release source of the look. A new one lists nothing.
#[derive(Debug, Clone)]
pub struct FakeReleases {
    inner: Arc<Mutex<Releases>>,
}

impl Default for FakeReleases {
    fn default() -> FakeReleases {
        FakeReleases {
            inner: Arc::new(Mutex::new(Releases {
                list: Ok(Vec::new()),
                silent: Vec::new(),
                ignored: Vec::new(),
                data_generation: 1,
                min_updater: 1,
                asked: Requests::default(),
                images: Vec::new(),
            })),
        }
    }
}

impl FakeReleases {
    pub fn new() -> FakeReleases {
        FakeReleases::default()
    }

    fn inner(&self) -> MutexGuard<'_, Releases> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A published release of the project: a tag like `v0.2.0`, its files (sizes only).
    pub fn publish(&self, tag: &str, prerelease: bool) -> Result<(), VersionError> {
        let version = Version::parse_tag(tag)?;
        let release = Release {
            tag: tag.to_owned(),
            version,
            name: None,
            prerelease,
            published: Some(UnixSecs::new(1_800_000_000)),
            notes_url: Some(format!(
                "https://github.com/microNOTA/microNOTA/releases/tag/{tag}"
            )),
            manifest: Asset {
                url: format!("https://fake.invalid/{tag}/manifest.json"),
                size: 300,
            },
            firmware: Asset {
                url: format!("https://fake.invalid/{tag}/FIRMWARE.BIN"),
                size: 1_500_000,
            },
        };
        let mut inner = self.inner();
        match &mut inner.list {
            Ok(list) => list.push(release),
            list => *list = Ok(vec![release]),
        }
        Ok(())
    }

    /// As [`FakeReleases::publish`], with the size and SHA-256 of a real image: the release's asset and the manifest's `ota` name them.
    pub fn publish_image(
        &self,
        tag: &str,
        prerelease: bool,
        size: u64,
        sha256: [u8; 32],
    ) -> Result<(), VersionError> {
        self.publish(tag, prerelease)?;
        let version = Version::parse_tag(tag)?;
        let mut inner = self.inner();
        if let Ok(list) = &mut inner.list {
            if let Some(release) = list.iter_mut().find(|r| r.version == version) {
                release.firmware.size = size;
            }
        }
        inner.images.push((version, size, sha256));
        Ok(())
    }

    /// The list request fails: no answer, or an answer that is no list.
    pub fn list_fails(&self, failure: LookFailure) {
        self.inner().list = Err(failure);
    }

    /// The list answers again (and is empty).
    pub fn list_recovers(&self) {
        self.inner().list = Ok(Vec::new());
    }

    /// The manifest of `tag` never answers.
    pub fn manifest_silent(&self, tag: &str) -> Result<(), VersionError> {
        self.inner().silent.push(Version::parse_tag(tag)?);
        Ok(())
    }

    /// The manifest of `tag` is unreadable (the release is skipped).
    pub fn manifest_ignored(&self, tag: &str) -> Result<(), VersionError> {
        self.inner().ignored.push(Version::parse_tag(tag)?);
        Ok(())
    }

    /// The data generation every manifest names.
    pub fn set_data_generation(&self, generation: u32) {
        self.inner().data_generation = generation;
    }

    pub fn requests(&self) -> Requests {
        self.inner().asked
    }
}

impl ReleaseSource for FakeReleases {
    fn list(&mut self) -> Result<Vec<Release>, LookFailure> {
        let mut inner = self.inner();
        inner.asked.lists += 1;
        inner.list.clone()
    }

    fn manifest(&mut self, release: &Release) -> Result<Option<Manifest>, Unreachable> {
        let mut inner = self.inner();
        inner.asked.manifests += 1;
        if inner.silent.contains(&release.version) {
            return Err(Unreachable);
        }
        if inner.ignored.contains(&release.version) {
            return Ok(None);
        }
        let sha256 = inner
            .images
            .iter()
            .find(|(v, _, _)| *v == release.version)
            .map_or([7; 32], |(_, _, sha)| *sha);
        Ok(Some(Manifest {
            version: release.version.clone(),
            board: K_BOARD_ID.to_owned(),
            chip: CHIP.to_owned(),
            ota: Ota {
                size: release.firmware.size,
                sha256,
                data_generation: inner.data_generation,
                min_updater: inner.min_updater,
            },
        }))
    }
}

#[derive(Debug, Default)]
struct Store {
    map: BTreeMap<&'static str, Value>,
    fail_writes: bool,
    writes: Vec<&'static str>,
}

/// The `upd.*` keys of the settings namespace, in memory.
#[derive(Debug, Clone, Default)]
pub struct MemUpd {
    inner: Arc<Mutex<Store>>,
}

impl MemUpd {
    pub fn new() -> MemUpd {
        MemUpd::default()
    }

    fn store(&self) -> MutexGuard<'_, Store> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Every write fails while `on` (a full or worn NVS).
    pub fn fail_writes(&self, on: bool) {
        self.store().fail_writes = on;
    }

    /// The names of the keys written or erased, in order.
    pub fn writes(&self) -> Vec<&'static str> {
        self.store().writes.clone()
    }

    pub fn names(&self) -> Vec<&'static str> {
        self.store().map.keys().copied().collect()
    }
}

impl Kv for MemUpd {
    fn get(&mut self, key: Key) -> Option<Value> {
        self.store().map.get(key.name()).cloned()
    }

    fn put(&mut self, key: Key, value: Value) -> Result<(), KvError> {
        let mut store = self.store();
        if store.fail_writes {
            return Err(KvError);
        }
        store.writes.push(key.name());
        store.map.insert(key.name(), value);
        Ok(())
    }

    fn erase(&mut self, key: Key) -> Result<(), KvError> {
        let mut store = self.store();
        if store.fail_writes {
            return Err(KvError);
        }
        store.writes.push(key.name());
        store.map.remove(key.name());
        Ok(())
    }
}
