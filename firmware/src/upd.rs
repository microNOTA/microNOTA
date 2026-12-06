// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The update's two short-lived threads: the look and the
//! check of the card file, each a job from the application (`Effect::UpdateLook`, `UpdateScan`) answered with an `Event::Update`.
//! **The look** makes its own TLS client (`HttpWire` over `https::Client::for_downloads`, `update::net::Releases`) after the session's
//! other clients are gone, runs `LookJob::run`, **drops the client before it answers** (the application brings the radio down only after
//! the answer) and ends; a client that cannot be made, or a thread that cannot start, answers as a look nobody answered. **The scan** reads
//! `NOTA/FIRMWARE.BIN` through the card's `FatVfs` and runs the image check with the mbedTLS verifier (`ScanJob::run`). Both stacks are in
//! PSRAM on core 1 at the `tx` thread's priority (a radio-heavy thread on core 0 starved `ui`); neither writes flash: the
//! application's `UpdateWrite` does, on its own thread. Nothing here logs an address, a header or a key; each thread logs its stack margin.
//!
//! **The install** (the owner's start) is a third thread of the same kind, with two differences: **its stack is internal**
//! (the keeping reads `ota_0` with `esp_partition_read`, which turns the cache off, and a PSRAM stack is out of reach then: IDF asserts) and it
//! is the one that restarts the board. It makes the TLS client only for a release, with `halt` reading the job's `Claim` (the same word the
//! application's recording gesture sets), runs `InstallJob::run` over the card's `UpdFiles<FatVfs>`, `OwnImage`, `OtaRollback` and the mbedTLS
//! verifier, forwards `RunEvent`s and ends with one `UpdateEvent::Installed` (never reached after a hand-over: the restart does not return).
//!
//! **The trial** is no thread: `Trial` keeps A's slot and the one-shot restart (`OtaRollback`, the timer lives from `Boot` to
//! `Healthy`) and runs the two steps the application asks for on the `app` thread, over `UpdFiles<FatVfs>` (a plan file read and a few removes),
//! logging that thread's stack margin because the file calls are new on it.

use std::sync::mpsc::SyncSender;

use esp_idf_svc::hal::cpu::Core;
use nota_core::app::{App, Effect, Event, TrialStep};
use nota_core::params::{K_BOARD_ID, K_DATA_GEN};
use nota_core::time::Millis;
use nota_core::update::check::{Expect, Refusal};
use nota_core::update::flow::card::{CardReport, CardScan};
use nota_core::update::flow::install::{Ended, Failure, Stop};
use nota_core::update::flow::ports::{Fetch, FetchError, Phase, Reply, Staging, Watch};
use nota_core::update::flow::store::LookFailure;
use nota_core::update::flow::trial::BootPorts;
use nota_core::update::flow::ReleaseSource;
use nota_core::update::image::{self, ImageError, ImageSource};
use nota_core::update::job::{
    Downloads, InstallEnd, InstallEnv, InstallJob, LookDone, LookJob, Net, ScanDone, ScanJob,
    UpdateEvent,
};
use nota_core::update::manifest::releases::Release;
use nota_core::update::manifest::{Manifest, Unreachable};
use nota_core::update::net::{base, Releases};
use nota_core::update::version::Version;
use nota_platform::clock::UptimeClock;
use nota_platform::fatvfs::FatVfs;
use nota_platform::https::Trust;
use nota_platform::imagecheck::Mbedtls;
use nota_platform::ota::{OtaRollback, OwnImage};
use nota_platform::release::HttpWire;
use nota_platform::sysinfo;
use nota_storage::updfiles::{Part, UpdFiles};

use crate::runtime::{spawn_on, spawn_psram_on};

