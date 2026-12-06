// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The card and drive sheet: "Card not readable" with its two choices as pills (a plain or another device's card
//! with encryption on, an encrypted card with it off), the two confirmations that format and the formatting, Home's
//! inverted `PLAIN CARD` chip where `NO ZONE` stands, the ready toast, the reset dialogs' line for an encrypted card, the
//! drive's card (free space, a bar, `USB DRIVE` in the header), "Eject first", `Card repaired`, and the `USB FLASH`
//! question and screen. The pictures are drawn by the real code (`ViewModel::{CardDialog, CardBusy, Drive,
//! CardNotReadable}`, `HomeView.plain_card`, `ToastKind::{CardReady, EjectFirst, CardRepaired}`,
//! `ResetDialogView.encrypted`); only the `USB FLASH` question's words are swapped into the reset dialog's box.

use nota_core::boot::ResetScope;
use nota_core::cardcrypt::{CardFailure, CardFormat, Step, Unreadable};
use nota_core::nav::Rail;
use nota_core::refresh::Tone;
use nota_core::time::LocalTime;
use nota_core::view::{
    CardBusyView, CardDialogView, CardNotReadableView, DriveView, HomeStats, HomeView, MemoCount,
    ResetDialogView, SettingState, SettingsLevel, SettingsView, Span, ToastKind, ToastView,
    ViewModel, WebUi, WifiState, FIRMWARE_VERSION,
};
use nota_core::{BatteryReading, Theme};
use nota_ui::font::{self, Face};
use nota_ui::scene::{Align, Item};
use nota_ui::screens::dialog::reset_dialog;
use nota_ui::screens::drive;
use nota_ui::screens::home::home;
use nota_ui::screens::toast;
use nota_ui::{Scene, EN, SCREEN};

use crate::{need, Fallible, Fixture};

fn battery() -> BatteryReading {
    BatteryReading::new(3900, 82).unwrap_or_else(BatteryReading::none)
}

// --- "Card not readable" ---------------------------------------------------------------------------

/// The real screen for a card of `case`, with encryption on or off.
fn not_readable(case: Unreadable, encrypted: bool) -> Scene {
    nota_ui::view(&ViewModel::CardNotReadable(CardNotReadableView {
        case,
        encrypted,
        battery: battery(),
        glyph: Default::default(),
    }))
}

// --- The confirmations and the formatting -----------------------------------------------------------

/// Settings, the screen the dialogs open over in the sheet.
fn settings_under() -> ViewModel {
    let state = SettingState::new(WifiState::Off { saved: 2 }, WebUi::Off);
    let rows = state.rows(SettingsLevel::Top);
    ViewModel::Settings(SettingsView {
        level: SettingsLevel::Top,
        cursor: 0,
        rows,
        fw: FIRMWARE_VERSION,
        battery: battery(),
        rail: Rail::Expanded,
        glyph: Default::default(),
    })
}

/// The reset dialog as the application opens it while card encryption is on (the line under the question says what happens to the card).
fn reset_dialog_over(scope: ResetScope) -> Scene {
    reset_dialog(
        &ResetDialogView {
            scope,
            encrypted: true,
            under: Box::new(settings_under()),
        },
        &EN,
    )
}

/// A dialog box of the reset dialog's shape with other words (the question's lines, the LABEL title and the line
/// under it), over Settings.
fn confirm(scope: ResetScope, swaps: &[(&str, &str)]) -> Scene {
    let mut scene = reset_dialog(
        &ResetDialogView {
            scope,
            encrypted: false,
            under: Box::new(settings_under()),
        },
        &EN,
    );
    for item in &mut scene.items {
        if let Item::Text { text, .. } = item {
            if let Some((_, to)) = swaps.iter().find(|(from, _)| text == from) {
                *text = (*to).to_string();
            }
        }
    }
    scene
}

/// The download question's three texts, to be swapped for another dialog's.
fn download_words(title: &str, question: [&str; 2], goes: &str) -> Vec<(String, String)> {
    vec![
        (EN.dialog_usb_flash.to_string(), title.to_string()),
        (
            EN.dialog_usb_flash_question[0].to_string(),
            question[0].to_string(),
        ),
        (
            EN.dialog_usb_flash_question[1].to_string(),
            question[1].to_string(),
        ),
        (EN.dialog_usb_flash_goes.to_string(), goes.to_string()),
    ]
}

fn download_dialog(title: &str, question: [&str; 2], goes: &str) -> Scene {
    let owned = download_words(title, question, goes);
    let swaps: Vec<(&str, &str)> = owned
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    confirm(ResetScope::Download, &swaps)
}

/// The formatting: no button works, the card must stay in.
fn formatting(kind: CardFormat, step: Step) -> Scene {
    nota_ui::view(&ViewModel::CardBusy(CardBusyView {
        kind,
        step,
        battery: battery(),
        glyph: Default::default(),
    }))
}

/// `Erase and encrypt it?` / `Erase and format it?` over Settings, where the not-readable card's choices lead.
fn card_confirm(kind: CardFormat) -> Scene {
    nota_ui::view(&ViewModel::CardDialog(CardDialogView {
        kind,
        under: Box::new(settings_under()),
    }))
}

// --- Home's mark -------------------------------------------------------------------------------------

