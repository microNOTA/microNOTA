// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A's side of an update from the owner's start to the hand-over: `install` gets the
//! new image onto the card as `NOTA/UPD/NEW.BIN`, checked (a download resumed from `NEW.TMP`'s length and stopped at `P_UPD_DL_MAX` or at the
//! recording gesture with the part kept; the owner's `NOTA/FIRMWARE.BIN` re-checked and moved in), keeps the running image as `OLD.BIN` with its
//! read-back, writes `PLAN.TXT` `copy-new` and makes B the boot target. **One path after the image is on the card**, whichever way it got there.
//! A failed check deletes a download (the owner's file stays); a failure of the keeping or the plan leaves A running unchanged. The
//! caller has run `can_start` and the owner's confirmation; it runs this on the thread that runs the session and the card on the store side.

use super::super::check::{check, Checked, Expect, Refusal, Verifier};
use super::super::image::ImageSource;
use super::super::manifest::Ota;
use super::super::plan::{Plan, Step};
use super::super::updater::CardError;
use super::super::version::Version;
use super::card::{digest, CardOffer};
use super::ports::{Fetch, FetchError, Keep, Part, Phase, Reply, Rollback, Staging, Watch};
use crate::params::{K_DL_CHUNK, P_UPD_DL_MAX};
use crate::ports::Clock;

/// Where the new image comes from.
pub enum Source<'a> {
    /// A release's image: the manifest's size and SHA-256, and the request for its bytes.
    Download {
        ota: &'a Ota,
        fetch: &'a mut dyn Fetch,
    },
    /// The owner's file, offered by a scan.
    Card(&'a CardOffer),
    /// The kept previous version (`OLD.BIN`), checked like the owner's file and moved to `NEW.BIN`.
    Previous,
}

/// What an update needs to know about the device.
pub struct Job<'a> {
    /// The running version: the plan's `old`.
    pub running: &'a Version,
    /// A's own image in `ota_0` for the image's length: what `OLD.BIN` is copied from.
    pub own: &'a dyn ImageSource,
    /// `manifest` is set here for a download and cleared for a card file.
    pub expect: Expect<'a>,
    pub verifier: &'a dyn Verifier,
}

/// The ports of a run.
pub struct Ports<'a> {
    pub files: &'a mut dyn Staging,
    pub watch: &'a mut dyn Watch,
    pub clock: &'a dyn Clock,
    pub rollback: &'a mut dyn Rollback,
}

/// Why a download stopped with its part kept: the next start resumes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    /// The recording gesture: the recording starts at once.
    Recording,
    /// The owner's own stop on the run screen: the caller maps it from `Recording` when it asked for the halt.
    Owner,
    /// `P_UPD_DL_MAX` passed.
    TimeUp,
    /// The network: no connection, a refusal, or a body that broke off or ended short.
    Net(FetchError),
}

/// Why the update did not go on while A runs unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// The card failed or the file is gone.
    Card,
    /// The running image could not be kept.
    Keep(Keep),
    /// B could not be made the boot target.
    Handover,
}

/// How a run ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    /// `PLAN.TXT` says `copy-new` and B is the boot target; the restart was asked for.
    HandedOver,
    /// The download stopped; the part stays on the card.
    Paused(Stop),
    /// The image failed its check: a download's file is deleted, the owner's file is left.
    Refused(Refusal),
    Failed(Failure),
}

struct Acquired {
    version: Version,
    sha256: [u8; 32],
}

fn card(_: CardError) -> Ended {
    Ended::Failed(Failure::Card)
}

