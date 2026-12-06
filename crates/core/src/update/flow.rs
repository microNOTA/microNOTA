// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A's update flow. **Part 1:** the look's rule and its
//! run, the offer, Check now and the card file. `Flow` holds the decoded `upd.*` state (`store`) and the boot's memory (a look ran, the card
//! file's offer); it does no I/O: a `ReleaseSource` answers the look, `Kv` stores what the returned `Write`s say. No wake, no timer: the
//! caller asks at the end of a sync session, once in web mode at home, or on Check now (the device joins first, `Moment`).
//!
//! The look is the last step of a session's ordered end (the connectors first, then this: `LookContext::others_pending`); `upd.look` is
//! written whatever the answer, so a failure is not retried before `P_UPD_CHECK` has passed, and the in-memory `looked` flag holds a
//! second look back in the same boot even if that write failed. The radio-time budget `P_UPD_LOOK` and `P_UPD_TIMEOUT` per request are the
//! source's. **Part 2:** `start` (the conditions), `install` (the download, the keeping of the old version, the
//! hand-over: one path for a download and a card file), `trial` (the trial, the healthy start and a finished plan's notice), over the
//! ports of `ports` (`Staging`, `Fetch`, `Rollback`, `Watch`); the `Flow` itself still does no I/O of its own.

pub mod card;
pub mod claim;
pub mod install;
pub mod ports;
pub mod start;
pub mod store;
pub mod trial;

use self::card::CardOffer;
use self::store::{LookFailure, LookStatus, StoredOffer, UpdState, Write};
use super::check::{Expect, Verifier};
use super::image::ImageSource;
use super::manifest::releases::Release;
use super::manifest::{offer, Device, Manifest, Unreachable};
use super::version::Version;
use crate::params::{UpdateChannel, P_UPD_CHECK};
use crate::time::UnixSecs;
use crate::transcribe::session::Station;

/// Why the device looks now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Moment {
    /// The end of a sync session, after its other work.
    SessionEnd,
    /// Web mode on the home network, once.
    WebMode,
    /// The owner asked: the device joined the home network for this alone and turns the radio off after it.
    CheckNow,
}

/// Why there is no look now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Skip {
    /// Not on a home network: never the hotspot, never a join of its own (but Check now).
    NotHome,
    /// The session still has other work (the connectors, the outlet): the look is the last step.
    OthersPending,
    /// The clock is not set, so `P_UPD_CHECK` cannot be judged.
    ClockNotSet,
    /// A look already ran in this boot.
    AlreadyLooked,
    /// The last look is younger than `P_UPD_CHECK`.
    Recent,
}

/// What the caller knows when it asks for a look.
#[derive(Debug, Clone, Copy)]
pub struct LookContext<'a> {
    pub moment: Moment,
    /// UTC, `None` while the clock is not set.
    pub now: Option<UnixSecs>,
    pub station: Station,
    /// The session has other steps left.
    pub others_pending: bool,
    /// The running version (A's descriptor).
    pub running: &'a Version,
    /// B's version, read from `ota_1`'s descriptor.
    pub updater: u32,
}

/// The release source: GitHub's list and a release's manifest. The platform implements it over `https::Client`,
/// the sim over a fake. It applies `P_UPD_TIMEOUT` to each request and keeps the look within `P_UPD_LOOK` of radio time.
pub trait ReleaseSource {
    /// The channel-independent list, newest first or not (`offer` orders it).
    fn list(&mut self) -> Result<Vec<Release>, LookFailure>;
    /// `Ok(None)`: this release's manifest is no good and is ignored; `Err`: no answer at all, the look ends.
    fn manifest(&mut self, release: &Release) -> Result<Option<Manifest>, Unreachable>;
}

/// How a look ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Skipped(Skip),
    /// A newer release fits: this version is offered.
    Offer(Version),
    /// The list answered and nothing newer fits.
    Nothing,
    Failed(LookFailure),
}

/// A look and the NVS writes it asks for (already applied to the `Flow`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LookReport {
    pub verdict: Verdict,
    pub writes: Vec<Write>,
}

/// A release on offer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offered {
    pub version: Version,
    pub published: Option<UnixSecs>,
    pub notes_url: Option<String>,
}

/// What is on offer: the last look's release and a file on the card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offers {
    pub release: Option<Offered>,
    pub card: Option<CardOffer>,
}

impl Offers {
    /// Home's update mark and the `UPDATE` row's offered state.
    pub fn any(&self) -> bool {
        self.release.is_some() || self.card.is_some()
    }
}

/// Check now: the look, then the card file when the caller reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckNowReport {
    pub look: LookReport,
    pub card: Option<card::CardReport>,
}

/// The update's memory for one boot.
#[derive(Debug, Clone)]
pub struct Flow {
    state: UpdState,
    looked: bool,
    card: Option<CardOffer>,
    trial: Option<trial::Trial>,
}

impl Flow {
    pub fn new(state: UpdState) -> Flow {
        Flow {
            state,
            looked: false,
            card: None,
            trial: None,
        }
    }

    pub fn state(&self) -> &UpdState {
        &self.state
    }

