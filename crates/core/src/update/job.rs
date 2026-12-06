// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The update's jobs between the application and the threads that do them: the
//! application owns the `Flow`, hands a thread a copy of what it needs ([`LookJob`], [`ScanJob`]) and takes the answer back as an event
//! ([`UpdateEvent`]) that it applies to its own `Flow` (`Flow::absorb_look`, `Flow::absorb_card`), so no thread shares the flow and the
//! NVS writes (`Write`) stay with the executor. A job holds no address, token or key.
//!
//! **The install** ([`InstallJob`]) is the owner's start from the first request to the hand-over, on one
//! thread: the list and the release's manifest (`Net::releases`), `Manifest::fit` and `can_start` with the facts the application and the card gave,
//! then `install::install` over the thread's ports ([`InstallEnv`]). The thread tells the application its phase and progress as [`RunEvent`]s
//! (a progress only when a tenth of the bar fills, so the panel redraws ten times at most) and ends with one [`InstallEnd`]; the buttons are
//! shared through the job's `Claim`.

use super::check::{Expect, Verifier};
use super::flow::card::{CardOffer, CardReport};
use super::flow::claim::Claim;
use super::flow::install::{install, Ended, Job, Ports, Source, Stop};
use super::flow::ports::{Fetch, FetchError, Phase, Rollback, Staging, Watch};
use super::flow::start::{can_start, Busy, Facts, Missing};
use super::flow::store::{LookFailure, UpdState};
use super::flow::{Flow, LookContext, Moment, ReleaseSource};
use super::image::ImageSource;
use super::manifest::releases::Release;
use super::manifest::{Device, Manifest, Refusal, Unreachable};
use super::net::{Image, Releases, Wire};
use super::version::Version;
use crate::battery::BatteryReading;
use crate::params::K_BOARD_ID;
use crate::ports::Clock;
use crate::time::UnixSecs;
use crate::transcribe::session::Station;

use super::flow::LookReport;

/// One look: the radio is up on the home network, the clients of the session are dropped, the thread makes its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LookJob {
    pub state: UpdState,
    pub moment: Moment,
    pub now: Option<UnixSecs>,
    pub running: Version,
    /// B's version, 0 without a second slot.
    pub updater: u32,
}

impl LookJob {
    /// Runs the look over `source` on a copy of the state; the list the source answered is kept for the page.
    pub fn run(self, source: &mut dyn ReleaseSource) -> LookDone {
        let mut keeping = Keeping {
            inner: source,
            list: Vec::new(),
        };
        let ctx = LookContext {
            moment: self.moment,
            now: self.now,
            station: Station::Joined,
            others_pending: false,
            running: &self.running,
            updater: self.updater,
        };
        let report = Flow::new(self.state).look(&ctx, &mut keeping);
        LookDone {
            report,
            releases: keeping.list,
        }
    }
}

struct Keeping<'a> {
    inner: &'a mut dyn ReleaseSource,
    list: Vec<Release>,
}

impl ReleaseSource for Keeping<'_> {
    fn list(&mut self) -> Result<Vec<Release>, LookFailure> {
        let list = self.inner.list()?;
        self.list.clone_from(&list);
        Ok(list)
    }

    fn manifest(&mut self, release: &Release) -> Result<Option<Manifest>, Unreachable> {
        self.inner.manifest(release)
    }
}

/// What a look found: the verdict and the writes it asked for (already in the job's copy, not yet in the application's), and the
/// release list the page shows (empty when the list was not read).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LookDone {
    pub report: LookReport,
    pub releases: Vec<Release>,
}

/// One check of `NOTA/FIRMWARE.BIN` (at start, after the drive, on Check now), on the thread that reads the card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanJob {
    pub state: UpdState,
    pub running: Version,
}

impl ScanJob {
    /// Checks the file as `Flow::scan_card` does, on a copy of the state.
    pub fn run<S: ImageSource + ?Sized>(
        self,
        src: &S,
        expect: &Expect<'_>,
        verifier: &dyn Verifier,
    ) -> ScanDone {
        let mut flow = Flow::new(self.state);
        let report = flow.scan_card(src, &self.running, expect, verifier);
        ScanDone {
            offer: flow.offers(&self.running).card,
            report,
            previous: None,
        }
    }

