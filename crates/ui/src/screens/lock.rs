// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The `LOCK` row's screens: the options card (`DEVICE LOCK`: the
//! pattern's length, `TITLES WHILE LOCKED`, `WIPE AFTER`, the wipe's text, then `CONTINUE` and, when the lock is on, `TURN OFF`; the
//! line the cursor stands on is on an ink chip), the pattern's card (`Press 4 times`, one place of two dots for A over B per press with the
//! symbol shown at setup, none for the current pattern, a note in the buttons' line) and the combination lock's own frame (the lock and
//! its name on top, a note on a chip at the right, four wheels seen as cylinders, A's and B's turns and the chords as footers). The wheels
//! are pictures (`Item::Raster`): every row of a wheel's inner box is a point of a cylinder whose angle gives the digit strip's row seen
//! there and a shade, a fixed 4 × 4 ordered dither darkens toward the edges, and the digits keep a 1 px paper halo.

use nota_core::lock::input::Symbol;
use nota_core::lock::setup::{Note, Options, Row};
use nota_core::nav::{self, Screen};
use nota_core::refresh::Tone;
use nota_core::time::Millis;
use nota_core::view::{LockCard, LockMark, LockView, PatternName, PinName, StandbyView};

use crate::components::{self, GLYPH_SLOT};
use crate::font::{self, Face};
use crate::icons::{Icon, DOT_FILLED_ART, DOT_OPEN_ART};
use crate::scene::{Align, Dir, GestureGlyph, Item, Scene};
use crate::screens::card::{big_card, Flow};
use crate::screens::reminder::{hidden_title as hidden_reminder_title, reminder};
use crate::screens::standby::{hidden_title, standby_marked};
use crate::shell::{self, HeaderRight};
use crate::strings::{fmt_percent, Strings};
use crate::SCREEN;

pub fn lock(view: &LockView, strings: &Strings) -> Scene {
    match &view.card {
        LockCard::Form {
            options,
            row,
            change,
        } => form(view, *options, *row, *change, strings),
        LockCard::Pattern {
            name,
            places,
            shown,
            note,
        } => pattern(view, *name, *places, shown, *note, strings),
        LockCard::Pin {
            name,
            digits,
            active,
            note,
        } => pin(*name, *digits, *active, *note, strings),
        LockCard::Screen {
            mark,
            standby,
            hidden,
        } => screen(*mark, standby, *hidden, strings),
        LockCard::Wait { left, failures } => wait(view, *left, *failures, strings),
        LockCard::Reminder(reminder_view) => {
            let mut scene = reminder(reminder_view, strings);
            let invert = scene.items.pop();
            scene.push(hidden_reminder_title(reminder_view));
            scene.items.extend(invert);
            scene
        }
    }
}

// --- Pictures ------------------------------------------------------------------------------------

/// A one-bit picture being composed: `true` is ink.
#[derive(Clone)]
struct Grid {
    w: i32,
    h: i32,
    px: Vec<bool>,
}

impl Grid {
    fn new(w: i32, h: i32) -> Grid {
        Grid {
            w,
            h,
            px: vec![false; (w * h).max(0) as usize],
        }
    }

    fn get(&self, x: i32, y: i32) -> bool {
        x >= 0 && y >= 0 && x < self.w && y < self.h && self.px[(y * self.w + x) as usize]
    }

    fn set(&mut self, x: i32, y: i32, ink: bool) {
        if x >= 0 && y >= 0 && x < self.w && y < self.h {
            self.px[(y * self.w + x) as usize] = ink;
        }
    }

    /// The picture at (`x`, `y`) as an opaque raster.
    fn item(&self, x: i32, y: i32) -> Item {
        let stride = (self.w + 7) / 8;
        let mut bits = vec![0u8; (stride * self.h) as usize];
        for yy in 0..self.h {
            for xx in 0..self.w {
                if self.get(xx, yy) {
                    bits[(yy * stride + xx / 8) as usize] |= 0x80 >> (xx % 8);
                }
            }
        }
        Item::Raster {
            x,
            y,
            w: self.w,
            h: self.h,
            bits,
        }
    }
}

