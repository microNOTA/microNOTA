// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `UPDATE ›` and `ABOUT ›` in the application: no row before its facts came, the rows' place and values, the `UPDATE` card's labels and commands, `ABOUT ›`'s
//! pages, A long back to the row.

use super::*;
use crate::about::{trusted_keys, AboutFacts, KeyName};
use crate::chip::{ChipState, Fuses};
use crate::nav::{Label, Rail};
use crate::params::UpdateChannel;
use crate::settings::sending::Day;
use crate::settings::tree::{self, Present, SettingsLevel};
use crate::update::flow::store::{LookStatus, StoredOffer, UpdState};
use crate::update::shown::{Offer, Source, UpdateShown};
use crate::update::version::Version;
use crate::view::{AboutView, SettingKey, SettingValue, UpdateView};

const UTC: i64 = 1_790_000_000;

pub(super) fn device() -> Rig {
    let mut rig = Rig::new(boot());
    rig.app.set_organise(false);
    rig.app.set_utc(Some(UnixSecs::new(UTC)));
    rig.start(0);
    rig.load(1_000, 3);
    rig
}

fn shown(offer: Option<Offer>) -> UpdateShown {
    UpdateShown {
        running: Version::new(0, 1, 0),
        channel: UpdateChannel::Stable,
        look: Some(UnixSecs::new(UTC - 600)),
        result: Some(LookStatus::Answered),
        offer,
    }
}

fn offer(source: Source) -> Option<Offer> {
    Some(Offer {
        version: Version::new(0, 2, 0),
        source,
    })
}

fn facts(keys: usize) -> AboutFacts {
    let chip = ChipState::from_fuses(&Fuses::default());
    let built_in = [
        (KeyName::Project, [1; 32]),
        (KeyName::Backup, [2; 32]),
        (KeyName::Development, [3; 32]),
    ];
    let keys = trusted_keys(
        Some(&chip),
        &built_in[..keys.min(3)],
        (keys > 3).then_some([4; 32]),
    );
    AboutFacts {
        chip: Some(chip),
        firmware: "0.1.0",
        updater: Some(1),
        keys,
    }
}

fn top(rig: &Rig) -> &'static [SettingKey] {
    tree::rows(SettingsLevel::Top, &rig.app.ui, rig.app.settings_present())
}

/// Settings opened and B long on `key`.
pub(super) fn open_row(rig: &mut Rig, key: SettingKey, t: u64) {
    rig.chord_long(t);
    let row = top(rig)
        .iter()
        .position(|k| *k == key)
        .expect("the row is in the tree");
    for i in 0..row {
        rig.short(Button::B, t + 1_000 + i as u64 * 600);
    }
    assert_eq!(rig.app.path().current().cursor, row);
    rig.long(Button::B, t + 1_000 + row as u64 * 600 + 700);
}

fn update_card(rig: &Rig) -> UpdateView {
    match rig.view() {
        ViewModel::Update(view) => view,
        other => panic!("expected the UPDATE card, got {other:?}"),
    }
}

fn about_card(rig: &Rig) -> AboutView {
    match rig.view() {
        ViewModel::About(view) => view,
        other => panic!("expected the ABOUT card, got {other:?}"),
    }
}

