// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `SENDING ›`'s three pages in the application: the transcription's page, the outlet's and the
//! connections', the page on show, B short `DOWN` and A short `UP` (the labels come from
//! `LabelState.card` as the memo card's), the outlet's two lines as the page shows them
//! (`App::outlet_status`) with the last delivery's time in the device's zone, and each connection's
//! status (`App::conn_cards`). Nothing here draws a toast: a failed try or a problem shows in the
//! card and the page only.
//!
//! `sending_view`, `outlet_card` and `conn_cards` build the card's data; the gesture is B short
//! DOWN and A short UP through `LabelState.card`; `SendingView { stops, outlet, conns, page, .. }`
//! is the view and `screens/card.rs` draws the three pages.

use super::{App, Effect, Screen};
use crate::connect::{Slot, Status};
use crate::gesture::{Gesture, GestureKind, Target};
use crate::outlet::state::Note;
use crate::settings::sending::{ConnCard, OutletCard, Stamp, PAGES};
use crate::view::SendingView;

impl App {
    /// The `SENDING ›` card's view.
    pub(super) fn sending_view(&self) -> SendingView {
        SendingView {
            stops: self.sending_stops(),
            outlet: self.outlet_card(),
            conns: self.conn_cards(),
            page: self.sending_page.min(PAGES - 1),
            battery: self.shown_battery(),
            rail: self.rail,
            glyph: Default::default(),
        }
    }

    /// The outlet's state and last delivery as the card says them (the page shows the same
    /// status). The time of the last delivery needs the local time of both it and now: with the clock or the
    /// zone not set it is left out.
    pub fn outlet_card(&self) -> OutletCard {
        let status = self.outlet_status();
        let stamp = match status.note {
            Note::Last { at, .. } => self
                .tz
                .local_from_utc(at)
                .zip(self.local_now())
                .map(|(at, now)| Stamp::of(&at, &now)),
            _ => None,
        };
        OutletCard { status, stamp }
    }

    /// Each connection as the card's connection page and the page's Connections group show it: the
    /// status from the settings, the state on the card and the cached count of what waits, the last read in the device's zone.
    pub fn conn_cards(&self) -> [ConnCard; 2] {
        Slot::ALL.map(|slot| {
            let settings = self.connection(slot);
            let status = Status::of(settings, self.conn_state(slot), self.conn_waiting(slot));
            let read = match status.line {
                crate::connect::Line::Connected {
                    last_read: Some(at),
                    ..
                } => self
                    .tz
                    .local_from_utc(at)
                    .zip(self.local_now())
                    .map(|(at, now)| Stamp::of(&at, &now)),
                _ => None,
            };
            ConnCard {
                slot,
                kind: settings.map(|s| s.kind),
                status,
                read,
            }
        })
    }

    /// The page on show and the page count while the card is open: `Some` only on `SENDING ›`.
    pub(super) fn sending_place(&self) -> Option<(usize, usize)> {
        (self.screen == Screen::Sending).then(|| (self.sending_page.min(PAGES - 1), PAGES))
    }

    /// B short is the next page, A short the previous; the labels give each only where it acts, and
    /// the dispatch has dropped the others (A long is BACK).
    pub(super) fn sending_gesture(&mut self, gesture: Gesture, fx: &mut Vec<Effect>) {
        let to = match (gesture.target, gesture.kind) {
            (Target::A, GestureKind::Short) => self.sending_page.saturating_sub(1),
            (Target::B, GestureKind::Short) => (self.sending_page + 1).min(PAGES - 1),
            _ => return,
        };
        if to != self.sending_page {
            self.sending_page = to;
            fx.push(Effect::Render);
        }
    }

    /// Runs at the end of every event: the card opens on its first page.
    pub(super) fn sending_settle(&mut self) {
        if self.screen != Screen::Sending {
            self.sending_page = 0;
        }
    }
}
