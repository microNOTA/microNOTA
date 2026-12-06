// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The card while it is formatted: the big card under the header context `CARD`, the top line
//! `ENCRYPTING` or `FORMATTING`, two TITLE lines, the bar of the format job's steps, `DON'T REMOVE THE CARD` and the time the job
//! was measured to take for the case. No label works (the rail is empty) and the slim rail keeps the battery. The "Card not readable"
//! case: the top line names the case, the TITLE, then the two choices as the dialog's pills with a LABEL line each, the foot
//! `NOTHING ON IT IS CHANGED` and `COUNTS AS MISSING`; the labels are the screen's own.

use nota_core::cardcrypt::{CardFormat, Unreadable};
use nota_core::nav::{Labels, Rail};
use nota_core::refresh::Tone;
use nota_core::view::{CardBusyView, CardNotReadableView};

use crate::components::{self, GLYPH_SLOT};
use crate::font::Face;
use crate::scene::{Align, GestureGlyph, Item, Scene};
use crate::screens::card::{big_card, Flow};
use crate::shell::{self, HeaderRight};
use crate::strings::Strings;

/// Between the last TITLE line and the bar.
const BAR_GAP: i32 = 4;

pub fn busy(view: &CardBusyView, strings: &Strings) -> Scene {
    let mut scene = Scene::new(Tone::Light);
    let right = HeaderRight {
        context: strings.card_context,
        battery: shell::battery_step(&view.battery),
        glyph: view.glyph,
        ..HeaderRight::default()
    };
    scene.extend(shell::frame(&Labels::NONE, Rail::Slim, &right, strings));
    let (items, inner) = big_card(shell::content_box(Rail::Slim));
    scene.extend(items);
    let (top, title, time) = match view.kind {
        CardFormat::Encrypted => (
            strings.card_encrypting_top,
            strings.card_encrypting_title,
            strings.card_time_encrypt,
        ),
        CardFormat::Plain => (
            strings.card_formatting_top,
            strings.card_formatting_title,
            strings.card_time_plain,
        ),
    };
    let mut flow = Flow::new(inner);
    flow.top(&mut scene, top, None);
    for line in title {
        flow.line(&mut scene, Face::Title, line);
    }
    let (x, y) = flow.at();
    scene.extend(components::progress(x, y + BAR_GAP, view.segments()));
    flow.foot(&mut scene, strings.card_keep_in, 1);
    flow.foot(&mut scene, time, 0);
    scene
}

/// Between the TITLE's line gap and the first choice, and between two choices.
const BEFORE_CHOICES: i32 = 4;
const BETWEEN_CHOICES: i32 = 6;
/// Between a pill and its line, and below that line.
const NOTE_GAP: i32 = 2;

/// The two choices of a card, each: the gesture, whether it is the filled one, the pill's word and the line under it.
fn choices(
    view: &CardNotReadableView,
    strings: &Strings,
) -> [(GestureGlyph, bool, &'static str, &'static str); 2] {
    let leave = (
        GestureGlyph::Long,
        false,
        strings.card_choice_leave,
        strings.card_choice_leave_note,
    );
    if !view.encrypted {
        let format = (
            GestureGlyph::Pointer,
            true,
            strings.card_choice_format,
            strings.card_choice_format_note,
        );
        return [format, leave];
    }
    let encrypt = (
        GestureGlyph::Pointer,
        true,
        strings.card_choice_encrypt,
        strings.card_choice_encrypt_note,
    );
    if view.plain_offered() {
        let plain = (
            GestureGlyph::Short,
            false,
            strings.card_choice_plain,
            strings.card_choice_plain_note,
        );
        [encrypt, plain]
    } else {
        [encrypt, leave]
    }
}

pub fn not_readable(view: &CardNotReadableView, strings: &Strings) -> Scene {
    let mut scene = Scene::new(Tone::Light);
    let right = HeaderRight {
        context: strings.card_context,
        battery: shell::battery_step(&view.battery),
        glyph: view.glyph,
        ..HeaderRight::default()
    };
    scene.extend(shell::frame(&view.labels(), Rail::Slim, &right, strings));
    let (items, inner) = big_card(shell::content_box(Rail::Slim));
    scene.extend(items);
    let reason = match (view.case, view.encrypted) {
        (Unreadable::Plain, _) => strings.card_unreadable_plain,
        (Unreadable::AnotherDevice, true) => strings.card_unreadable_other,
        (Unreadable::AnotherDevice, false) => strings.card_unreadable_encrypted,
        (Unreadable::Unknown, _) => strings.card_unreadable_unknown,
    };
    let mut flow = Flow::new(inner);
    flow.top(&mut scene, reason, None);
    flow.line(&mut scene, Face::Title, strings.card_unreadable_title);
    let (x, y) = flow.at();
    let step = components::PILL_H + NOTE_GAP + Face::Label.metrics().line_height + BETWEEN_CHOICES;
    for (i, (glyph, filled, word, note)) in choices(view, strings).into_iter().enumerate() {
        let line_y = y + BEFORE_CHOICES + i as i32 * step;
        let slot_y = line_y + (components::PILL_H - GLYPH_SLOT) / 2;
        scene.push(components::gesture_glyph(x, slot_y, glyph, false));
        scene.push(components::pill(x + GLYPH_SLOT + 4, line_y, filled, word));
        scene.push(Item::line(
            x + GLYPH_SLOT + 4,
            line_y + components::PILL_H + NOTE_GAP,
            flow.width() - GLYPH_SLOT - 4,
            Align::Left,
            Face::Label,
            note,
            false,
        ));
    }
    flow.foot(&mut scene, strings.card_foot_untouched, 1);
    flow.foot(&mut scene, strings.card_foot_missing, 0);
    scene
}
