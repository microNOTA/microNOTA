// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A provider whose build feature is off cannot be connected: no event starts a sign-in, a client app is not kept, and a
//! connection of that kind that an older build stored does not sync. Each test checks the kind against `Kind::offered`, so
//! the same test says "refused" in a product build and "works" in a build with the feature.

use super::reminder::NOON;
use super::*;
use crate::connect::oauth::Connect;
use crate::connect::{
    ClientIds, ConnEvent, ConnSettings, ConnState, Epoch, Kind, ListChoice, Seeds, SignView, Slot,
};
use crate::settings::ZoneName;
use crate::web::{Ticket, WebEvent, WebReply};

/// A row that was set up and has its list chosen.
fn chosen(kind: Kind, epoch: Epoch) -> ConnState {
    let mut state = ConnState::new(kind, epoch, UnixSecs::new(0));
    state.lists.push(ListChoice {
        id: "L-default".to_owned(),
        name: "Tasks".to_owned(),
        project: 1,
        default: true,
        cursor: None,
    });
    state
}

const OAUTH: [Kind; 2] = [Kind::Microsoft, Kind::Google];

fn ids() -> ClientIds {
    let mut ids = ClientIds::default();
    ids.set(Kind::Google, "client-id-1").expect("an id");
    ids.set(Kind::Microsoft, "client-id-2").expect("an id");
    ids
}

fn connect_reply(rig: &mut Rig, kind: Kind) -> WebReply {
    let fx = rig.send(
        0,
        Event::Web(WebEvent::ConnConnect {
            ticket: Ticket::new(1),
            connect: Connect {
                slot: Slot::Cal,
                kind,
                both: false,
            },
            host: Some("nota.local".to_owned()),
            own: "192.168.1.9".to_owned(),
            seeds: Seeds::new(std::array::from_fn(|i| 100 + i as u64)),
        }),
    );
    fx.iter()
        .find_map(|e| match e {
            Effect::WebReply(t, reply) if *t == Ticket::new(1) => Some(*reply),
            _ => None,
        })
        .expect("an answer")
}

#[test]
fn a_sign_in_starts_only_for_an_offered_provider_even_with_its_client_id_stored() {
    for kind in OAUTH {
        let mut rig = Rig::new(boot());
        rig.app.set_client_ids(ids());
        let expected = if kind.offered() {
            WebReply::Saved
        } else {
            WebReply::Failed
        };
        assert_eq!(connect_reply(&mut rig, kind), expected, "{kind:?}");
        assert_eq!(
            rig.app.conn_authorize_url().is_some(),
            kind.offered(),
            "{kind:?}: an address is made only for an offered provider"
        );
        if !kind.offered() {
            assert_eq!(rig.app.conn_sign(), SignView::Idle, "{kind:?}");
        }
    }
}

#[test]
fn a_client_app_is_kept_only_for_an_offered_provider() {
    let mut rig = Rig::new(boot());
    for kind in OAUTH {
        rig.app.client_app_stored(kind, "an-id", "", false);
        assert_eq!(
            rig.app.client_ids().get(kind).is_some(),
            kind.offered(),
            "{kind:?}"
        );
    }
}

#[test]
fn a_stored_connection_of_a_provider_that_is_not_offered_does_not_sync() {
    for kind in OAUTH {
        let mut rig = Rig::new(boot());
        rig.app.set_utc(Some(UnixSecs::new(NOON)));
        rig.app
            .set_zone_name(Some(ZoneName::parse("UTC").expect("a zone")));
        let epoch = Epoch::new(0x3f9a_1c22).expect("an epoch");
        rig.app
            .set_connections([None, Some(ConnSettings::new(kind, epoch))]);
        rig.start(0);
        rig.store(300, StoreEvent::Index(None));
        rig.store(
            350,
            StoreEvent::Conn(ConnEvent::Loaded {
                slot: Slot::Task,
                state: Ok(Box::new(chosen(kind, epoch))),
            }),
        );
        assert_eq!(
            rig.app.conn_work().slot(Slot::Task).ready,
            kind.offered(),
            "{kind:?}"
        );
    }
}

#[test]
fn a_stored_caldav_connection_is_ready_whatever_is_offered() {
    let mut rig = Rig::new(boot());
    rig.app.set_utc(Some(UnixSecs::new(NOON)));
    rig.app
        .set_zone_name(Some(ZoneName::parse("UTC").expect("a zone")));
    let epoch = Epoch::new(0x3f9a_1c22).expect("an epoch");
    let mut settings = ConnSettings::new(Kind::CalDav, epoch);
    settings.url = "https://dav.example.com/".to_owned();
    settings.user = "me".to_owned();
    rig.app.set_connections([None, Some(settings)]);
    rig.start(0);
    rig.store(300, StoreEvent::Index(None));
    rig.store(
        350,
        StoreEvent::Conn(ConnEvent::Loaded {
            slot: Slot::Task,
            state: Ok(Box::new(ConnState::new(
                Kind::CalDav,
                epoch,
                UnixSecs::new(0),
            ))),
        }),
    );
    assert!(rig.app.conn_work().slot(Slot::Task).ready);
}

/// The product configuration says it in one place: nothing but CalDAV, and the locked install not spoken of.
#[cfg(not(any(
    feature = "microsoft-connector",
    feature = "google-connector",
    feature = "locked-install"
)))]
#[test]
fn a_build_without_the_features_offers_caldav_alone() {
    assert_eq!(Kind::offered_kinds().collect::<Vec<_>>(), [Kind::CalDav]);
    let said = [
        Kind::any_oauth_offered(),
        crate::chip::LOCKED_INSTALL_OFFERED,
    ];
    assert_eq!(said, [false, false]);
}

#[cfg(all(
    feature = "microsoft-connector",
    feature = "google-connector",
    feature = "locked-install"
))]
#[test]
fn a_build_with_the_features_offers_every_provider() {
    assert_eq!(Kind::offered_kinds().collect::<Vec<_>>(), Kind::ALL);
    let said = [
        Kind::any_oauth_offered(),
        crate::chip::LOCKED_INSTALL_OFFERED,
    ];
    assert_eq!(said, [true, true]);
}