/// The 4 × 4 ordered dither: ink where `density` (0 to 1) is above the cell's threshold. Anchored to the screen, so neighbouring wheels
/// tile.
fn dither(x: i32, y: i32, density: f64) -> bool {
    const BAYER: [[u8; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];
    let t = (f64::from(BAYER[(y & 3) as usize][(x & 3) as usize]) + 0.5) / 16.0;
    density > t
}

/// The page's hatch (`Paint::Hatch`): 45° lines, 1 px ink every 4 px, anchored to the screen.
fn hatch(x: i32, y: i32) -> bool {
    (x - y).rem_euclid(4) == 0
}

/// The art of a circle ([`DOT_FILLED_ART`], [`DOT_OPEN_ART`]) at (`x`, `y`) of `grid`.
fn stamp(grid: &mut Grid, art: &[&str], x: i32, y: i32) {
    for (dy, line) in art.iter().enumerate() {
        for (dx, c) in line.chars().enumerate() {
            grid.set(x + dx as i32, y + dy as i32, c == '#');
        }
    }
}

// --- The wheels ----------------------------------------------------------------------------------

/// One wheel: its size and how deep the cylinder is.
#[derive(Clone, Copy)]
struct Geometry {
    w: i32,
    h: i32,
    /// The frame's thickness.
    border: i32,
    /// The cylinder's radius in pixels and the distance of two digits on its surface.
    radius: f64,
    pitch: f64,
}

const WHEEL: Geometry = Geometry {
    w: 42,
    h: 124,
    border: 3,
    radius: 59.0,
    pitch: 54.0,
};

/// Between two wheels, and the top of the wheels.
const WHEEL_GAP: i32 = 6;
const WHEELS_Y: i32 = 24;
const WHEELS: usize = nota_core::params::P_PIN_LEN;

/// The ink of `digit`'s glyph at (`gx`, `gy`) of a cell `cell_w` wide and `pitch` tall, the glyph centred in it.
fn glyph_ink(digit: u8, gx: i32, gy: i32, cell_w: i32, pitch: i32) -> bool {
    let table = Face::Display.table();
    let c = char::from(b'0' + digit % 10);
    let Some(glyph) = table.glyph(c) else {
        return false;
    };
    let (w, h) = (i32::from(glyph.w), i32::from(glyph.h));
    let (x0, y0) = ((cell_w - w) / 2, (pitch - h) / 2);
    let (x, y) = (gx - x0, gy - y0);
    (0..w).contains(&x) && (0..h).contains(&y) && table.pixel(glyph, x as u8, y as u8)
}

/// The wheel at `digit` as a picture, its window centred; `origin` is its place on the screen (the dither's and the hatch's anchor).
fn wheel(digit: u8, active: bool, g: Geometry, origin: (i32, i32)) -> Grid {
    let mut grid = Grid::new(g.w, g.h);
    let inner_w = g.w - 2 * g.border;
    let inner_h = g.h - 2 * g.border;
    let cy = f64::from(inner_h) / 2.0;
    let pitch = g.pitch.round() as i32;
    let mut ink = Grid::new(inner_w, inner_h);
    let mut tone = vec![0.0f64; inner_h as usize];
    for y in 0..inner_h {
        let theta = ((f64::from(y) + 0.5 - cy) / g.radius)
            .clamp(-1.0, 1.0)
            .asin();
        tone[y as usize] = ((1.0 - theta.cos()) - 0.06).max(0.0) * 1.5;
        // The surface coordinate, from the window's digit (cell 0 centred on the window).
        let s = theta * g.radius + g.pitch / 2.0;
        let cell = s.div_euclid(g.pitch) as i32;
        let gy = s.rem_euclid(g.pitch) as i32;
        let d = (i32::from(digit) + cell).rem_euclid(10) as u8;
        for x in 0..inner_w {
            if glyph_ink(d, x, gy, inner_w, pitch) {
                ink.set(x, y, true);
            }
        }
    }
    for y in 0..inner_h {
        for x in 0..inner_w {
            let (sx, sy) = (origin.0 + g.border + x, origin.1 + g.border + y);
            let glyph = ink.get(x, y);
            let halo = !glyph && (-1..=1).any(|dx| (-1..=1).any(|dy| ink.get(x + dx, y + dy)));
            let px = glyph || (!halo && dither(sx, sy, tone[y as usize]));
            grid.set(g.border + x, g.border + y, px);
        }
    }
    for y in 0..g.h {
        for x in 0..g.w {
            let edge = x.min(y).min(g.w - 1 - x).min(g.h - 1 - y);
            if edge < g.border {
                let px = active || edge == 0 || hatch(origin.0 + x, origin.1 + y);
                grid.set(x, y, px);
            }
        }
    }
    grid
}

/// The wheels centred on the screen from `WHEELS_Y`, with the window's pointers in the margins.
fn wheels(scene: &mut Scene, digits: [u8; WHEELS], active: usize) {
    let g = WHEEL;
    let n = WHEELS as i32;
    let left = (SCREEN - n * g.w - (n - 1) * WHEEL_GAP) / 2;
    for (i, digit) in digits.iter().enumerate() {
        let x = left + i as i32 * (g.w + WHEEL_GAP);
        scene.push(wheel(*digit, i == active, g, (x, WHEELS_Y)).item(x, WHEELS_Y));
    }
    let mid = WHEELS_Y + g.h / 2;
    let right = SCREEN - left;
    for (x, dir) in [(left - 5, Dir::Right), (right + 1, Dir::Left)] {
        scene.push(Item::Triangle {
            x,
            y: mid - 4,
            w: 4,
            h: 8,
            dir,
            invert: false,
        });
    }
}

// --- Lines and footers ---------------------------------------------------------------------------

const EDGE: i32 = 6;
const TOP_Y: i32 = 4;
const FOOTER_Y: i32 = 186;
const SLOT_DY: i32 = 3;

fn label_w(text: &str) -> i32 {
    font::measure(Face::Label, text)
}

fn label(scene: &mut Scene, x: i32, y: i32, text: &str) {
    scene.push(Item::line(
        x,
        y,
        label_w(text),
        Align::Left,
        Face::Label,
        text,
        false,
    ));
}

/// A word inverted on a chip of 2 px around the LABEL capitals.
fn chip(scene: &mut Scene, x: i32, y: i32, text: &str) {
    label(scene, x, y, text);
    let (top, cap) = components::cap_box(Face::Label);
    scene.push(Item::Invert {
        x: x - 2,
        y: y + top - 2,
        w: label_w(text) + 4,
        h: cap + 4,
    });
}

/// Standby's footer groups (`▪ A UP  ▪ B DOWN`) at `y`: a gesture glyph, the button, the word.
fn footer(scene: &mut Scene, y: i32, groups: &[(GestureGlyph, &str, &str)]) {
    let mut x = EDGE;
    for &(glyph, button, word) in groups {
        scene.push(components::gesture_glyph(x, y + SLOT_DY, glyph, false));
        let mut tx = x + GLYPH_SLOT + 2;
        for text in [button, word] {
            label(scene, tx, y, text);
            tx += label_w(text) + 5;
        }
        x = tx - 5 + 12;
    }
}

/// The lock beside a LABEL line at `y`, its foot on the capitals' baseline; returns its right edge. `chipped`: inverted on a chip of
/// 2 px (the cue that the device takes presses).
fn lock_at(scene: &mut Scene, x: i32, y: i32, chipped: bool) -> i32 {
    let (top, cap) = components::cap_box(Face::Label);
    let (w, h) = Icon::Lock.dimensions();
    let top = y + top + cap - h;
    scene.push(Item::icon(x, top, Icon::Lock, false));
    if chipped {
        scene.push(Item::Invert {
            x: x - 2,
            y: top - 2,
            w: w + 4,
            h: h + 4,
        });
    }
    x + w
}

fn note_text(note: Note, strings: &Strings, pin: bool) -> String {
    match note {
        Note::Simple => strings.lock_too_simple.to_string(),
        Note::Differs => strings.lock_not_same.to_string(),
        Note::Wrong if pin => strings.lock_wrong_pin.to_string(),
        Note::Wrong => strings.lock_wrong_pattern.to_string(),
        Note::TriesLeft(n) => strings.fmt_lock_tries_left(n),
    }
}

// --- The combination lock --------------------------------------------------------------------------

fn pin(
    name: PinName,
    digits: [u8; WHEELS],
    active: usize,
    note: Option<Note>,
    strings: &Strings,
) -> Scene {
    let mut scene = Scene::new(Tone::Light);
    let x = lock_at(&mut scene, EDGE, TOP_Y, false);
    let title = match name {
        PinName::Current => strings.lock_pin,
        PinName::New => strings.lock_new_pin,
        PinName::Again => strings.lock_pin_again,
    };
    label(&mut scene, x + 6, TOP_Y, title);
    if let Some(note) = note {
        let text = note_text(note, strings, true);
        chip(&mut scene, SCREEN - EDGE - label_w(&text), TOP_Y, &text);
    }
    wheels(&mut scene, digits, active);
    footer(
        &mut scene,
        164,
        &[
            (GestureGlyph::Short, strings.button_a, strings.lock_up),
            (GestureGlyph::Short, strings.button_b, strings.lock_down),
        ],
    );
    footer(
        &mut scene,
        FOOTER_Y,
        &[
            (GestureGlyph::Short, strings.button_chord, strings.lock_next),
            (GestureGlyph::Long, strings.button_chord, strings.lock_ok),
        ],
    );
    scene
}

// --- The lock screen and the wait --------------------------------------------------------------------

/// A LABEL word at the right edge of the line at `y`.
fn label_right(scene: &mut Scene, y: i32, text: &str) {
    let w = label_w(text);
    label(scene, SCREEN - EDGE - w, y, text);
}

/// Standby drawn as the lock screen: the real Standby with `UNLOCK` for `HOME` and the lock before `STANDBY`, the lock inverted on a chip
/// while the device takes presses, `WRONG PATTERN` on a chip in place of `STANDBY` after a wrong one; a hatched bar where a hidden title
/// would stand.
fn screen(mark: LockMark, standby: &StandbyView, hidden: bool, strings: &Strings) -> Scene {
    // `STANDBY` is left out of Standby's own line (an empty word, no field-test mark): the lock stands before it, drawn below
    let none = &strings.standby[..0];
    let words = Strings {
        word_home: strings.lock_unlock,
        standby: none,
        ..*strings
    };
    let mut scene = standby_marked(standby, &words, none);
    let invert = scene.items.pop();
    let x = lock_at(&mut scene, EDGE, TOP_Y, mark != LockMark::Asleep) + 6;
    if mark == LockMark::Wrong {
        chip(&mut scene, x, TOP_Y, strings.lock_wrong_pattern);
    } else {
        label(&mut scene, x, TOP_Y, strings.standby);
    }
    if hidden {
        scene.extend(hidden_title(standby));
    }
    scene.items.extend(invert);
    scene
}

/// The wait's number and its unit: minutes, or the hour (the longest wait is one).
fn wait_figure(left: Millis, strings: &Strings) -> (String, &'static str) {
    let minutes = left.get().div_ceil(60_000).max(1);
    if minutes >= 60 {
        (minutes.div_ceil(60).to_string(), strings.lock_hour)
    } else {
        (minutes.to_string(), strings.lock_min)
    }
}

/// Standby's frame inverted, the remaining time in place of the date; only recording is offered.
fn wait(view: &LockView, left: Millis, failures: u32, strings: &Strings) -> Scene {
    let mut scene = Scene::new(Tone::Inverted);
    let x = lock_at(&mut scene, EDGE, TOP_Y, false);
    label(&mut scene, x + 6, TOP_Y, strings.lock_locked);
    if let Some(percent) = view.battery.shown_percent() {
        label_right(&mut scene, TOP_Y, &fmt_percent(percent));
    }
    label(&mut scene, EDGE, 30, strings.lock_try_pin);
    let (figure, unit) = wait_figure(left, strings);
    scene.push(Item::line(
        3,
        44,
        SCREEN - 3,
        Align::Left,
        Face::DisplayXl,
        &figure,
        false,
    ));
    // the unit on the digits' baseline (DISPLAY XL has no `m`)
    let big = font::measure(Face::DisplayXl, &figure);
    let (top, cap) = components::cap_box(Face::Label);
    let baseline = 44 + Face::DisplayXl.metrics().ascent;
    label(&mut scene, 3 + big + 6, baseline - top - cap, unit);
    label(&mut scene, EDGE, 136, &strings.fmt_lock_failures(failures));
    label(&mut scene, EDGE, 150, strings.lock_see_again);
    footer(
        &mut scene,
        FOOTER_Y,
        &[(GestureGlyph::Long, strings.button_a, strings.label_rec)],
    );
    scene.push(Item::Invert {
        x: 0,
        y: 0,
        w: SCREEN,
        h: SCREEN,
    });
    scene
}

// --- The cards -------------------------------------------------------------------------------------

/// The shell's frame with `LOCK` on top and the big card, its top line `name`.
fn card(view: &LockView, name: &str, strings: &Strings) -> (Scene, Flow) {
    let mut scene = Scene::new(Tone::Light);
    let labels = nav::labels(&Screen::Lock, &view.label_state());
    let right = HeaderRight {
        context: strings.setting_lock,
        battery: shell::battery_step(&view.battery),
        glyph: view.glyph,
        ..HeaderRight::default()
    };
    scene.extend(shell::frame(&labels, view.rail, &right, strings));
    let (items, inner) = big_card(shell::content_box(view.rail));
    scene.extend(items);
    let mut flow = Flow::new(inner);
    flow.top(&mut scene, name, None);
    (scene, flow)
}

/// One place of the pattern: two 9 px circles, A's over B's, filled for the buttons pressed; a place not yet entered is dotted.
fn dot_pair(s: Option<Symbol>) -> Grid {
    const SIZE: i32 = 9;
    const GAP: i32 = 4;
    let (a, b) = match s {
        Some(Symbol::A) => (true, false),
        Some(Symbol::B) => (false, true),
        Some(Symbol::Both) => (true, true),
        None => (false, false),
    };
    let mut g = Grid::new(SIZE, 2 * SIZE + GAP);
    for (down, y) in [(a, 0), (b, SIZE + GAP)] {
        stamp(
            &mut g,
            if down { &DOT_FILLED_ART } else { &DOT_OPEN_ART },
            0,
            y,
        );
    }
    if s.is_none() {
        for y in 0..g.h {
            for x in 0..g.w {
                if (x + y) % 2 == 1 {
                    g.set(x, y, false);
                }
            }
        }
    }
    g
}

fn pattern(
    view: &LockView,
    name: PatternName,
    places: usize,
    shown: &[Symbol],
    note: Option<Note>,
    strings: &Strings,
) -> Scene {
    let title = match name {
        PatternName::Current => strings.lock_current_pattern,
        PatternName::New => strings.lock_new_pattern,
        PatternName::Again => strings.lock_pattern_again,
    };
    let (mut scene, mut flow) = card(view, title, strings);
    let (ix, iy, iw, _) = flow.inner();
    flow.line(&mut scene, Face::Title, &strings.fmt_lock_press(places));
    match note {
        Some(note) => {
            let (x, y) = flow.at();
            chip(&mut scene, x, y, &note_text(note, strings, false));
            flow.skip(Face::Label);
        }
        None => flow.line(&mut scene, Face::Label, strings.lock_buttons),
    }
    if name == PatternName::Current {
        flow.foot(&mut scene, strings.lock_clears, 1);
        flow.foot(&mut scene, strings.lock_for_pin, 0);
        return scene;
    }
    let (names, y) = (12, iy + 70);
    let n = places as i32;
    let gap = (iw - names - n * 9) / n;
    label(&mut scene, ix, y, strings.button_a);
    label(&mut scene, ix, y + 13, strings.button_b);
    for i in 0..places {
        let x = ix + names + gap / 2 + i as i32 * (9 + gap);
        scene.push(dot_pair(shown.get(i).copied()).item(x, y));
    }
    flow.foot(&mut scene, strings.lock_clears, 1);
    flow.foot(&mut scene, strings.lock_back, 0);
    scene
}

/// A `left`/`right` pair of the form, the `right` value on a chip while the cursor stands on it.
fn pair(scene: &mut Scene, flow: &mut Flow, left: &str, right: &str, chipped: bool) {
    let (x, y) = flow.at();
    let w = flow.width();
    flow.pair(scene, Face::Label, left, right);
    if chipped {
        let (top, cap) = components::cap_box(Face::Label);
        scene.push(Item::Invert {
            x: x + w - label_w(right) - 2,
            y: y + top - 2,
            w: label_w(right) + 4,
            h: cap + 4,
        });
    }
}

fn form(view: &LockView, options: Options, row: Row, change: bool, strings: &Strings) -> Scene {
    let (mut scene, mut flow) = card(view, strings.lock_form, strings);
    let presses = strings.fmt_lock_presses(options.n);
    let titles = if options.titles {
        strings.value_on
    } else {
        strings.value_off
    };
    let wipe = options.wipe.threshold().map_or_else(
        || strings.value_off.to_string(),
        |t| strings.fmt_lock_tries(t),
    );
    pair(
        &mut scene,
        &mut flow,
        strings.lock_pattern,
        &presses,
        row == Row::Pattern,
    );
    pair(
        &mut scene,
        &mut flow,
        strings.lock_titles,
        titles,
        row == Row::Titles,
    );
    pair(
        &mut scene,
        &mut flow,
        strings.lock_wipe,
        &wipe,
        row == Row::Wipe,
    );
    for line in strings.lock_wipe_note {
        flow.line(&mut scene, Face::Label, line);
    }
    let actions: &[(Row, &str)] = if change {
        &[
            (Row::Next, strings.lock_continue),
            (Row::TurnOff, strings.lock_turn_off),
        ]
    } else {
        &[(Row::Next, strings.lock_continue)]
    };
    for (i, (action, text)) in actions.iter().rev().enumerate() {
        flow.foot(&mut scene, text, i);
        if *action == row {
            let (x, y) = flow.foot_at(i);
            let (top, cap) = components::cap_box(Face::Label);
            scene.push(Item::Invert {
                x: x - 2,
                y: y + top - 2,
                w: label_w(text) + 4,
                h: cap + 4,
            });
        }
    }
    scene
}

#[cfg(test)]
mod tests {
    use nota_core::lock::policy::Wipe;
    use nota_core::nav::Rail;
    use nota_core::BatteryReading;

    use super::*;
    use crate::scene::Paint;
    use crate::strings::EN;
    use crate::test_support::assert_valid;

    fn view(card: LockCard) -> LockView {
        LockView {
            card,
            battery: BatteryReading::new(3900, 82).unwrap_or_else(BatteryReading::none),
            rail: Rail::Slim,
            glyph: Default::default(),
        }
    }

    fn form(row: Row, change: bool, wipe: Wipe) -> LockCard {
        LockCard::Form {
            options: Options {
                n: 4,
                titles: false,
                wipe,
            },
            row,
            change,
        }
    }

    fn texts(scene: &Scene) -> Vec<String> {
        scene
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Text { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    /// The inverted chips `w` wide (the shell's own are wider).
    fn chips(scene: &Scene, w: i32) -> usize {
        scene
            .items
            .iter()
            .filter(|item| matches!(item, Item::Invert { w: at, .. } if *at == w))
            .count()
    }

    fn line_y(scene: &Scene, word: &str) -> i32 {
        scene
            .items
            .iter()
            .find_map(|item| match item {
                Item::Text { text, y, .. } if text == word => Some(*y),
                _ => None,
            })
            .expect(word)
    }

    #[test]
    fn the_form_names_each_option_and_one_chip_marks_the_line_the_cursor_is_on() {
        for row in [Row::Pattern, Row::Titles, Row::Wipe, Row::Next] {
            let scene = lock(
                &view(form(row, false, Wipe::at(12).unwrap_or(Wipe::OFF))),
                &EN,
            );
            assert_valid(&scene);
            let shown = texts(&scene);
            for want in [
                "LOCK",
                "DEVICE LOCK",
                "PATTERN",
                "4 PRESSES",
                "TITLES WHILE LOCKED",
                "OFF",
                "WIPE AFTER",
                "12 TRIES",
                "CONTINUE",
            ] {
                assert!(shown.iter().any(|t| t == want), "{want:?} in {shown:?}");
            }
            assert!(!shown.iter().any(|t| t == "TURN OFF"));
            let on = match row {
                Row::Pattern => "4 PRESSES",
                Row::Titles => "OFF",
                Row::Wipe => "12 TRIES",
                _ => "CONTINUE",
            };
            assert_eq!(
                chips(&scene, label_w(on) + 4),
                1,
                "{row:?}: one chip, on {on:?}"
            );
        }
    }

    #[test]
    fn a_wipe_that_is_off_says_off_and_the_wipes_text_stays() {
        let scene = lock(&view(form(Row::Wipe, false, Wipe::OFF)), &EN);
        let shown = texts(&scene);
        assert_eq!(shown.iter().filter(|t| *t == "OFF").count(), 2);
        assert!(shown.iter().any(|t| t == "RECOVERED FROM THE CARD"));
    }

    #[test]
    fn a_lock_that_is_on_adds_turn_off_below_continue() {
        let scene = lock(&view(form(Row::TurnOff, true, Wipe::OFF)), &EN);
        assert_valid(&scene);
        assert!(line_y(&scene, "CONTINUE") < line_y(&scene, "TURN OFF"));
        assert_eq!(chips(&scene, label_w("TURN OFF") + 4), 1);
        assert_eq!(chips(&scene, label_w("CONTINUE") + 4), 0);
    }

    #[test]
    fn the_pattern_card_shows_a_place_for_each_press_and_fills_the_ones_entered() {
        let card = |shown: &[Symbol]| LockCard::Pattern {
            name: PatternName::New,
            places: 5,
            shown: shown.to_vec(),
            note: None,
        };
        let rasters = |scene: &Scene| {
            scene
                .items
                .iter()
                .filter(|item| matches!(item, Item::Raster { .. }))
                .count()
        };
        let empty = lock(&view(card(&[])), &EN);
        assert_valid(&empty);
        assert_eq!(rasters(&empty), 5);
        assert!(texts(&empty).contains(&"Press 5 times".to_string()));
        let some = lock(&view(card(&[Symbol::A, Symbol::Both])), &EN);
        assert_ne!(empty.items, some.items, "an entered place is drawn filled");
        assert!(texts(&some).contains(&"B HELD CLEARS".to_string()));
    }

    #[test]
    fn the_current_pattern_card_is_blind_and_says_how_to_ask_for_the_pin() {
        let scene = lock(
            &view(LockCard::Pattern {
                name: PatternName::Current,
                places: 4,
                shown: vec![Symbol::A],
                note: Some(Note::Wrong),
            }),
            &EN,
        );
        assert_valid(&scene);
        let shown = texts(&scene);
        for want in ["CURRENT PATTERN", "WRONG PATTERN", "A+B HELD FOR PIN"] {
            assert!(shown.iter().any(|t| t == want), "{want:?} in {shown:?}");
        }
        assert!(
            !scene
                .items
                .iter()
                .any(|item| matches!(item, Item::Raster { .. })),
            "no place, no symbol of what was pressed"
        );
    }

    #[test]
    fn the_combination_lock_draws_four_wheels_the_notes_and_the_footers() {
        for (name, title) in [
            (PinName::Current, "PIN"),
            (PinName::New, "NEW PIN"),
            (PinName::Again, "PIN AGAIN"),
        ] {
            let scene = lock(
                &view(LockCard::Pin {
                    name,
                    digits: [4, 2, 7, 0],
                    active: 2,
                    note: Some(Note::Differs),
                }),
                &EN,
            );
            assert_valid(&scene);
            let shown = texts(&scene);
            for want in [title, "NOT THE SAME", "UP", "DOWN", "NEXT", "OK"] {
                assert!(shown.iter().any(|t| t == want), "{want:?} in {shown:?}");
            }
            let wheels = scene
                .items
                .iter()
                .filter(|item| matches!(item, Item::Raster { w: 42, h: 124, .. }))
                .count();
            assert_eq!(wheels, 4);
        }
    }

    #[test]
    fn a_wheel_shows_its_digit_in_the_window_and_the_active_one_has_a_solid_frame() {
        let pic = |digit: u8, active: bool| wheel(digit, active, WHEEL, (0, 0));
        let (zero, five) = (pic(0, true), pic(5, true));
        assert_ne!(zero.px, five.px);
        // the frame: solid on the active wheel's 3 px ring, hatched (and dark at the outside line only) on the others
        let ring = |g: &Grid| (0..g.w).filter(|x| g.get(*x, 1)).count();
        assert_eq!(ring(&zero), WHEEL.w as usize);
        assert!(ring(&pic(0, false)) < ring(&zero));
        // the dither is fixed: the same digit twice is the same picture
        assert_eq!(pic(3, false).px, pic(3, false).px);
    }

    fn standby_of(title: &str) -> StandbyView {
        use nota_core::view::NextEvent;
        StandbyView {
            battery_pct: Some(80),
            now: None,
            next_event: Some(NextEvent::Reminder {
                days_ahead: 0,
                minute: 15 * 60,
                title: title.to_string(),
            }),
            to_transcribe: 0,
            saver: false,
            timeline: Vec::new(),
        }
    }

    fn bars(scene: &Scene) -> usize {
        scene
            .items
            .iter()
            .filter(|item| {
                matches!(
                    item,
                    Item::Rect {
                        paint: Paint::Hatch,
                        ..
                    }
                )
            })
            .count()
    }

    #[test]
    fn the_lock_screen_is_standby_with_unlock_and_a_bar_where_a_hidden_title_stood() {
        let card = |mark, hidden| LockCard::Screen {
            mark,
            standby: standby_of(if hidden { "" } else { "Call the dentist" }),
            hidden,
        };
        let hidden = lock(&view(card(LockMark::Asleep, true)), &EN);
        assert_valid(&hidden);
        let shown = texts(&hidden);
        assert!(shown.iter().any(|t| t == "UNLOCK"), "{shown:?}");
        assert!(shown.iter().any(|t| t == "STANDBY"), "{shown:?}");
        assert!(!shown.iter().any(|t| t == "HOME"));
        assert_eq!(bars(&hidden), 1);
        let titled = lock(&view(card(LockMark::Asleep, false)), &EN);
        assert_eq!(bars(&titled), 0);
        assert!(texts(&titled).iter().any(|t| t == "Call the dentist"));
        // the cue that the device takes presses is one chip on the lock; a wrong pattern says so in STANDBY's place
        let ready = lock(&view(card(LockMark::Ready, true)), &EN);
        assert_ne!(hidden.items, ready.items);
        let wrong = lock(&view(card(LockMark::Wrong, true)), &EN);
        assert!(texts(&wrong).iter().any(|t| t == "WRONG PATTERN"));
        assert!(!texts(&wrong).iter().any(|t| t == "STANDBY"));
    }

    #[test]
    fn the_wait_shows_minutes_or_the_hour_and_the_failures() {
        for (secs, figure, unit) in [
            (60, "1", "MIN"),
            (61, "2", "MIN"),
            (900, "15", "MIN"),
            (3_540, "59", "MIN"),
            (3_599, "1", "HOUR"),
            (3_600, "1", "HOUR"),
        ] {
            let scene = lock(
                &view(LockCard::Wait {
                    left: Millis::from_secs(secs),
                    failures: 6,
                }),
                &EN,
            );
            assert_valid(&scene);
            let shown = texts(&scene);
            for want in [
                figure,
                unit,
                "LOCKED",
                "TRY THE PIN AGAIN IN",
                "6 WRONG TRIES \u{b7} SHOWN ONCE",
                "PRESS A+B TO SEE IT AGAIN",
            ] {
                assert!(
                    shown.iter().any(|t| t == want),
                    "{secs} s: {want:?} in {shown:?}"
                );
            }
        }
    }

    #[test]
    fn the_combination_lock_counts_the_tries_left_in_the_singular_too() {
        for (n, want) in [(3, "3 TRIES LEFT"), (1, "1 TRY LEFT")] {
            let scene = lock(
                &view(LockCard::Pin {
                    name: PinName::Current,
                    digits: [0; 4],
                    active: 0,
                    note: Some(Note::TriesLeft(n)),
                }),
                &EN,
            );
            assert_valid(&scene);
            assert!(texts(&scene).iter().any(|t| t == want), "{want}");
        }
    }

    #[test]
    fn a_reminder_while_locked_has_a_bar_and_no_title_or_place() {
        use nota_core::view::{Chrome, ReminderView};
        let scene = lock(
            &view(LockCard::Reminder(ReminderView {
                event: false,
                title: String::new(),
                at: None,
                date: None,
                minute: None,
                place: None,
                position: (1, 1),
                chrome: Chrome {
                    battery: BatteryReading::none(),
                    web: None,
                    rail: Rail::Expanded,
                    glyph: Default::default(),
                },
            })),
            &EN,
        );
        assert_valid(&scene);
        assert_eq!(bars(&scene), 1);
    }
}
