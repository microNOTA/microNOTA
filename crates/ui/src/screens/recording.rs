// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The recording screen: the header with
//! `STOP` and the new memo's number next to the recording dot, no rail (A short and B do
//! nothing while recording); the `LIVE` pill, the elapsed time in the TIMER face and
//! the level band filling then scrolling. Everything is drawn in ink and the whole frame is inverted at the end, so the body
//! is the opposite of every other screen's, whatever the theme ("unmistakably recording"). Only the timer and the band change from tick to tick.

use nota_core::format::{fmt_duration, fmt_number};
use nota_core::nav::{self, LabelState, Rail, Screen};
use nota_core::params::{P_MAX_REC, P_REC_TICK};
use nota_core::refresh::Tone;
use nota_core::view::RecordingView;

use crate::components::{self, BAND_W};
use crate::font::Face;
use crate::icons::Icon;
use crate::scene::{Align, Item, Scene};
use crate::shell::{self, HeaderRight};
use crate::strings::Strings;
use crate::SCREEN;

/// The pill.
const TOP_Y: i32 = 26;
/// Top of the TIMER line.
const TIMER_Y: i32 = 44;
/// Top edge of the band's baseline; the bars rise above it, the ticks hang below it.
const BASELINE_Y: i32 = 160;

/// Elapsed seconds as shown: rounded down to a multiple of `P_REC_TICK`, the interval at which the
/// screen is redrawn, so the display never runs ahead of the last redraw, and
/// never past `P_MAX_REC`: `59:59` is the widest string the TIMER face has to hold.
pub fn shown_elapsed(elapsed_secs: u64) -> u64 {
    let tick = (P_REC_TICK.get() / 1000).max(1);
    let elapsed_secs = elapsed_secs.min(P_MAX_REC.get() / 1000);
    elapsed_secs - elapsed_secs % tick
}

pub fn recording(view: &RecordingView, strings: &Strings) -> Scene {
    let mut scene = Scene::new(Tone::Inverted);
    let labels = nav::labels(&Screen::Recording, &LabelState::default());
    let number = fmt_number(view.id.number());
    let right = HeaderRight {
        context: &number,
        icon: Some(Icon::Rec),
        glyph: view.glyph,
        ..HeaderRight::default()
    };
    scene.extend(shell::frame(&labels, Rail::None, &right, strings));
    let inner = shell::content_inner(Rail::None);

    scene.push(components::pill(inner.x, TOP_Y, true, strings.rec_live));
    scene.push(Item::line(
        inner.x,
        TIMER_Y,
        inner.w,
        Align::Center,
        Face::Timer,
        &fmt_duration(shown_elapsed(view.elapsed_secs)),
        false,
    ));
    scene.extend(components::level_band(
        (SCREEN - BAND_W) / 2,
        BASELINE_Y,
        view.band.bars(),
    ));
    scene.push(Item::Invert {
        x: 0,
        y: 0,
        w: SCREEN,
        h: SCREEN,
    });
    scene
}

#[cfg(test)]
mod tests {
    use nota_core::params::K_BAND_BARS;
    use nota_core::view::Band;
    use nota_core::RecordingId;

    use super::*;
    use crate::components::{BAR_MAX, BAR_W};
    use crate::font;
    use crate::strings::EN;
    use crate::test_support::{assert_shell_rule, assert_valid, bounds, icons};

    fn band(bars: usize) -> Band {
        let mut band = Band::EMPTY;
        for i in 0..bars {
            band.push((i * 7 % 41) as u8);
        }
        band
    }

    fn band_of(height: u8) -> Band {
        let mut band = Band::EMPTY;
        for _ in 0..K_BAND_BARS {
            band.push(height);
        }
        band
    }

    fn view(number: u32, elapsed_secs: u64, band: Band) -> RecordingView {
        RecordingView {
            id: RecordingId::new(number).expect("valid id"),
            elapsed_secs,
            band,
            glyph: Default::default(),
        }
    }

