// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The type scale with the real faces (the roles as the renderer draws them): one sheet with the small roles and the date at DISPLAY, one with the Standby date at
//! DISPLAY XL.

use nota_core::{Theme, Tone};
use nota_ui::font::Face;
use nota_ui::{Align, Item, Scene};

use crate::Fixture;

fn line(y: i32, face: Face, text: &str) -> Item {
    Item::line(4, y, 192, Align::Left, face, text, false)
}

fn sheet_scale() -> Scene {
    let mut scene = Scene::new(Tone::Light);
    scene.extend([
        line(2, Face::Label, "LABEL 8  ABCDEFGHIJ 0123456789 :/%"),
        line(15, Face::Body, "BODY 12  Quick brown fox"),
        line(33, Face::Row, "ROW 11  Standup notes with Ana"),
        line(50, Face::Title, "TITLE 14  Delete memo?"),
        line(71, Face::Number, "47  2/5  99%"),
        line(102, Face::Display, "30 May"),
        line(162, Face::Label, "DISPLAY 44, TRACKING -3  (HOME)"),
        line(176, Face::Row, "Thu 22 Oct 14:32  Wed 30 Sep"),
    ]);
    scene
}

fn sheet_standby() -> Scene {
    let mut scene = Scene::new(Tone::Light);
    scene.extend([
        line(0, Face::DisplayXl, "30 Sep"),
        line(80, Face::DisplayXl, "Wed"),
        line(170, Face::Label, "DISPLAY XL 60, -4  (STANDBY)"),
    ]);
    scene
}

pub fn fixtures() -> Vec<Fixture> {
    vec![
        Fixture::themed("comp_type_scale", sheet_scale(), Theme::NORMAL),
        Fixture::themed("comp_type_standby", sheet_standby(), Theme::NORMAL),
    ]
}