const LOOK_NAME: &std::ffi::CStr = c"look";
const SCAN_NAME: &std::ffi::CStr = c"updscan";
const INSTALL_NAME: &std::ffi::CStr = c"updinst";
const THREAD_PRIORITY: u8 = 4;
/// The `imagecheck` self-test's measure: the RSA-3072 public operation and the image parsing want more than 8 KB; the look's TLS handshake
/// is the `tx` thread's 12 KiB with the list reader and a JSON tokenizer beside it (the threads log their margins).
const THREAD_STACK: usize = 16 * 1024;

/// The install thread's stack, internal RAM (see the module's note): `check`'s 16 KiB plus the frames of `install` and the card; the download's
/// 16 KiB piece buffer is a `vec!` in PSRAM. The thread logs its margin.
const INSTALL_STACK: usize = 20 * 1024;

#[cfg(feature = "fake-service")]
const fn trust() -> Trust {
    Trust::BundlePlusTestCa
}

#[cfg(not(feature = "fake-service"))]
const fn trust() -> Trust {
    Trust::Bundle
}

/// The handle the executor starts the jobs with.
#[derive(Clone)]
pub struct Upd {
    events: SyncSender<Event>,
}

impl Upd {
    pub fn new(events: SyncSender<Event>) -> Upd {
        Upd { events }
    }

    /// Starts the look; the answer is `UpdateEvent::Looked`, also when the thread cannot start (a look that found no answer).
    pub fn look(&self, job: LookJob) {
        let events = self.events.clone();
        let spare = job.clone();
        let started = spawn_psram_on(Core::Core1, LOOK_NAME, THREAD_PRIORITY, THREAD_STACK, {
            let events = events.clone();
            move || {
                let done = run_look(job);
                log::info!(
                    "update: look ended ({:?}), stack never below {} B free",
                    done.report.verdict,
                    sysinfo::current_task().stack_min_free
                );
                send(&events, UpdateEvent::Looked(Box::new(done)));
            }
        });
        if let Err(e) = started {
            log::error!("update: the look thread did not start: {e}");
            send(
                &events,
                UpdateEvent::Looked(Box::new(spare.run(&mut Silent))),
            );
        }
    }

    /// Starts the check of the card file; `trusted` is the digests the check trusts (`None`: the chip's keys could not be read, a file
    /// that is there is then shown as unreadable). B's version is read here, on the caller's internal stack: reading `ota_1` turns the flash
    /// cache off, which IDF asserts on a PSRAM stack (the scan thread's), and every start with a file on the card would restart in a loop.
    pub fn scan(&self, job: ScanJob, trusted: Option<Vec<[u8; 32]>>) {
        let events = self.events.clone();
        let spare = job.clone();
        let updater_version = nota_platform::ota::updater_version().unwrap_or(0);
        let started = spawn_psram_on(Core::Core1, SCAN_NAME, THREAD_PRIORITY, THREAD_STACK, {
            let events = events.clone();
            move || {
                let done = run_scan(job, trusted, updater_version);
                log::info!(
                    "update: card file scan ended ({:?}), stack never below {} B free",
                    done.report.scan,
                    sysinfo::current_task().stack_min_free
                );
                send(&events, UpdateEvent::Scanned(Box::new(done)));
            }
        });
        if let Err(e) = started {
            log::error!("update: the scan thread did not start: {e}");
            send(&events, UpdateEvent::Scanned(Box::new(spare.absent())));
        }
    }
}

impl Upd {
    /// Starts the install; every end, also a thread that cannot start, is an `UpdateEvent::Installed`. `trusted`: the digests the check trusts
    /// (`None`: the chip's keys could not be read, nothing can be checked).
    pub fn install(&self, job: InstallJob, trusted: Option<Vec<[u8; 32]>>) {
        let events = self.events.clone();
        let started = spawn_on(Core::Core1, INSTALL_NAME, THREAD_PRIORITY, INSTALL_STACK, {
            let events = events.clone();
            move || {
                let end = run_install(job, trusted, &events);
                log::info!(
                    "update: install ended ({end:?}), stack never below {} B free",
                    sysinfo::current_task().stack_min_free
                );
                send(&events, UpdateEvent::Installed(end));
            }
        });
        if let Err(e) = started {
            log::error!("update: the install thread did not start: {e}");
            let end = InstallEnd::Ended(Ended::Failed(Failure::Handover));
            send(&events, UpdateEvent::Installed(end));
        }
    }
}