    fn texts(scene: &Scene) -> Vec<(Face, String)> {
        scene
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Text { face, text, .. } => Some((*face, text.clone())),
                Item::Pill { text, .. } => Some((Face::Label, text.clone())),
                _ => None,
            })
            .collect()
    }

    /// The scene, checked: valid, everything but the chrome and the final inversion inside the
    /// content box (no rail: the whole width under the header).
    fn check(view: &RecordingView) -> Scene {
        let scene = recording(view, &EN);
        assert_valid(&scene);
        let labels = nav::labels(&Screen::Recording, &LabelState::default());
        let number = fmt_number(view.id.number());
        let right = HeaderRight {
            context: &number,
            icon: Some(Icon::Rec),
            ..HeaderRight::default()
        };
        let mut chrome = shell::frame(&labels, Rail::None, &right, &EN);
        chrome.extend(scene.items.last().cloned());
        assert_shell_rule(&scene, &chrome, Rail::None);
        scene
    }

    #[test]
    fn every_state_fits_without_a_cut() {
        for v in [
            view(48, 0, Band::EMPTY),
            view(48, 59 * 60 + 59, band(9)),
            view(48, 99 * 3600 + 59 * 60 + 59, band(40)),
            view(9_999_999, 3725, band(17)),
        ] {
            let scene = check(&v);
            for (_, text) in texts(&scene) {
                assert!(!text.contains(font::ELLIPSIS), "{text:?} was cut");
            }
        }
    }

    #[test]
    fn the_body_is_inverted_last_and_the_header_names_the_memo_by_the_dot() {
        let scene = check(&view(48, 42, band(5)));
        assert_eq!(scene.tone, Tone::Inverted);
        assert_eq!(
            scene.items.last(),
            Some(&Item::Invert {
                x: 0,
                y: 0,
                w: SCREEN,
                h: SCREEN,
            })
        );
        let header: Vec<_> = icons(&scene)
            .into_iter()
            .filter(|&(_, y, _)| y < shell::HEADER_H)
            .map(|(_, _, icon)| icon)
            .collect();
        assert_eq!(header, [Icon::Rec]);
        let words: Vec<String> = texts(&scene).into_iter().map(|(_, t)| t).collect();
        for word in ["STOP", "048", "LIVE", "00:42"] {
            assert!(words.iter().any(|w| w == word), "{word} in {words:?}");
        }
        assert!(
            !words.iter().any(|w| w.contains("MARK")),
            "no MARK word: {words:?}"
        );
        assert!(
            !scene.items.iter().any(|i| matches!(i, Item::VRule { .. })),
            "no rail and no divider: B does nothing while recording"
        );
    }

    #[test]
    fn the_timer_is_the_one_timer_element_in_mm_ss_and_never_shows_more_than_59_59() {
        for (secs, shown) in [
            (0, "00:00"),
            (59, "00:59"),
            (3599, "59:59"),
            (3750, "59:59"),
        ] {
            let scene = check(&view(48, secs, Band::EMPTY));
            let timer: Vec<_> = texts(&scene)
                .into_iter()
                .filter(|(face, _)| *face == Face::Timer)
                .map(|(_, t)| t)
                .collect();
            assert_eq!(timer, [shown]);
            assert!(texts(&scene).iter().all(|(face, _)| *face != Face::Display));
        }
        assert_eq!(shown_elapsed(59), 59, "P_REC_TICK is one second");
    }

    #[test]
    fn the_widest_timer_fits_the_content_box() {
        let inner = shell::content_inner(Rail::None);
        let widest = font::measure(Face::Timer, &fmt_duration(shown_elapsed(u64::MAX)));
        assert!(widest <= inner.w, "{widest} px in {} px", inner.w);
        assert_eq!(font::measure(Face::Timer, "59:59"), widest);
    }

    #[test]
    fn the_band_never_shows_more_than_k_band_bars_and_no_ticks() {
        for bars in [0, 1, K_BAND_BARS, 3 * K_BAND_BARS] {
            let scene = check(&view(48, bars as u64, band(bars)));
            let drawn = scene
                .items
                .iter()
                .filter(|i| matches!(i, Item::Rect { w, .. } if *w == BAR_W))
                .count();
            assert!(drawn <= K_BAND_BARS, "{bars} windows: {drawn} bars");
        }
    }

    /// The tallest bar (`BAR_MAX`) stays clear of the timer and the status line row.
    #[test]
    fn the_tallest_band_fits_between_the_timer_and_the_status_line() {
        let full = check(&view(48, 42, band_of(BAR_MAX)));
        let timer_bottom = TIMER_Y + Face::Timer.metrics().line_height;
        let top = BASELINE_Y - i32::from(BAR_MAX);
        assert!(
            top >= timer_bottom,
            "band top {top}, timer bottom {timer_bottom}"
        );
        assert!(full.items.iter().any(|i| bounds(i).1 == top));
    }

    /// One tick changes the timer and the band only (nothing else changes): the
    /// header, the pill and the format line stay, so the window of the partial refresh is the
    /// middle of the screen.
    #[test]
    fn a_tick_changes_only_the_timer_and_the_band() {
        let mut later = band(41);
        later.push(30);
        let before = check(&view(48, 41, band(41)));
        let after = check(&view(48, 42, later));
        let changed: Vec<&Item> = after
            .items
            .iter()
            .filter(|item| !before.items.contains(item))
            .chain(
                before
                    .items
                    .iter()
                    .filter(|item| !after.items.contains(item)),
            )
            .collect();
        assert!(!changed.is_empty());
        for item in changed {
            let (_, y, _, _) = bounds(item);
            assert!(y >= TIMER_Y, "{item:?} is above the timer");
        }
    }
}
