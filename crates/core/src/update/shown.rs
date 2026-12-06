// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the device shows of the update: [`UpdateShown`] is the
//! `UPDATE ›` row's value (the running version, or the offered one on an ink chip) and the `UPDATE` card's resting state (the
//! offer with its source, or the running version, the channel and the last look). `UpdateShown::of` reads it from the `Flow`; the
//! executor hands it to the `App` (`App::set_update`) whenever the flow changes, and the row stays out of the tree until it does
//! (no row before it works). Of a release and a card file the newer one is offered, the card file on a tie (no download).

use super::flow::store::LookStatus;
use super::flow::Flow;
use super::version::Version;
use crate::nav::Label;
use crate::params::UpdateChannel;
use crate::time::UnixSecs;

/// Where the offered version comes from, for the line under it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// A release of the channel: its date and, once known, its size.
    Release {
        published: Option<UnixSecs>,
        size: Option<u64>,
    },
    /// The owner's file on the card.
    CardFile,
    /// A download that stopped with its part kept: `START` becomes `RESUME`.
    Paused { have: u64, size: u64 },
}

/// The version on offer and where it comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    pub version: Version,
    pub source: Source,
}

/// The update as the row and the card show it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateShown {
    pub running: Version,
    pub channel: UpdateChannel,
    /// The last look (UTC), `None` before the first.
    pub look: Option<UnixSecs>,
    pub result: Option<LookStatus>,
    pub offer: Option<Offer>,
}

impl UpdateShown {
    /// What `flow` offers a device running `running`.
    pub fn of(flow: &Flow, running: Version) -> UpdateShown {
        let offers = flow.offers(&running);
        let release = offers.release.map(|o| Offer {
            version: o.version,
            source: Source::Release {
                published: o.published,
                size: None,
            },
        });
        let card = offers.card.map(|c| Offer {
            version: c.version,
            source: Source::CardFile,
        });
        let state = flow.state();
        UpdateShown {
            running,
            channel: state.channel,
            look: state.look,
            result: state.result,
            offer: pick(release, card),
        }
    }

    /// The version the row puts on its chip.
    pub fn offered(&self) -> Option<&Version> {
        self.offer.as_ref().map(|o| &o.version)
    }

    /// A short on the card: `START`, `RESUME` for a kept part, nothing without an offer.
    pub fn start_label(&self) -> Option<Label> {
        self.offer.as_ref().map(|o| match o.source {
            Source::Paused { .. } => Label::Resume,
            _ => Label::Start,
        })
    }
}

/// The newer of the two, the card file on a tie.
fn pick(release: Option<Offer>, card: Option<Offer>) -> Option<Offer> {
    match (release, card) {
        (Some(release), Some(card)) if release.version > card.version => Some(release),
        (release, None) => release,
        (_, card) => card,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::update::flow::store::{StoredOffer, UpdState};

    fn v(text: &str) -> Version {
        Version::parse(text).unwrap_or_else(|_| Version::new(0, 0, 0))
    }

    fn offer(version: &str, source: Source) -> Offer {
        Offer {
            version: v(version),
            source,
        }
    }

    fn release(version: &str) -> Offer {
        offer(
            version,
            Source::Release {
                published: None,
                size: None,
            },
        )
    }

    #[test]
    fn the_newer_offer_wins_and_the_card_file_on_a_tie() {
        let card = || Some(offer("0.2.0", Source::CardFile));
        assert_eq!(pick(Some(release("0.3.0")), card()), Some(release("0.3.0")));
        assert_eq!(pick(Some(release("0.2.0")), card()), card());
        assert_eq!(pick(Some(release("0.1.5")), card()), card());
        assert_eq!(pick(None, card()), card());
        assert_eq!(pick(Some(release("0.2.0")), None), Some(release("0.2.0")));
        assert_eq!(pick(None, None), None);
    }

    #[test]
    fn the_flow_gives_the_stored_offer_the_last_look_and_the_channel() {
        let look = UnixSecs::from_stamp(1_800_000_000);
        let flow = Flow::new(UpdState {
            look,
            result: Some(LookStatus::Answered),
            offer: Some(StoredOffer {
                version: v("0.2.0"),
                published: look,
                notes_url: None,
            }),
            ..UpdState::default()
        });
        let shown = UpdateShown::of(&flow, v("0.1.0"));
        assert_eq!(shown.offered(), Some(&v("0.2.0")));
        assert_eq!(shown.look, look);
        assert_eq!(shown.channel, UpdateChannel::Stable);
        assert_eq!(shown.start_label(), Some(Label::Start));
        let current = UpdateShown::of(&flow, v("0.2.0"));
        assert_eq!(
            current.offer, None,
            "an offer the device already runs is gone"
        );
        assert_eq!(current.start_label(), None);
    }

    #[test]
    fn a_kept_part_is_resumed() {
        let shown = UpdateShown {
            running: v("0.1.0"),
            channel: UpdateChannel::Stable,
            look: None,
            result: None,
            offer: Some(offer("0.2.0", Source::Paused { have: 1, size: 2 })),
        };
        assert_eq!(shown.start_label(), Some(Label::Resume));
    }
}