fn home_view(plain_card: bool) -> Fallible<HomeView> {
    Ok(HomeView {
        now: Some(need(LocalTime::new(2026, 10, 22, 14, 32, 0), "now")?),
        memos: MemoCount::Count(47),
        stats: Some(HomeStats {
            tasks: 4,
            events: 3,
        }),
        battery: battery(),
        web: None,
        rail: Rail::Expanded,
        shortcuts: nota_core::nav::LabelState::default().shortcuts,
        glyph: Default::default(),
        timeline: [(10 * 60, 11 * 60), (15 * 60, 16 * 60)]
            .map(|(start, end)| Span { start, end })
            .to_vec(),
        zone_missing: false,
        plain_card,
        saver: false,
        update: false,
    })
}

/// `PLAIN CARD` inverted left of the clock, where `NO ZONE` stands.
fn home_chip() -> Fallible<Scene> {
    Ok(home(&home_view(true)?, &EN))
}

// --- The drive -----------------------------------------------------------------------------------------

/// The drive's card as `screens::drive` draws it: 5.2 of 7.4 GB free, a bar of 3 segments.
fn drive_card(encrypted: bool) -> Scene {
    const GIB: u64 = 1 << 30;
    drive::drive(
        &DriveView {
            free: 5 * GIB + GIB / 5,
            total: 7 * GIB + 2 * GIB / 5,
            encrypted,
            battery: battery(),
            glyph: Default::default(),
        },
        &EN,
    )
}

/// A toast of the application over `under`, as `screens::toast` draws it.
fn real_toast(under: Scene, kind: ToastKind) -> Scene {
    toast::over(under, &ToastView::new(kind), &EN)
}

// --- USB FLASH ------------------------------------------------------------------------------------------

/// The download screen's layout (no chrome): TITLE, then BODY.
fn flash_plain() -> Scene {
    let mut scene = Scene::new(Tone::Light);
    scene.push(Item::line(
        6,
        30,
        SCREEN - 12,
        Align::Center,
        Face::Title,
        "USB flash",
        false,
    ));
    let text = "The computer can install firmware now. To leave: unplug and replug the USB cable. The screen stays as it is.";
    let pitch = Face::Body.metrics().line_height;
    for (i, line) in font::wrap(Face::Body, text, SCREEN - 12, 8)
        .iter()
        .enumerate()
    {
        scene.push(Item::line(
            6,
            72 + i as i32 * pitch,
            SCREEN - 12,
            Align::Center,
            Face::Body,
            line,
            false,
        ));
    }
    scene
}

// --- The fixtures ---------------------------------------------------------------------------------------

pub fn fixtures() -> Fallible<Vec<Fixture>> {
    let mut sheets: Vec<(String, Scene)> = Vec::new();
    let mut add = |name: &str, scene: Scene| sheets.push((format!("card_{name}"), scene));

    // "Card not readable": a plain card and another device's with encryption on, an encrypted one with it off, and a card of no known
    // kind (blank, damaged) with either.
    for (tag, case, encrypted) in [
        ("plain", Unreadable::Plain, true),
        ("foreign", Unreadable::AnotherDevice, true),
        ("encrypted", Unreadable::AnotherDevice, false),
        ("unknown", Unreadable::Unknown, true),
        ("unknown_off", Unreadable::Unknown, false),
    ] {
        add(
            &format!("not_readable_{tag}"),
            not_readable(case, encrypted),
        );
    }

    // The two confirmations and the formatting.
    add("confirm_encrypt", card_confirm(CardFormat::Encrypted));
    add("confirm_plain", card_confirm(CardFormat::Plain));
    add(
        "formatting_encrypt",
        formatting(CardFormat::Encrypted, Step::Header),
    );
    add(
        "formatting_plain",
        formatting(CardFormat::Plain, Step::Format),
    );

    // Home's mark for a plain card while encryption is on, and the ready message.
    add("home_plain", home_chip()?);
    let home_now = home(&home_view(false)?, &EN);
    for (tag, format) in [
        ("encrypted", CardFormat::Encrypted),
        ("plain", CardFormat::Plain),
    ] {
        let under = ViewModel::Home(home_view(false)?);
        let model = ViewModel::Toast {
            under: Box::new(under),
            toast: ToastView::new(ToastKind::CardReady(format)),
        };
        add(&format!("ready_{tag}"), nota_ui::view(&model));
    }

    // Why a format did not finish: each case of `CardFailure` has its own words.
    for (tag, why) in [
        ("failed", CardFailure::Failed),
        ("gone", CardFailure::Gone),
        ("too_small", CardFailure::TooSmall),
        ("too_large", CardFailure::TooLarge),
    ] {
        add(
            &format!("failed_{tag}"),
            real_toast(home_now.clone(), ToastKind::CardFailed(why)),
        );
    }

    // The reset dialogs with an encrypted card.
    add("reset_keeps_card", reset_dialog_over(ResetScope::Device));
    add(
        "reset_with_card",
        reset_dialog_over(ResetScope::DeviceAndCard),
    );

    // The drive, "Eject first" on the recording gesture, the card repaired after it.
    add("drive", drive_card(false));
    add("drive_encrypted", drive_card(true));
    add(
        "drive_eject_first",
        real_toast(drive_card(false), ToastKind::EjectFirst),
    );
    add(
        "drive_repaired",
        real_toast(home_now.clone(), ToastKind::CardRepaired),
    );

    // `USB FLASH`: the confirmation, then the screen left on the panel.
    add(
        "flash_confirm",
        download_dialog(
            "USB FLASH",
            ["Restart as a", "USB device?"],
            "NOTHING IS ERASED",
        ),
    );
    add("flash", flash_plain());

    Ok(sheets
        .into_iter()
        .map(|(name, scene)| Fixture::themed(&name, scene, Theme::NORMAL))
        .collect())
}