/// Runs the update to the hand-over. Always leaves the phase `Idle` unless it handed over (then the buttons stay the update's).
pub fn install(source: Source<'_>, job: Job<'_>, ports: &mut Ports<'_>) -> Ended {
    let Job {
        running,
        own,
        expect,
        verifier,
    } = job;
    let got = match source {
        Source::Download { ota, fetch } => download(ota, fetch, &expect, verifier, ports),
        Source::Card(offer) => adopt(offer, &expect, verifier, ports),
        Source::Previous => adopt_previous(&expect, verifier, ports),
    };
    let new = match got {
        Ok(new) => new,
        Err(end) => return idle(ports, end),
    };
    if !ports.watch.take_buttons() {
        return idle(ports, Ended::Paused(Stop::Recording));
    }
    hand_over(&new, running, own, ports)
}

fn idle(ports: &mut Ports<'_>, end: Ended) -> Ended {
    ports.watch.phase(Phase::Idle);
    end
}

/// A download to `NEW.BIN`: an earlier checked `NEW.BIN` first, else the bytes (resumed), the check, the promote.
fn download(
    ota: &Ota,
    fetch: &mut dyn Fetch,
    expect: &Expect<'_>,
    verifier: &dyn Verifier,
    ports: &mut Ports<'_>,
) -> Result<Acquired, Ended> {
    let expect = Expect {
        manifest: Some(ota),
        ..*expect
    };
    if let Ok(Some(new)) = ports.files.source(Part::New) {
        ports.watch.phase(Phase::Checking);
        if let Ok(checked) = check(&*new, &expect, verifier) {
            return Ok(Acquired::of(checked, ota.sha256));
        }
    }
    if ota.size == 0 {
        return Err(Ended::Refused(Refusal::Size));
    }
    ports.watch.phase(Phase::Downloading);
    let streamed = stream(ota, fetch, ports);
    fetch.close();
    streamed?;
    ports.watch.phase(Phase::Checking);
    let checked = match checked_part(ports.files, Part::Tmp, &expect, verifier) {
        Ok(checked) => checked,
        Err(end) => {
            if matches!(end, Ended::Refused(_)) {
                let _ = ports.files.remove(Part::Tmp);
            }
            return Err(end);
        }
    };
    ports.files.promote().map_err(card)?;
    Ok(Acquired::of(checked, ota.sha256))
}

/// The bytes into `NEW.TMP`, from where the card's part ends.
fn stream(ota: &Ota, fetch: &mut dyn Fetch, ports: &mut Ports<'_>) -> Result<(), Ended> {
    let started = ports.clock.now();
    let (from, mut restart) = match ports.files.tmp_len().map_err(card)? {
        Some(len) if len <= ota.size => (len, false),
        Some(_) => (0, true),
        None => (0, false),
    };
    if from == ota.size {
        return Ok(());
    }
    let reply = fetch.open(from).map_err(|e| Ended::Paused(Stop::Net(e)))?;
    if from > 0 && reply == Reply::Whole {
        restart = true;
    }
    let mut sink = ports.files.download(restart).map_err(card)?;
    // The body starts where the request said; a file that is not that long any more cannot take it.
    if sink.len() != if restart { 0 } else { from } {
        return Err(Ended::Failed(Failure::Card));
    }
    let mut buf = vec![0u8; K_DL_CHUNK.get() as usize];
    loop {
        if ports.watch.recording_first() {
            return Err(Ended::Paused(Stop::Recording));
        }
        if ports.clock.now().saturating_since(started) >= P_UPD_DL_MAX {
            return Err(Ended::Paused(Stop::TimeUp));
        }
        let n = fetch
            .read(&mut buf)
            .map_err(|e| Ended::Paused(Stop::Net(e)))?;
        if n == 0 {
            break;
        }
        if sink.len().saturating_add(n as u64) > ota.size {
            drop(sink);
            let _ = ports.files.remove(Part::Tmp);
            return Err(Ended::Refused(Refusal::Size));
        }
        sink.append(&buf[..n]).map_err(card)?;
        ports.watch.progress(sink.len(), ota.size);
        crate::pause::point();
    }
    if sink.len() == ota.size {
        Ok(())
    } else {
        Err(Ended::Paused(Stop::Net(FetchError::Cut)))
    }
}

