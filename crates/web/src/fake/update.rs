// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The fake device's updates: the view a test sets, the answers of a pick and of a start, and a
//! record of what the page asked (Check now, channel changes, picks, starts).
//!
//! `FakeBackend::{set_update_view, set_update_pick, set_update_start, set_update_check_reply,
//! update_checks, update_picks, update_starts, update_channels}`.

use std::sync::Mutex;

use nota_core::params::UpdateChannel;
use nota_core::web::WebReply;

use super::FakeBackend;
use crate::backend::{UpdateAnswer, UpdateStart, UpdateView};

#[derive(Debug)]
pub(super) struct UpdateFake {
    view: Mutex<Option<UpdateView>>,
    check_reply: Mutex<WebReply>,
    pick: Mutex<UpdateAnswer>,
    start: Mutex<UpdateAnswer>,
    checks: Mutex<usize>,
    view_reads: Mutex<usize>,
    picks: Mutex<Vec<UpdateStart>>,
    starts: Mutex<Vec<UpdateStart>>,
    channels: Mutex<Vec<UpdateChannel>>,
}

impl Default for UpdateFake {
    fn default() -> UpdateFake {
        UpdateFake {
            view: Mutex::new(None),
            check_reply: Mutex::new(WebReply::Saved),
            pick: Mutex::new(Ok(())),
            start: Mutex::new(Ok(())),
            checks: Mutex::new(0),
            view_reads: Mutex::new(0),
            picks: Mutex::new(Vec::new()),
            starts: Mutex::new(Vec::new()),
            channels: Mutex::new(Vec::new()),
        }
    }
}

fn held<T>(cell: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    cell.lock().unwrap_or_else(|e| e.into_inner())
}

impl FakeBackend {
    /// What the Update section shows; `None` is a device without updates.
    pub fn set_update_view(&self, view: Option<UpdateView>) {
        *held(&self.update.view) = view;
    }

    /// A device with a release on offer, a list, a kept previous version and an asset address that
    /// carries a token: what the secrecy
    /// sweeps and the dev server show.
    pub fn set_update_sample(&self) {
        self.set_open_device();
        use nota_core::time::UnixSecs;
        use nota_core::update::manifest::releases::{Asset, Release};
        use nota_core::update::version::Version;
        let version = |minor: u32| Version::new(0, minor, 0);
        let release = |minor: u32| Release {
            tag: format!("v0.{minor}.0"),
            version: version(minor),
            name: None,
            prerelease: false,
            published: Some(UnixSecs::new(1_792_000_000)),
            notes_url: Some(format!(
                "https://github.com/microNOTA/microNOTA/releases/tag/v0.{minor}.0"
            )),
            manifest: Asset {
                url: "https://assets.example.invalid/m.json?token=ASSET-TOKEN".to_string(),
                size: 600,
            },
            firmware: Asset {
                url: "https://assets.example.invalid/f.bin?token=ASSET-TOKEN".to_string(),
                size: 1_000_000,
            },
        };
        self.set_update_view(Some(UpdateView {
            running: version(2),
            updater: Some(1),
            channel: UpdateChannel::Stable,
            look: Some(UnixSecs::new(1_792_000_000)),
            result: Some(nota_core::update::flow::store::LookStatus::Answered),
            offered: None,
            card: None,
            failed: Vec::new(),
            previous: Some(version(1)),
            releases: vec![release(3), release(2), release(1)],
        }));
    }

    /// The answer of every pick from now on.
    pub fn set_update_pick(&self, answer: UpdateAnswer) {
        *held(&self.update.pick) = answer;
    }

    /// The answer of every start from now on.
    pub fn set_update_start(&self, answer: UpdateAnswer) {
        *held(&self.update.start) = answer;
    }

    /// The answer of **Check now**.
    pub fn set_update_check_reply(&self, reply: WebReply) {
        *held(&self.update.check_reply) = reply;
    }

    /// How many times the page asked for **Check now**.
    pub fn update_checks(&self) -> usize {
        *held(&self.update.checks)
    }

    /// How many times the page read the view (an application read: only the Updates section may).
    pub fn update_view_reads(&self) -> usize {
        *held(&self.update.view_reads)
    }

    /// The picks the page made, in order.
    pub fn update_picks(&self) -> Vec<UpdateStart> {
        held(&self.update.picks).clone()
    }

    /// The starts the page asked for, in order.
    pub fn update_starts(&self) -> Vec<UpdateStart> {
        held(&self.update.starts).clone()
    }

    /// The channels the page stored, in order.
    pub fn update_channels(&self) -> Vec<UpdateChannel> {
        held(&self.update.channels).clone()
    }

    pub(super) fn update_view_now(&self) -> Option<UpdateView> {
        *held(&self.update.view_reads) += 1;
        held(&self.update.view).clone()
    }

    pub(super) fn update_check_asked(&self) -> WebReply {
        *held(&self.update.checks) += 1;
        *held(&self.update.check_reply)
    }

    pub(super) fn update_channel_asked(&self, channel: UpdateChannel) -> WebReply {
        held(&self.update.channels).push(channel);
        if let Some(view) = held(&self.update.view).as_mut() {
            view.channel = channel;
        }
        WebReply::Saved
    }

    pub(super) fn update_picked(&self, start: &UpdateStart) -> UpdateAnswer {
        held(&self.update.picks).push(start.clone());
        *held(&self.update.pick)
    }

    pub(super) fn update_started(&self, start: &UpdateStart) -> UpdateAnswer {
        held(&self.update.starts).push(start.clone());
        *held(&self.update.start)
    }
}