    /// No file on the card.
    pub fn absent(self) -> ScanDone {
        let mut flow = Flow::new(self.state);
        ScanDone {
            report: flow.card_absent(),
            offer: None,
            previous: None,
        }
    }
}

/// What a scan found: the offer (the file's check passed) and the writes for a file that was reported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanDone {
    pub report: CardReport,
    pub offer: Option<CardOffer>,
    /// The version of `NOTA/UPD/OLD.BIN`, the kept previous one (read from its header, not checked); the thread sets it beside the scan.
    pub previous: Option<Version>,
}

/// What the update's threads tell the application.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateEvent {
    Looked(Box<LookDone>),
    Scanned(Box<ScanDone>),
    /// The install thread's phase or progress.
    Run(RunEvent),
    /// The install thread has ended.
    Installed(InstallEnd),
}

/// What the owner picked, before the application has looked at what the device holds (the card's offer, the kept version).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pick {
    Release(Version),
    Card,
    Previous,
}

/// What the owner chose to install.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Want {
    /// A release of the list, by its version: the thread asks for the list and the manifest again, because the application keeps no address.
    Release(Version),
    /// The owner's file on the card, as the scan offered it.
    Card(CardOffer),
    /// The kept previous version (`OLD.BIN`).
    Previous,
}

impl Want {
    /// Whether the run needs the network.
    pub fn needs_network(&self) -> bool {
        matches!(self, Want::Release(_))
    }
}

/// One install: what the application knows when the owner confirmed. The card's room is the thread's to read (`InstallEnv::card_free`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallJob {
    pub want: Want,
    pub running: Version,
    /// B's version; `None` without a second slot (`Missing::Slot`).
    pub updater: Option<u32>,
    /// `upd.gen`.
    pub data_gen: u32,
    pub battery: BatteryReading,
    pub busy: Busy,
    /// Shared with the application: a halt stops the download, and the keeping begins only if nobody halted.
    pub claim: Claim,
}

/// What the install thread tells while it runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunEvent {
    Phase(Phase),
    /// The download passed a tenth of the image (and the first piece).
    Progress {
        done: u64,
        total: u64,
    },
}

/// How an install ended. `Ended::HandedOver` is told only where `restart` returns (the host); the board restarts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallEnd {
    /// A condition of the install (also the release not fitting, or its manifest not usable): nothing was written.
    Cannot(Missing),
    Ended(Ended),
}

/// The network of an install: the list and the manifests, then one release's image. One request at a time over one wire; the platform
/// makes the wire after the other clients are gone.
pub trait Net {
    fn releases(&mut self) -> Box<dyn ReleaseSource + '_>;
    fn image<'a>(&'a mut self, url: &'a str, size: u64) -> Box<dyn Fetch + 'a>;
}

/// [`Net`] over a [`Wire`] (`update::net`).
pub struct Downloads<'a> {
    pub wire: &'a mut dyn Wire,
    pub clock: &'a dyn Clock,
    /// The list's base: `net::base(release_url)`.
    pub base: String,
}

impl Net for Downloads<'_> {
    fn releases(&mut self) -> Box<dyn ReleaseSource + '_> {
        Box::new(Releases::new(&mut *self.wire, self.clock, &self.base))
    }

    fn image<'a>(&'a mut self, url: &'a str, size: u64) -> Box<dyn Fetch + 'a> {
        Box::new(Image::new(&mut *self.wire, self.clock, url, size))
    }
}

/// What the install thread supplies: its ports, the card's free bytes, the keys that count.
pub struct InstallEnv<'a> {
    pub net: &'a mut dyn Net,
    pub files: &'a mut dyn Staging,
    pub rollback: &'a mut dyn Rollback,
    pub clock: &'a dyn Clock,
    /// A's own image in `ota_0`: what `OLD.BIN` is copied from.
    pub own: &'a dyn ImageSource,
    pub verifier: &'a dyn Verifier,
    pub trusted: &'a [[u8; 32]],
    /// Free bytes of the mounted card, `None` without a readable one.
    pub card_free: Option<u64>,
}

/// The watch of a run: the claim is the buttons, the application hears the phases and the tenths.
struct RunWatch<'a> {
    claim: &'a Claim,
    tell: &'a mut dyn FnMut(RunEvent),
    tenth: Option<u64>,
    /// The last bytes told or seen, to tell the exact part at a pause.
    last: Option<(u64, u64)>,
}