fn send(events: &SyncSender<Event>, event: UpdateEvent) {
    if events.send(Event::Update(event)).is_err() {
        log::error!("update: the application is gone, the answer is lost");
    }
}

/// A release source that never answers: what a look that could not make its client runs over.
struct Silent;

impl ReleaseSource for Silent {
    fn list(&mut self) -> Result<Vec<Release>, LookFailure> {
        Err(LookFailure::NoAnswer)
    }

    fn manifest(&mut self, _release: &Release) -> Result<Option<Manifest>, Unreachable> {
        Err(Unreachable)
    }
}

/// The look over a client of its own, dropped before this returns.
fn run_look(job: LookJob) -> LookDone {
    let config = crate::build_config::embedded().ok();
    let url = config.as_ref().and_then(|c| c.release_url());
    match HttpWire::new(trust(), || false) {
        Ok(mut wire) => {
            let mut source = Releases::new(&mut wire, &UptimeClock, base(url));
            job.run(&mut source)
        }
        Err(e) => {
            log::warn!("update: the look's client did not start: {e}");
            job.run(&mut Silent)
        }
    }
}

/// The card file's check: none there is `Absent`; a file and no way to check it is `Unreadable` (not remembered, shown again).
fn run_scan(job: ScanJob, trusted: Option<Vec<[u8; 32]>>, updater_version: u32) -> ScanDone {
    let files = UpdFiles::new(FatVfs::new());
    let previous = kept_version(&files);
    let mut done = scan_file(&files, job, trusted, updater_version);
    done.previous = previous;
    done
}

/// The version in the header of the kept `OLD.BIN` (not checked: it was checked when it was written and B checks it again before it installs it).
fn kept_version(files: &UpdFiles<FatVfs>) -> Option<Version> {
    let file = files.source(Part::Old).ok().flatten()?;
    let header = image::parse_header(&file).ok()?;
    image::read_version(&file, &header).ok()
}

fn scan_file(
    files: &UpdFiles<FatVfs>,
    job: ScanJob,
    trusted: Option<Vec<[u8; 32]>>,
    updater_version: u32,
) -> ScanDone {
    let file = match files.source(Part::Firmware) {
        Ok(Some(file)) => file,
        Ok(None) => return job.absent(),
        Err(e) => {
            log::warn!("update: the card file could not be looked at: {e}");
            return job.absent();
        }
    };
    let (Some(trusted), Ok(verifier)) = (trusted, Mbedtls::new()) else {
        return ScanDone {
            report: CardReport {
                scan: CardScan::Reported(Refusal::Unreadable),
                writes: Vec::new(),
            },
            offer: None,
            previous: None,
        };
    };
    let expect = Expect {
        board: K_BOARD_ID,
        device_gen: job.state.data_gen,
        updater_version,
        trusted: &trusted,
        manifest: None,
    };
    job.run(&file, &expect, &verifier)
}

/// A's image when `ota_0` cannot be read (a development image flashed unsigned): the keeping then fails with `Keep::Source`, after the
/// download, as it would on any unreadable image.
struct NoOwnImage;

impl ImageSource for NoOwnImage {
    fn len(&self) -> u64 {
        0
    }

    fn read_at(&self, _offset: u64, _buf: &mut [u8]) -> Result<(), ImageError> {
        Err(ImageError::Read)
    }
}