fn updates(fx: &[Effect]) -> Vec<UpdateCmd> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Update(cmd) => Some(cmd.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn neither_row_is_in_the_tree_before_the_executor_gave_its_facts() {
    let mut rig = device();
    assert_eq!(rig.app.settings_present(), Present::NONE);
    rig.chord_long(10_000);
    let keys: Vec<_> = match rig.view() {
        ViewModel::Settings(view) => view.rows.iter().map(|r| r.key).collect(),
        other => panic!("{other:?}"),
    };
    assert!(!keys.contains(&SettingKey::Update));
    assert!(!keys.contains(&SettingKey::About));
    assert_eq!(keys.last(), Some(&SettingKey::Menu(SettingsLevel::Reset)));
}

#[test]
fn the_rows_join_after_web_ui_and_last_with_the_running_or_the_offered_version() {
    let mut rig = device();
    rig.app.set_update(Some(shown(None)));
    rig.app.set_about(facts(2));
    assert_eq!(
        rig.app.settings_present(),
        Present {
            lock: false,
            ..Present::ALL
        }
    );
    rig.chord_long(10_000);
    let ViewModel::Settings(view) = rig.view() else {
        panic!("Settings");
    };
    let web = view.rows.iter().position(|r| r.key == SettingKey::WebUi);
    let update = web.and_then(|i| view.rows.get(i + 1)).expect("UPDATE ›");
    assert_eq!(
        update.value,
        SettingValue::Update {
            running: Version::new(0, 1, 0),
            offered: None
        }
    );
    assert_eq!(view.rows.last().map(|r| r.key), Some(SettingKey::About));
    assert_eq!(
        view.rows.last().map(|r| &r.value),
        Some(&SettingValue::Menu)
    );
    rig.app.set_update(Some(shown(offer(Source::CardFile))));
    let ViewModel::Settings(view) = rig.view() else {
        panic!("Settings");
    };
    let row = view.rows.iter().find(|r| r.key == SettingKey::Update);
    assert_eq!(
        row.map(|r| &r.value),
        Some(&SettingValue::Update {
            running: Version::new(0, 1, 0),
            offered: Some(Version::new(0, 2, 0))
        })
    );
}

#[test]
fn the_update_card_offers_start_and_check_and_sends_the_owners_commands() {
    let mut rig = device();
    rig.send(500, Event::BatterySamples(vec![1_950; 21]));
    rig.app.set_update_state(
        UpdState {
            look: Some(UnixSecs::new(UTC - 600)),
            result: Some(LookStatus::Answered),
            offer: Some(StoredOffer {
                version: Version::new(0, 2, 0),
                published: Some(UnixSecs::new(UTC - 86_400 * 3)),
                notes_url: None,
            }),
            ..UpdState::default()
        },
        Version::new(0, 1, 0),
        Some(1),
    );
    open_row(&mut rig, SettingKey::Update, 10_000);
    assert_eq!(rig.app.screen(), Screen::Update);
    let labels = rig.app.labels();
    assert_eq!(labels.a, [Some(Label::Start), Some(Label::Back)]);
    assert_eq!(labels.b, [Some(Label::Check), None]);
    assert_eq!(rig.app.rail(), Rail::Slim);
    let card = update_card(&rig);
    assert_eq!(card.looked.map(|s| s.day), Some(Day::Today));
    assert!(card.published.is_some());
    let fx = rig.short(Button::A, 30_000);
    assert!(
        updates(&fx).is_empty(),
        "A short asks the question first; the install is `install.rs`'s"
    );
    assert!(matches!(
        rig.view(),
        ViewModel::InstallDialog(ref view) if view.version == Version::new(0, 2, 0)
    ));
    rig.short(Button::B, 31_000);
    assert_eq!(rig.app.screen(), Screen::Update, "NO returns to the card");
    let fx = rig.short(Button::B, 32_000);
    assert!(
        updates(&fx).is_empty(),
        "Check now is the application's own, `look.rs`"
    );
    let fx = rig.long(Button::B, 33_000);
    assert!(updates(&fx).is_empty(), "B long is unlabelled");
    rig.long(Button::A, 36_000);
    assert_eq!(rig.app.screen(), Screen::SETTINGS);
    let row = top(&rig).iter().position(|k| *k == SettingKey::Update);
    assert_eq!(Some(rig.app.path().current().cursor), row);
}

#[test]
fn without_an_offer_a_short_does_nothing_and_a_kept_part_resumes() {
    let mut rig = device();
    rig.app.set_update(Some(shown(None)));
    open_row(&mut rig, SettingKey::Update, 10_000);
    assert_eq!(rig.app.labels().a, [None, Some(Label::Back)]);
    let fx = rig.short(Button::A, 30_000);
    assert!(updates(&fx).is_empty());
    rig.app.set_update(Some(shown(offer(Source::Paused {
        have: 1_887_436,
        size: 4_587_520,
    }))));
    assert_eq!(rig.app.labels().a, [Some(Label::Resume), Some(Label::Back)]);
}

#[test]
fn the_card_is_left_when_its_facts_are_taken_away() {
    let mut rig = device();
    rig.app.set_update(Some(shown(None)));
    open_row(&mut rig, SettingKey::Update, 10_000);
    rig.app.set_update(None);
    rig.short(Button::B, 30_000);
    assert_eq!(rig.app.screen(), Screen::SETTINGS);
}

#[test]
fn about_walks_its_pages_with_the_shorts_and_opens_on_the_first() {
    let mut rig = device();
    rig.app.set_about(facts(4));
    open_row(&mut rig, SettingKey::About, 10_000);
    assert_eq!(rig.app.screen(), Screen::About);
    assert_eq!(rig.app.rail(), Rail::Slim);
    assert_eq!(about_card(&rig).page, 0);
    assert_eq!(
        about_card(&rig).facts.pages(),
        3,
        "four keys make a third page"
    );
    assert_eq!(rig.app.labels().a, [None, Some(Label::Back)]);
    assert_eq!(rig.app.labels().b, [Some(Label::Down), None]);
    rig.short(Button::B, 30_000);
    rig.short(Button::B, 31_000);
    assert_eq!(about_card(&rig).page, 2);
    assert_eq!(rig.app.labels().b, [None, None]);
    assert_eq!(rig.app.labels().a, [Some(Label::Up), Some(Label::Back)]);
    rig.short(Button::A, 32_000);
    assert_eq!(about_card(&rig).page, 1);
    rig.long(Button::A, 33_000);
    assert_eq!(rig.app.screen(), Screen::SETTINGS);
    rig.long(Button::B, 35_000);
    assert_eq!(about_card(&rig).page, 0, "opened again on its first page");
}

/// Home carries the update mark exactly while a release is on offer.
#[test]
fn home_shows_the_update_mark_only_with_an_offer() {
    let home = |rig: &Rig| match rig.view() {
        ViewModel::Home(view) => view.update,
        other => panic!("expected Home, got {other:?}"),
    };
    let mut rig = device();
    assert!(!home(&rig), "no facts yet");
    rig.app.set_update(Some(shown(None)));
    assert!(!home(&rig), "up to date");
    rig.app.set_update(Some(shown(offer(Source::CardFile))));
    assert!(home(&rig), "a card file is an offer too");
    rig.app.set_update(Some(shown(None)));
    assert!(!home(&rig), "the offer is gone");
}

/// A chip with secure boot, flash encryption, JTAG off and the secure download mode: what the lock-down leaves.
fn locked_chip() -> ChipState {
    ChipState::from_fuses(&Fuses {
        secure_boot_en: true,
        spi_boot_crypt_cnt: 0b001,
        dis_pad_jtag: true,
        dis_usb_jtag: true,
        enable_security_download: true,
        ..Fuses::default()
    })
}

/// The keys of the `RESET ›` level as it is drawn, reached through the tree.
fn reset_keys(rig: &mut Rig) -> Vec<SettingKey> {
    open_row(rig, SettingKey::Menu(SettingsLevel::Reset), 10_000);
    match rig.view() {
        ViewModel::Settings(view) => {
            assert_eq!(view.level, SettingsLevel::Reset);
            view.rows.iter().map(|r| r.key).collect()
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn usb_flash_is_in_reset_on_an_open_chip_before_the_facts_came_and_on_an_unread_chip() {
    let mut rig = device();
    assert!(!rig.app.settings_present().chip_closed);
    assert_eq!(reset_keys(&mut rig).last(), Some(&SettingKey::UsbFlash));
    let mut rig = device();
    rig.app.set_about(facts(2));
    assert_eq!(reset_keys(&mut rig).last(), Some(&SettingKey::UsbFlash));
    let mut rig = device();
    rig.app.set_about(AboutFacts {
        chip: None,
        ..facts(2)
    });
    assert_eq!(reset_keys(&mut rig).last(), Some(&SettingKey::UsbFlash));
}

#[test]
fn usb_flash_is_not_in_reset_on_a_locked_or_a_partly_locked_chip() {
    let partial = Fuses {
        secure_boot_en: true,
        ..Fuses::default()
    };
    for chip in [locked_chip(), ChipState::from_fuses(&partial)] {
        let mut rig = device();
        rig.app.set_about(AboutFacts {
            chip: Some(chip),
            ..facts(2)
        });
        assert!(rig.app.settings_present().chip_closed);
        let keys = reset_keys(&mut rig);
        assert!(!keys.contains(&SettingKey::UsbFlash), "{keys:?}");
        assert_eq!(keys.len(), 3, "the other three stay");
    }
}
