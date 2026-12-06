// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The shell sheets of the gallery: header bar, rail, divider and
//! status line with every label slot full, at both rail widths, inverted and empty.
//!
//! The content box is filled with the dot pattern so that the column and its padding show; the
//! sheets are not screens.

use nota_core::nav::{Label, Labels, Rail};
use nota_core::{Theme, Tone};
use nota_ui::shell::{self, HeaderRight};
use nota_ui::{Icon, Item, Paint, Scene, EN};

use crate::Fixture;

const MEMOS: Labels = Labels::new(
    [Some(Label::Up), Some(Label::Back)],
    [Some(Label::Down), Some(Label::Open)],
);
const HOME: Labels = Labels::new(
    [Some(Label::Tasks), Some(Label::Rec)],
    [Some(Label::Cal), Some(Label::Menu)],
);
const RECORDING: Labels = Labels::new([None, Some(Label::Stop)], [None; 2]);
const DIALOG: Labels = Labels::new([Some(Label::Yes), Some(Label::No)], [Some(Label::No), None]);
const WIDEST: Labels = Labels::new(
    [Some(Label::Pause), Some(Label::Memos)],
    [Some(Label::Pause), Some(Label::Memos)],
);

fn sheet(labels: &Labels, rail: Rail, right: &HeaderRight<'_>, status: &str) -> Scene {
    let mut scene = Scene::new(Tone::Light);
    let inner = shell::content_inner(rail);
    // The dots show the content box; a status line gets the rows below them for itself.
    let dots_h = if status.is_empty() {
        inner.h
    } else {
        shell::STATUS_Y - 2 - inner.y
    };
    scene.push(Item::Rect {
        x: inner.x,
        y: inner.y,
        w: inner.w,
        h: dots_h,
        paint: Paint::Dots,
        outline: false,
    });
    scene.extend(shell::frame(labels, rail, right, &EN));
    if !status.is_empty() {
        scene.push(shell::status_line(rail, status));
    }
    scene
}

pub fn fixtures() -> Vec<Fixture> {
    let memos = HeaderRight {
        context: "2/47",
        icon: Some(Icon::Wifi),
        battery: Some(4),
        todo: false,
        ..HeaderRight::default()
    };
    let placeholder = HeaderRight {
        context: "2/5",
        icon: Some(Icon::Hotspot),
        battery: Some(2),
        todo: true,
        ..HeaderRight::default()
    };
    let home = HeaderRight {
        context: "47 MEMOS",
        icon: None,
        battery: Some(5),
        todo: false,
        ..HeaderRight::default()
    };
    let recording = HeaderRight {
        context: "048",
        icon: Some(Icon::Rec),
        battery: None,
        todo: false,
        ..HeaderRight::default()
    };
    let crowded = HeaderRight {
        context: "MEMO 048 OF 1027",
        icon: Some(Icon::Wifi),
        battery: Some(1),
        todo: true,
        ..HeaderRight::default()
    };
    let sheets = [
        (
            "shell_memos",
            sheet(&MEMOS, Rail::Expanded, &memos, "MEMO 048  2 NEW"),
            Theme::NORMAL,
        ),
        (
            "shell_memos_slim",
            sheet(&MEMOS, Rail::Slim, &memos, "MEMO 048  2 NEW"),
            Theme::NORMAL,
        ),
        (
            "shell_memos_inverted",
            sheet(&MEMOS, Rail::Expanded, &memos, "MEMO 048  2 NEW"),
            Theme::INVERTED,
        ),
        (
            "shell_placeholder",
            sheet(&MEMOS, Rail::Expanded, &placeholder, "FW 0.4.1  3/9"),
            Theme::NORMAL,
        ),
        (
            "shell_home",
            sheet(&HOME, Rail::Expanded, &home, ""),
            Theme::NORMAL,
        ),
        (
            "shell_recording",
            sheet(&RECORDING, Rail::None, &recording, "16KHZ MONO  -12DB"),
            Theme::NORMAL,
        ),
        (
            "shell_dialog",
            sheet(&DIALOG, Rail::Expanded, &HeaderRight::default(), ""),
            Theme::NORMAL,
        ),
        (
            "shell_crowded",
            sheet(&MEMOS, Rail::Expanded, &crowded, ""),
            Theme::NORMAL,
        ),
        (
            "shell_widest",
            sheet(&WIDEST, Rail::Expanded, &crowded, ""),
            Theme::NORMAL,
        ),
        (
            "shell_widest_slim",
            sheet(&WIDEST, Rail::Slim, &crowded, ""),
            Theme::NORMAL,
        ),
        (
            "shell_widest_inverted",
            sheet(&WIDEST, Rail::Expanded, &crowded, ""),
            Theme::INVERTED,
        ),
        (
            "shell_empty",
            sheet(&Labels::NONE, Rail::None, &HeaderRight::default(), ""),
            Theme::NORMAL,
        ),
    ];
    sheets
        .into_iter()
        .map(|(name, scene, theme)| Fixture::themed(name, scene, theme))
        .collect()
}