/// The install over this thread's ports. A release needs the TLS client (its `halt` is the job's claim); the owner's file and the kept
/// version need none. Without keys or a verifier nothing is accepted.
fn run_install(
    job: InstallJob,
    trusted: Option<Vec<[u8; 32]>>,
    events: &SyncSender<Event>,
) -> InstallEnd {
    let (Some(trusted), Ok(verifier)) = (trusted, Mbedtls::new()) else {
        return InstallEnd::Ended(Ended::Refused(Refusal::Unreadable));
    };
    let mut files = UpdFiles::new(FatVfs::new());
    let card_free = FatVfs::new().free_bytes();
    let own = OwnImage::open();
    let own: &dyn ImageSource = match &own {
        Ok(own) => own,
        Err(e) => {
            log::warn!("update: A's own image is not readable: {e:?}");
            &NoOwnImage
        }
    };
    let claim = job.claim.clone();
    let config = crate::build_config::embedded().ok();
    let base = base(config.as_ref().and_then(|c| c.release_url())).to_owned();
    let mut rollback = OtaRollback::new();
    let mut tell = |event| send(events, UpdateEvent::Run(event));
    let wire = if job.want.needs_network() {
        match HttpWire::new(trust(), move || claim.halted()) {
            Ok(wire) => Some(wire),
            Err(e) => {
                log::warn!("update: the install's client did not start: {e}");
                return InstallEnd::Ended(Ended::Paused(Stop::Net(FetchError::Unreachable)));
            }
        }
    } else {
        None
    };
    let mut wire = wire;
    let mut offline = Offline;
    let mut online = wire.as_mut().map(|wire| Downloads {
        wire,
        clock: &UptimeClock,
        base,
    });
    let net: &mut dyn Net = match online.as_mut() {
        Some(online) => online,
        None => &mut offline,
    };
    let env = InstallEnv {
        net,
        files: &mut files as &mut dyn Staging,
        rollback: &mut rollback,
        clock: &UptimeClock,
        own,
        verifier: &verifier,
        trusted: &trusted,
        card_free,
    };
    job.run(env, &mut tell)
}

/// The network of a run that needs none: a release is never asked for.
struct Offline;

impl Net for Offline {
    fn releases(&mut self) -> Box<dyn ReleaseSource + '_> {
        Box::new(Silent)
    }

    fn image<'a>(&'a mut self, _url: &'a str, _size: u64) -> Box<dyn Fetch + 'a> {
        Box::new(NoImage)
    }
}

struct NoImage;

impl Fetch for NoImage {
    fn open(&mut self, _from: u64) -> Result<Reply, FetchError> {
        Err(FetchError::Unreachable)
    }

    fn read(&mut self, _buf: &mut [u8]) -> Result<usize, FetchError> {
        Err(FetchError::Unreachable)
    }

    fn close(&mut self) {}
}

/// A's slot and the trial's timer, kept for the whole boot: `Boot` arms the restart, `Healthy` cancels it.
pub struct Trial {
    rollback: OtaRollback,
}

impl Trial {
    pub fn new() -> Trial {
        Trial {
            rollback: OtaRollback::new(),
        }
    }

    /// One step of the trial over the card's files and the slot; the effects are the application's to be executed.
    pub fn step(&mut self, app: &mut App, now: Millis, step: TrialStep) -> Vec<Effect> {
        let mut files = UpdFiles::new(FatVfs::new());
        let mut watch = NoWatch;
        let mut ports = BootPorts {
            files: &mut files,
            rollback: &mut self.rollback,
            watch: &mut watch,
        };
        let fx = app.update_trial(now, step, &mut ports, K_DATA_GEN);
        log::info!(
            "update: trial {step:?}, app stack never below {} B free",
            sysinfo::current_task().stack_min_free
        );
        fx
    }
}

/// The owner's side of the trial: the application knows the phase itself, and no download runs to be stopped.
struct NoWatch;

impl Watch for NoWatch {
    fn recording_first(&mut self) -> bool {
        false
    }

    fn take_buttons(&mut self) -> bool {
        false
    }

    fn phase(&mut self, _phase: Phase) {}
}