    /// The rule: `Ok` when a look is due. Check now needs only the home network (it joined for this).
    pub fn due(&self, ctx: &LookContext<'_>) -> Result<(), Skip> {
        if ctx.station != Station::Joined {
            return Err(Skip::NotHome);
        }
        if ctx.moment == Moment::CheckNow {
            return Ok(());
        }
        if ctx.others_pending {
            return Err(Skip::OthersPending);
        }
        let Some(now) = ctx.now else {
            return Err(Skip::ClockNotSet);
        };
        if self.looked {
            return Err(Skip::AlreadyLooked);
        }
        match self.state.look {
            Some(last) if last <= now && now.get() - last.get() < period_secs() => {
                Err(Skip::Recent)
            }
            _ => Ok(()),
        }
    }

    /// Looks when `due`, once: the newest release of the channel that is newer than the running version, not failed, and fits.
    /// `upd.look` and the result are written whatever the answer; the offer changes only on an answer (a failed look keeps the old one).
    pub fn look(&mut self, ctx: &LookContext<'_>, source: &mut dyn ReleaseSource) -> LookReport {
        if let Err(skip) = self.due(ctx) {
            return LookReport {
                verdict: Verdict::Skipped(skip),
                writes: Vec::new(),
            };
        }
        self.looked = true;
        let found = self.ask(ctx, source);
        let mut writes = vec![Write::Look(ctx.now)];
        let verdict = match found {
            Ok(found) => {
                writes.push(Write::Result(LookStatus::Answered));
                let stored = found.as_ref().map(StoredOffer::of);
                if stored != self.state.offer {
                    writes.push(Write::Offer(stored));
                }
                match found {
                    Some(release) => Verdict::Offer(release.version),
                    None => Verdict::Nothing,
                }
            }
            Err(failure) => {
                writes.push(Write::Result(LookStatus::Failed(failure)));
                Verdict::Failed(failure)
            }
        };
        for write in &writes {
            self.state.apply(write);
        }
        LookReport { verdict, writes }
    }

    fn ask(
        &self,
        ctx: &LookContext<'_>,
        source: &mut dyn ReleaseSource,
    ) -> Result<Option<Release>, LookFailure> {
        let releases = source.list()?;
        let device = Device::this(ctx.updater, self.state.data_gen);
        offer(
            &releases,
            self.state.channel,
            ctx.running,
            self.state.failed.versions(),
            &device,
            |release| source.manifest(release),
        )
        .map(|found| found.map(|o| o.release))
        .map_err(|Unreachable| LookFailure::NoAnswer)
    }

    /// Check now: looks, and scans the card file when the caller has read it. The caller joined the network for this alone
    /// and turns the radio off after it.
    pub fn check_now(
        &mut self,
        ctx: &LookContext<'_>,
        source: &mut dyn ReleaseSource,
        file: Option<(&dyn ImageSource, &Expect<'_>, &dyn Verifier)>,
    ) -> CheckNowReport {
        let ctx = LookContext {
            moment: Moment::CheckNow,
            ..*ctx
        };
        let look = self.look(&ctx, source);
        let card =
            file.map(|(src, expect, verifier)| self.scan_card(src, ctx.running, expect, verifier));
        CheckNowReport { look, card }
    }

    /// What is on offer for a device running `running`: the stored release when it is newer and not failed (an install since then, a
    /// failure, or a later look can make the stored one stale), and the card file.
    pub fn offers(&self, running: &Version) -> Offers {
        let release = self
            .state
            .offer
            .as_ref()
            .filter(|o| o.version > *running && !self.state.failed.contains(&o.version))
            .map(|o| Offered {
                version: o.version.clone(),
                published: o.published,
                notes_url: o.notes_url.clone(),
            });
        Offers {
            release,
            card: self.card.clone(),
        }
    }

    /// Takes over a look that ran on a copy of the state (`job::LookJob`): its writes, and that this boot has looked. The writes name
    /// keys the owner's other changes (the channel) do not touch, so a change made meanwhile stays.
    pub fn absorb_look(&mut self, writes: &[Write]) {
        self.looked = true;
        for write in writes {
            self.state.apply(write);
        }
    }

    /// Takes over a card scan that ran on a copy (`job::ScanJob`): the file's offer (`None`: no file, or none that passes) and the
    /// writes for a file that was reported.
    pub fn absorb_card(&mut self, offer: Option<CardOffer>, writes: &[Write]) {
        self.card = offer;
        for write in writes {
            self.state.apply(write);
        }
    }

    /// `version` failed; the stored offer of that version goes with it.
    pub fn mark_failed(&mut self, version: Version) -> Vec<Write> {
        let mut writes = vec![self.state.mark_failed(version.clone())];
        if self
            .state
            .offer
            .as_ref()
            .is_some_and(|o| o.version == version)
        {
            writes.push(Write::Offer(None));
        }
        for write in &writes {
            self.state.apply(write);
        }
        writes
    }

    /// The owner added a key: a card file refused for its key may pass now, so the reported list is forgotten and
    /// the writes (none when it was empty) are returned.
    pub fn forget_bad_files(&mut self) -> Vec<Write> {
        let writes: Vec<Write> = self.state.forget_bad_files().into_iter().collect();
        for write in &writes {
            self.state.apply(write);
        }
        writes
    }

    /// The owner picked a channel: effective at the next look.
    pub fn set_channel(&mut self, channel: UpdateChannel) -> Vec<Write> {
        let writes = self.state.set_channel(channel);
        for write in &writes {
            self.state.apply(write);
        }
        writes
    }
}

fn period_secs() -> i64 {
    (P_UPD_CHECK.get() / 1000) as i64
}
