// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the page's Update section knows and asks: the
//! device's [`UpdateView`] (the running A and B, the channel, the last look, the offered release,
//! the file on the card, the kept
//! previous version, the failed versions and the release list it holds), the three things the owner
//! starts ([`UpdateStart`]) and the
//! plain-word reasons an update cannot start ([`UpdateCannot`]). The page reads the view and
//! chooses what to show with core's
//! `manifest::page_list`; the device answers a start with `Ok(())` or one of the reasons, and
//! nothing changes on a reason.
//!
//! A view holds a release's version, date and notes link and, through `Release`, its asset
//! addresses, which the page never writes.

use nota_core::params::UpdateChannel;
use nota_core::time::UnixSecs;
use nota_core::update::flow::card::CardOffer;
use nota_core::update::flow::start::Missing;
use nota_core::update::flow::store::LookStatus;
use nota_core::update::flow::{Flow, Offered};
use nota_core::update::manifest::releases::Release;
use nota_core::update::version::Version;

/// The state the section shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateView {
    /// A, the running application.
    pub running: Version,
    /// B's version (`K_UPDATER_VERSION`); `None` without a second slot.
    pub updater: Option<u32>,
    pub channel: UpdateChannel,
    /// The last look (`upd.look`); `None` = never, or the clock was not set.
    pub look: Option<UnixSecs>,
    /// How the last look ended; `None` = no look yet.
    pub result: Option<LookStatus>,
    /// The release the last look offered, if still newer and not failed (`Flow::offers`).
    pub offered: Option<Offered>,
    /// The owner's file on the card (`NOTA/FIRMWARE.BIN`), checked at the scan.
    pub card: Option<CardOffer>,
    /// The versions that failed on this device (`upd.fail`): listed, never offered.
    pub failed: Vec<Version>,
    /// The kept previous version on the card (`OLD.BIN`), if there is one.
    pub previous: Option<Version>,
    /// The releases the device holds for the list (the last look's list); the page picks the newest
    /// `P_UPD_LIST` of the channel.
    pub releases: Vec<Release>,
}

impl UpdateView {
    /// The view from the flow's state: the firmware builds it with what only it can read.
    pub fn of(
        flow: &Flow,
        running: Version,
        updater: Option<u32>,
        previous: Option<Version>,
        releases: Vec<Release>,
    ) -> UpdateView {
        let state = flow.state();
        let offers = flow.offers(&running);
        UpdateView {
            channel: state.channel,
            look: state.look,
            result: state.result,
            offered: offers.release,
            card: offers.card,
            failed: state.failed.versions().to_vec(),
            running,
            updater,
            previous,
            releases,
        }
    }
}

/// What the owner picked to install.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateStart {
    /// A listed release, downloaded (any version of the list).
    Release(Version),
    /// The kept previous version, from the card without the radio.
    Previous,
    /// The owner's file on the card.
    Card,
}

/// Why an update does not start now: said in plain words, and nothing changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateCannot {
    /// A condition of `start::can_start`, or the release does not fit this device (`Missing::Fit`).
    Missing(Missing),
    /// Not on the home network (the hotspot has no way to the release).
    NoNetwork,
    /// The release's manifest could not be fetched or was not usable.
    NoManifest,
    /// An update is already under way.
    Busy,
    /// This build of the device does not take updates from the page.
    Unavailable,
}

/// The answer to a pick (the conditions are checked, nothing starts) and to a start.
pub type UpdateAnswer = Result<(), UpdateCannot>;