/// The owner's file: still the file that was offered, checked again, moved to `NEW.BIN`.
fn adopt(
    offer: &CardOffer,
    expect: &Expect<'_>,
    verifier: &dyn Verifier,
    ports: &mut Ports<'_>,
) -> Result<Acquired, Ended> {
    ports.watch.phase(Phase::Checking);
    let expect = Expect {
        manifest: None,
        ..*expect
    };
    let sha256 = {
        let Some(file) = ports.files.source(Part::Firmware).map_err(card)? else {
            return Err(Ended::Failed(Failure::Card));
        };
        digest(&*file).map_err(|_| Ended::Failed(Failure::Card))?
    };
    if sha256 != offer.sha256 {
        return Err(Ended::Refused(Refusal::Hash));
    }
    let checked = checked_part(ports.files, Part::Firmware, &expect, verifier)?;
    ports.files.adopt_firmware().map_err(card)?;
    Ok(Acquired::of(checked, sha256))
}

/// The kept previous version: still a good image (no manifest, its signature covers the descriptor), moved to `NEW.BIN`; the keeping that
/// follows writes the running image as the new `OLD.BIN`, so the two swap.
fn adopt_previous(
    expect: &Expect<'_>,
    verifier: &dyn Verifier,
    ports: &mut Ports<'_>,
) -> Result<Acquired, Ended> {
    ports.watch.phase(Phase::Checking);
    let expect = Expect {
        manifest: None,
        ..*expect
    };
    let checked = checked_part(ports.files, Part::Old, &expect, verifier)?;
    let sha256 = {
        let Some(file) = ports.files.source(Part::Old).map_err(card)? else {
            return Err(Ended::Failed(Failure::Card));
        };
        digest(&*file).map_err(|_| Ended::Failed(Failure::Card))?
    };
    ports.files.adopt_old().map_err(card)?;
    Ok(Acquired::of(checked, sha256))
}

/// `check` over a card file; a read error is the card's fault and no refusal.
fn checked_part(
    files: &dyn Staging,
    part: Part,
    expect: &Expect<'_>,
    verifier: &dyn Verifier,
) -> Result<Checked, Ended> {
    let Some(file) = files.source(part).map_err(card)? else {
        return Err(Ended::Failed(Failure::Card));
    };
    match check(&*file, expect, verifier) {
        Ok(checked) => Ok(checked),
        Err(Refusal::Unreadable) => Err(Ended::Failed(Failure::Card)),
        Err(why) => Err(Ended::Refused(why)),
    }
}

/// Keeps the running image, names the update in `PLAN.TXT` and makes B the boot target. The buttons are the update's from here.
fn hand_over(
    new: &Acquired,
    running: &Version,
    own: &dyn ImageSource,
    ports: &mut Ports<'_>,
) -> Ended {
    ports.watch.phase(Phase::Keeping);
    let old_sha = match ports.files.write_old(own) {
        Ok(sha) => sha,
        Err(why) => return idle(ports, Ended::Failed(Failure::Keep(why))),
    };
    ports.watch.phase(Phase::HandingOver);
    let plan = Plan::new(
        Step::CopyNew,
        new.version.clone(),
        new.sha256,
        running.clone(),
        old_sha,
    );
    if ports.files.write_plan(&plan.encode()).is_err() {
        let _ = ports.files.remove_plan();
        return idle(ports, Ended::Failed(Failure::Card));
    }
    if ports.rollback.boot_updater().is_err() {
        let _ = ports.files.remove_plan();
        return idle(ports, Ended::Failed(Failure::Handover));
    }
    ports.rollback.restart();
    Ended::HandedOver
}

impl Acquired {
    fn of(checked: Checked, sha256: [u8; 32]) -> Acquired {
        Acquired {
            version: checked.version,
            sha256,
        }
    }
}
