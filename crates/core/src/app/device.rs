// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `UPDATE ›` and `ABOUT ›` in the application: what the executor told about the update (`set_update_state`, which makes `UpdateShown::of` of the `Flow`, or `set_update`) and about the
//! device (`set_about`, once at start), the rows' presence in the tree (`settings_present`: none before its facts came), the
//! `UPDATE` card (A short `START`/`RESUME` asks the install's question, `app/install.rs`; B short `CHECK` is Check now) and `ABOUT ›`'s pages (B short the
//! next, A short the previous, as `SENDING ›`'s).
//!
//! A card whose facts are taken away while it is open is left at the end of the event (`device_settle`).

use super::{App, Effect, Screen};
use crate::about::AboutFacts;
use crate::gesture::{Gesture, GestureKind, Target};
use crate::nav::Label;
use crate::settings::sending::Stamp;
use crate::settings::tree::Present;
use crate::time::Millis;
use crate::update::shown::{Source, UpdateShown};
use crate::view::{AboutView, UpdateView};

/// What the application keeps of the two rows.
#[derive(Debug, Default)]
pub(super) struct DeviceFlow {
    pub(super) update: Option<UpdateShown>,
    pub(super) about: Option<AboutFacts>,
    /// The page of `ABOUT ›` on show.
    about_page: usize,
}

impl App {
    /// The update as the `UPDATE ›` row and its card show it; `None` (the default) leaves the row out of the tree. The
    /// executor calls it at start and whenever its `Flow` changes; it draws nothing by itself.
    pub fn set_update(&mut self, update: Option<UpdateShown>) {
        self.device.update = update;
    }

    /// The chip's state, A's and B's versions and the trusted keys, once at start: `ABOUT ›` joins the tree.
    pub fn set_about(&mut self, about: AboutFacts) {
        self.device.about = Some(about);
    }

    /// The facts `ABOUT ›` shows, for the page's keys card; `None` before the executor gave them.
    pub fn about_facts(&self) -> Option<&AboutFacts> {
        self.device.about.as_ref()
    }

    /// The chip has secure boot on: its eFuse slots are the keys, none is added or removed from the settings.
    pub(super) fn chip_locked(&self) -> bool {
        self.device
            .about
            .as_ref()
            .and_then(|about| about.chip.as_ref())
            .is_some_and(|chip| chip.secure_boot)
    }

    /// The owner's key was stored or removed on an open device: `ABOUT ›` lists it, and a card file that was refused
    /// for its key is looked at again (the reported list is forgotten, the scan runs on the store thread).
    pub(super) fn owner_key_stored(
        &mut self,
        now: Millis,
        digest: Option<[u8; 32]>,
        fx: &mut Vec<Effect>,
    ) {
        if let Some(about) = self.device.about.as_mut() {
            about.set_owner(digest);
        }
        if digest.is_some() {
            self.forget_bad_card_files(fx);
        }
        if self.screen == Screen::About {
            self.render_if_ready(now, fx);
        }
    }

    /// The rows that are in the settings tree now.
    pub fn settings_present(&self) -> Present {
        Present {
            update: self.device.update.is_some(),
            about: self.device.about.is_some(),
            lock: self.lock_on().is_some(),
            chip_closed: self.chip_closed(),
            drive_row: self.drive_mode() == Some(super::DriveMode::Row),
        }
    }

    /// The chip was read and is not open: `USB FLASH` is out of `RESET ›`. A chip that could not be read, or facts that have not
    /// come, leave the row where it was.
    pub(super) fn chip_closed(&self) -> bool {
        self.device
            .about
            .as_ref()
            .and_then(|about| about.chip.as_ref())
            .is_some_and(|chip| !chip.usb_flash_offered())
    }

    /// The `UPDATE` card's view: the times in the device's zone.
    pub(super) fn update_view(&self) -> Option<UpdateView> {
        let shown = self.device.update.clone()?;
        let now = self.local_now();
        let looked = shown
            .look
            .and_then(|at| self.tz.local_from_utc(at))
            .zip(now)
            .map(|(at, now)| Stamp::of(&at, &now));
        let published = shown.offer.as_ref().and_then(|offer| match offer.source {
            Source::Release { published, .. } => {
                published.and_then(|at| self.tz.local_from_utc(at))
            }
            _ => None,
        });
        Some(UpdateView {
            shown,
            looked,
            published,
            battery: self.shown_battery(),
            rail: self.rail,
            glyph: Default::default(),
        })
    }

    /// The `ABOUT ›` card's view.
    pub(super) fn about_view(&self) -> Option<AboutView> {
        let facts = self.device.about.clone()?;
        let page = self.device.about_page.min(facts.pages() - 1);
        Some(AboutView {
            facts,
            page,
            battery: self.shown_battery(),
            rail: self.rail,
            glyph: Default::default(),
        })
    }

    /// The `UPDATE` card's A short, for the labels: `START`, `RESUME`, nothing without an offer.
    pub(super) fn update_start_label(&self) -> Option<Label> {
        if self.screen != Screen::Update {
            return None;
        }
        self.device
            .update
            .as_ref()
            .and_then(UpdateShown::start_label)
    }

    /// The page on show and the page count while `ABOUT ›` is open.
    pub(super) fn about_place(&self) -> Option<(usize, usize)> {
        if self.screen != Screen::About {
            return None;
        }
        let pages = self.device.about.as_ref()?.pages();
        Some((self.device.about_page.min(pages - 1), pages))
    }

    /// A short starts the offer, B short is Check now; the labels have dropped A short without an offer.
    pub(super) fn update_gesture(&mut self, gesture: Gesture, fx: &mut Vec<Effect>) {
        let now = self.last_now;
        match (gesture.target, gesture.kind) {
            (Target::A, GestureKind::Short) => self.install_ask(now, fx),
            (Target::B, GestureKind::Short) => {
                self.look_check_now(now, fx);
            }
            _ => {}
        }
    }

    /// B short is the next page, A short the previous; each is labelled only where it acts.
    pub(super) fn about_gesture(&mut self, gesture: Gesture, fx: &mut Vec<Effect>) {
        let Some((page, pages)) = self.about_place() else {
            return;
        };
        let to = match (gesture.target, gesture.kind) {
            (Target::A, GestureKind::Short) => page.saturating_sub(1),
            (Target::B, GestureKind::Short) => (page + 1).min(pages - 1),
            _ => return,
        };
        if to != page {
            self.device.about_page = to;
            fx.push(Effect::Render);
        }
    }

    /// Runs at the end of every event: `ABOUT ›` opens on its first page, and a card whose facts are gone is left.
    pub(super) fn device_settle(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        if self.screen != Screen::About {
            self.device.about_page = 0;
        }
        let gone = match self.screen {
            Screen::Update => self.device.update.is_none(),
            Screen::About => self.device.about.is_none(),
            _ => false,
        };
        if gone {
            self.back(now, fx);
        }
    }
}