impl Watch for RunWatch<'_> {
    fn recording_first(&mut self) -> bool {
        self.claim.halted()
    }

    fn take_buttons(&mut self) -> bool {
        self.claim.take()
    }

    fn phase(&mut self, phase: Phase) {
        (self.tell)(RunEvent::Phase(phase));
    }

    fn progress(&mut self, done: u64, total: u64) {
        self.last = Some((done, total));
        let tenth = u128::from(done) * 10 / u128::from(total.max(1));
        let tenth = u64::try_from(tenth).unwrap_or(10);
        if self.tenth != Some(tenth) {
            self.tenth = Some(tenth);
            (self.tell)(RunEvent::Progress { done, total });
        }
    }
}

impl InstallJob {
    /// Runs the install to its end; `tell` hears the phases and progress on the way.
    pub fn run(self, env: InstallEnv<'_>, tell: &mut dyn FnMut(RunEvent)) -> InstallEnd {
        let InstallEnv {
            net,
            files,
            rollback,
            clock,
            own,
            verifier,
            trusted,
            card_free,
        } = env;
        let updater = self.updater.unwrap_or(0);
        let facts = Facts {
            card_free,
            battery: self.battery,
            usb: false,
            busy: self.busy,
            updater_slot: self.updater.is_some(),
        };
        let device = Device::this(updater, self.data_gen);
        let expect = Expect {
            board: K_BOARD_ID,
            device_gen: self.data_gen,
            updater_version: updater,
            trusted,
            manifest: None,
        };
        let mut watch = RunWatch {
            claim: &self.claim,
            tell,
            tenth: None,
            last: None,
        };
        let job = Job {
            running: &self.running,
            own,
            expect,
            verifier,
        };
        let end = {
            let mut ports = Ports {
                files,
                watch: &mut watch,
                clock,
                rollback,
            };
            match &self.want {
                Want::Release(version) => {
                    let (release, manifest) = match fetch_release(net, version, &facts, &device) {
                        Ok(found) => found,
                        Err(end) => return end,
                    };
                    let mut fetch = net.image(&release.firmware.url, manifest.ota.size);
                    let source = Source::Download {
                        ota: &manifest.ota,
                        fetch: &mut *fetch,
                    };
                    install(source, job, &mut ports)
                }
                Want::Card(offer) => {
                    if let Err(missing) = can_start(&facts, offer.fit(&device)) {
                        return InstallEnd::Cannot(missing);
                    }
                    install(Source::Card(offer), job, &mut ports)
                }
                Want::Previous => {
                    if let Err(missing) = can_start(&facts, Ok(())) {
                        return InstallEnd::Cannot(missing);
                    }
                    install(Source::Previous, job, &mut ports)
                }
            }
        };
        if let (Ended::Paused(_), Some((done, total))) = (end, watch.last) {
            (watch.tell)(RunEvent::Progress { done, total });
        }
        InstallEnd::Ended(end)
    }
}

/// The release of `version` and its manifest, with the conditions checked in the order the owner is told. No answer from the network is a pause
/// (the owner may try again); a release that is not listed or whose manifest is unusable does not fit.
fn fetch_release(
    net: &mut dyn Net,
    version: &Version,
    facts: &Facts,
    device: &Device<'_>,
) -> Result<(Release, Manifest), InstallEnd> {
    let pause = InstallEnd::Ended(Ended::Paused(Stop::Net(FetchError::Unreachable)));
    let unusable = InstallEnd::Cannot(Missing::Fit(Refusal::Inconsistent));
    // the conditions that need no network come first: nothing is requested for a device that cannot update
    if let Err(missing) = can_start(facts, Ok(())) {
        return Err(InstallEnd::Cannot(missing));
    }
    let mut source = net.releases();
    let list = source.list().map_err(|_| pause)?;
    let release = list
        .into_iter()
        .find(|r| r.version == *version)
        .ok_or(unusable)?;
    let manifest = match source.manifest(&release) {
        Err(Unreachable) => return Err(pause),
        Ok(None) => return Err(unusable),
        Ok(Some(manifest)) => manifest,
    };
    can_start(facts, manifest.fit(&release, device)).map_err(InstallEnd::Cannot)?;
    Ok((release, manifest))
}
