// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The toast: the panel docked at the bottom over the
//! current screen, with the LABEL kind line, the TITLE message (shortened with an ellipsis), and
//! on the last line an optional LABEL detail and the 5-segment countdown of a timed toast (full,
//! then the last full segment hatched, then empty, `components::countdown`). The
//! toast is inverted relative to the body: over an inverted screen (recording) its own area is
//! inverted once more. Nothing above `components::TOAST_Y` changes.

use nota_core::refresh::Tone;
use nota_core::view::ToastView;

use crate::components::{self, COUNTDOWN_W, TOAST_H, TOAST_Y};
use crate::font::Face;
use crate::scene::{Align, Item, Scene};
use crate::strings::Strings;
use crate::SCREEN;

/// Padding inside the toast's inverted inside.
const PAD: i32 = 4;
/// The lines below the inside's top edge: kind, message, and the detail with the countdown.
const KIND_DY: i32 = 4;
const MESSAGE_DY: i32 = 18;
const LAST_DY: i32 = 37;
/// Between the detail and the countdown.
const DETAIL_GAP: i32 = 4;

/// Width of the detail line next to the countdown.
pub const DETAIL_W: i32 = components::toast_inner().2 - 2 * PAD - COUNTDOWN_W - DETAIL_GAP;
/// Width of the kind line and the message.
pub const LINE_W: i32 = components::toast_inner().2 - 2 * PAD;

/// `under` with the toast `view` over its bottom.
pub fn over(mut under: Scene, view: &ToastView, strings: &Strings) -> Scene {
    let kind = strings.toast_kind(&view.kind);
    let detail = strings.toast_detail(&view.kind);
    let message = strings.toast_message(&view.kind);
    let (ix, iy, _, _) = components::toast_inner();
    let x = ix + PAD;
    let mut content = vec![
        Item::line(
            x,
            iy + KIND_DY,
            LINE_W,
            Align::Left,
            Face::Label,
            &kind,
            false,
        ),
        Item::line(
            x,
            iy + MESSAGE_DY,
            LINE_W,
            Align::Left,
            Face::Title,
            &message,
            false,
        ),
    ];
    if let Some(detail) = detail {
        content.push(Item::line(
            x,
            iy + LAST_DY,
            DETAIL_W,
            Align::Left,
            Face::Label,
            &detail,
            false,
        ));
    }
    if let Some(remaining) = view.countdown {
        content.extend(components::countdown(
            x + LINE_W - COUNTDOWN_W,
            iy + LAST_DY,
            remaining,
        ));
    }
    under.extend(components::toast_panel(content));
    if under.tone == Tone::Inverted {
        under.push(Item::Invert {
            x: 0,
            y: TOAST_Y,
            w: SCREEN,
            h: TOAST_H,
        });
    }
    under
}

#[cfg(test)]
mod tests {
    use nota_core::connect::{Kind, Kinds};
    use nota_core::frame::Color;
    use nota_core::nav::Rail;
    use nota_core::params::P_PULL_MAX;
    use nota_core::settings::Ssid;
    use nota_core::update::check::Refusal;
    use nota_core::update::flow::install::{Failure, Stop};
    use nota_core::update::flow::ports::{FetchError, Keep};
    use nota_core::update::flow::start::Missing;
    use nota_core::update::flow::trial::Notice;
    use nota_core::update::manifest::Refusal as Misfit;
    use nota_core::update::version::Version;
    use nota_core::view::{Band, HomeView, MemoCount, RecordingView, ToastKind, ToastView};
    use nota_core::{BatteryReading, Frame, RecordingId};

    use super::*;
    use crate::draw::Renderer;
    use crate::font::{self, ELLIPSIS};
    use crate::scene::{Paint, SceneRenderer};
    use crate::screens::{home, recording};
    use crate::strings::EN;
    use crate::test_support::{assert_shell_rule, assert_valid};

    fn every_kind() -> Vec<ToastKind> {
        vec![
            ToastKind::SettingClock,
            ToastKind::CardFull { kept: false },
            ToastKind::CardFull { kept: true },
            ToastKind::RecordingLimit,
            ToastKind::NoCard,
            ToastKind::SaveFailed,
            ToastKind::TooShort,
            ToastKind::CannotPlay,
            ToastKind::BatteryLow,
            ToastKind::DeleteFailed,
            ToastKind::WebBatteryTooLow,
            ToastKind::WebClosedBatteryLow,
            ToastKind::SetupJoinFailed(
                Ssid::parse("Thirty-two bytes of network name").expect("name"),
            ),
            ToastKind::NotYet,
            ToastKind::TxKeyRejected,
            ToastKind::TxNoCredit,
            ToastKind::SetOnThePage,
            ToastKind::Done,
            ToastKind::Reopened,
            ToastKind::Undone,
            ToastKind::Dropped,
            ToastKind::AgendaFull,
            ToastKind::Pulled(1),
            ToastKind::Pulled(3),
            ToastKind::Pulled(P_PULL_MAX),
            ToastKind::Synced(3, Kinds::one(Kind::Google)),
            ToastKind::Synced(400, Kinds::two(Kind::Google, Kind::Microsoft)),
            ToastKind::UsbFlashBusy,
            ToastKind::UpdateMissing(Missing::Battery),
            ToastKind::UpdatePaused(Stop::TimeUp),
            ToastKind::UpdateRefused {
                why: Refusal::Hash,
                stays: Version::new(0, 1, 0),
            },
            ToastKind::UpdateFailed {
                why: Failure::Handover,
                stays: Version::new(0, 1, 0),
            },
            ToastKind::UpdateNotice(Notice::Updated(Version::new(0, 2, 0))),
            ToastKind::UpdateNotice(Notice::Failed {
                failed: Version::new(0, 2, 0),
                back_on: Version::new(0, 1, 0),
            }),
        ]
    }

    /// Every update toast over the widest versions.
    fn update_kinds() -> Vec<ToastKind> {
        let wide = Version::new(10, 20, 30);
        let mut kinds = Vec::new();
        for missing in [
            Missing::Card,
            Missing::Room,
            Missing::Battery,
            Missing::Recording,
            Missing::Playing,
            Missing::Slot,
            Missing::Fit(Misfit::Inconsistent),
            Missing::Fit(Misfit::Board),
            Missing::Fit(Misfit::Chip),
            Missing::Fit(Misfit::UpdaterTooOld),
            Missing::Fit(Misfit::DataGeneration),
        ] {
            kinds.push(ToastKind::UpdateMissing(missing));
        }
        for why in [
            Stop::Recording,
            Stop::Owner,
            Stop::TimeUp,
            Stop::Net(FetchError::Unreachable),
            Stop::Net(FetchError::Refused),
            Stop::Net(FetchError::Cut),
        ] {
            kinds.push(ToastKind::UpdatePaused(why));
        }
        for why in Refusal::ALL {
            kinds.push(ToastKind::UpdateRefused {
                why,
                stays: wide.clone(),
            });
        }
        for why in [
            Failure::Card,
            Failure::Keep(Keep::Source),
            Failure::Keep(Keep::Card),
            Failure::Keep(Keep::Mismatch),
            Failure::Handover,
        ] {
            kinds.push(ToastKind::UpdateFailed {
                why,
                stays: wide.clone(),
            });
        }
        kinds.push(ToastKind::UpdateNotice(Notice::Updated(wide.clone())));
        kinds.push(ToastKind::UpdateNotice(Notice::Failed {
            failed: wide.clone(),
            back_on: wide,
        }));
        kinds
    }

    fn home_scene() -> Scene {
        home::home(
            &HomeView {
                now: None,
                memos: MemoCount::Count(47),
                stats: None,
                battery: BatteryReading::new(3900, 80).expect("reading"),
                web: None,
                rail: Rail::Expanded,
                shortcuts: nota_core::nav::LabelState::default().shortcuts,
                glyph: Default::default(),
                timeline: Vec::new(),
                zone_missing: false,
                plain_card: false,
                saver: false,
                update: false,
            },
            &EN,
        )
    }

    fn recording_scene() -> Scene {
        let mut band = Band::EMPTY;
        for i in 0..30 {
            band.push(i * 3 % 40);
        }
        recording::recording(
            &RecordingView {
                id: RecordingId::new(48).expect("valid id"),
                elapsed_secs: 30,
                band,
                glyph: Default::default(),
            },
            &EN,
        )
    }

    fn fresh(kind: ToastKind) -> ToastView {
        ToastView {
            countdown: kind.timed().then_some(components::COUNTDOWN_SEGMENTS),
            kind,
        }
    }

    fn render(scene: &Scene) -> Frame {
        Renderer::default().render(scene).expect("no legacy item")
    }

    fn rows_equal_above(a: &Frame, b: &Frame, y_end: i32) -> bool {
        (0..y_end as usize).all(|y| (0..SCREEN as usize).all(|x| a.get(x, y) == b.get(x, y)))
    }

    #[test]
    fn a_toast_never_changes_anything_above_its_panel() {
        for under in [home_scene(), recording_scene()] {
            let plain = render(&under);
            for kind in every_kind() {
                let scene = over(under.clone(), &fresh(kind.clone()), &EN);
                assert_valid(&scene);
                assert_eq!(scene.tone, under.tone);
                assert_eq!(&scene.items[..under.items.len()], &under.items[..]);
                let toast_items = scene.items[under.items.len()..].to_vec();
                for item in &toast_items {
                    let (_, y, _, _) = crate::test_support::bounds(item);
                    assert!(y >= TOAST_Y, "{kind:?}: {item:?}");
                }
                let mut shell = under.items.clone();
                shell.extend(toast_items);
                assert_shell_rule(&scene, &shell, Rail::Expanded);
                assert!(
                    rows_equal_above(&plain, &render(&scene), TOAST_Y),
                    "{kind:?}"
                );
            }
        }
    }

    #[test]
    fn the_toast_is_inverted_relative_to_the_body() {
        let (ix, iy, iw, ih) = components::toast_inner();
        let corner =
            |scene: Scene| render(&scene).get((ix + iw - 2) as usize, (iy + ih - 2) as usize);
        let kind = ToastKind::SettingClock;
        assert_eq!(
            corner(over(home_scene(), &fresh(kind.clone()), &EN)),
            Color::Black
        );
        assert_eq!(
            corner(over(recording_scene(), &fresh(kind), &EN)),
            Color::White
        );
        let outer = |scene: Scene| render(&scene).get(100, TOAST_Y as usize);
        assert_eq!(
            outer(over(home_scene(), &fresh(ToastKind::NoCard), &EN)),
            Color::Black
        );
        assert_eq!(
            outer(over(recording_scene(), &fresh(ToastKind::NoCard), &EN)),
            Color::White
        );
    }

    #[test]
    fn only_a_timed_toast_shows_the_countdown() {
        let segments = |scene: &Scene| {
            scene
                .items
                .iter()
                .filter(|i| matches!(i, Item::Rect { h, .. } if *h == components::COUNTDOWN_H))
                .count()
        };
        for kind in every_kind() {
            let scene = over(home_scene(), &fresh(kind.clone()), &EN);
            let expected = if kind.timed() { 5 } else { 0 };
            assert_eq!(
                segments(&scene) - segments(&home_scene()),
                expected,
                "{kind:?}"
            );
        }
    }

    /// The segment paints of the countdown, left to right (the five of the toast's last line).
    fn paints(scene: &Scene) -> Vec<Paint> {
        scene
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Rect { h, paint, .. } if *h == components::COUNTDOWN_H => Some(*paint),
                _ => None,
            })
            .collect()
    }

    fn at_remaining(under: Scene, remaining: u8) -> Scene {
        let view = ToastView {
            kind: ToastKind::Done,
            countdown: Some(remaining),
        };
        over(under, &view, &EN)
    }

    /// Full, then the last full segment hatched, the one hatched
    /// before it empty; no segment goes from full to empty.
    #[test]
    fn the_countdown_reads_full_then_hatched_then_empty_from_the_right() {
        use Paint::{Hatch, Ink, Paper};
        let under = home_scene();
        let base = paints(&under).len();
        let expect = [
            (5, [Ink, Ink, Ink, Ink, Ink]),
            (4, [Ink, Ink, Ink, Ink, Hatch]),
            (3, [Ink, Ink, Ink, Hatch, Paper]),
            (2, [Ink, Ink, Hatch, Paper, Paper]),
            (1, [Ink, Hatch, Paper, Paper, Paper]),
            (0, [Paper, Paper, Paper, Paper, Paper]),
        ];
        for (remaining, segments) in expect {
            let scene = at_remaining(under.clone(), remaining);
            assert_eq!(paints(&scene)[base..], segments, "{remaining} left");
        }
    }

    /// A step changes pixels only inside the countdown, so the partial refresh of a fifth stays
    /// the small one, and every step changes something (it is one refresh, never none).
    #[test]
    fn a_step_changes_only_the_countdown_and_always_something() {
        let (ix, iy, _, _) = components::toast_inner();
        let x0 = ix + PAD + LINE_W - COUNTDOWN_W;
        let y0 = iy + LAST_DY;
        for under in [home_scene(), recording_scene()] {
            for remaining in (1..=components::COUNTDOWN_SEGMENTS).rev().skip(1) {
                let before = render(&at_remaining(under.clone(), remaining + 1));
                let after = render(&at_remaining(under.clone(), remaining));
                let mut changed = 0;
                for y in 0..SCREEN as usize {
                    for x in 0..SCREEN as usize {
                        if before.get(x, y) != after.get(x, y) {
                            changed += 1;
                            let inside = (x0..x0 + COUNTDOWN_W).contains(&(x as i32))
                                && (y0..y0 + components::COUNTDOWN_H).contains(&(y as i32));
                            assert!(inside, "({x}, {y}) outside the countdown");
                        }
                    }
                }
                assert!(changed > 0, "{remaining} left looks like {}", remaining + 1);
            }
        }
    }

    /// Every fixed text fits its line without a cut; only a long network name is shortened.
    #[test]
    fn every_toast_text_fits_its_line() {
        for (name, text) in EN.toasts() {
            assert!(font::measure(Face::Label, text.kind) <= LINE_W, "{name}");
            assert!(font::measure(Face::Title, text.message) <= LINE_W, "{name}");
            if let Some(detail) = text.detail {
                assert!(font::measure(Face::Label, detail) <= DETAIL_W, "{name}");
            }
        }
        let long = ToastKind::SetupJoinFailed(
            Ssid::parse("Thirty-two bytes of network name").expect("name"),
        );
        let scene = over(home_scene(), &fresh(long), &EN);
        assert!(scene
            .texts()
            .any(|i| matches!(i, Item::Text { text, .. } if text.ends_with(ELLIPSIS))));
    }

    /// The kind, the message and the detail of every update toast fit their lines whole, with the
    /// widest versions, and say the words of the string table.
    #[test]
    fn every_update_toast_fits_its_lines_and_says_the_sheets_words() {
        for kind in update_kinds() {
            let (line, message) = (EN.toast_kind(&kind), EN.toast_message(&kind));
            assert!(
                font::measure(Face::Label, &line) <= LINE_W,
                "{kind:?}: {line}"
            );
            assert!(
                font::measure(Face::Title, &message) <= LINE_W,
                "{kind:?}: {message}"
            );
            if let Some(detail) = EN.toast_detail(&kind) {
                assert!(
                    font::measure(Face::Label, &detail) <= DETAIL_W,
                    "{kind:?}: {detail}"
                );
            }
            assert_valid(&over(home_scene(), &fresh(kind), &EN));
        }
        let say = |kind: ToastKind| {
            (
                EN.toast_kind(&kind),
                EN.toast_message(&kind),
                EN.toast_detail(&kind),
            )
        };
        let (x, y) = (Version::new(0, 2, 0), Version::new(0, 1, 0));
        assert_eq!(
            say(ToastKind::UpdateMissing(Missing::Battery)),
            (
                "CAN'T UPDATE".to_owned(),
                "Battery too low".to_owned(),
                Some("30 % OR USB".to_owned())
            )
        );
        assert_eq!(
            say(ToastKind::UpdateMissing(Missing::Card)).2,
            None,
            "only the battery has a detail"
        );
        assert_eq!(
            say(ToastKind::UpdatePaused(Stop::Net(FetchError::Cut))),
            (
                "DOWNLOAD PAUSED".to_owned(),
                "Connection lost".to_owned(),
                Some("PART KEPT".to_owned())
            )
        );
        assert_eq!(
            say(ToastKind::UpdateRefused {
                why: Refusal::Hash,
                stays: y.clone()
            }),
            (
                "UPDATE STOPPED".to_owned(),
                "File damaged".to_owned(),
                Some("0.1.0 STAYS".to_owned())
            )
        );
        assert_eq!(
            say(ToastKind::UpdateNotice(Notice::Updated(x.clone()))),
            ("UPDATE".to_owned(), "Updated to 0.2.0".to_owned(), None)
        );
        assert_eq!(
            say(ToastKind::UpdateNotice(Notice::Failed {
                failed: x,
                back_on: y
            })),
            (
                "UPDATE TO 0.2.0 FAILED".to_owned(),
                "Back on 0.1.0".to_owned(),
                Some("NOT OFFERED AGAIN".to_owned())
            )
        );
    }

    /// The count in words, up to `P_PULL_MAX`, whole on the TITLE line.
    #[test]
    fn the_pulls_toast_names_the_count_and_fits_at_the_cap() {
        for (n, message) in [
            (1, "1 change from n8n"),
            (3, "3 changes from n8n"),
            (P_PULL_MAX, "50 changes from n8n"),
        ] {
            let kind = ToastKind::Pulled(n);
            assert_eq!(EN.toast_message(&kind), message);
            assert!(font::measure(Face::Title, message) <= LINE_W, "{n}");
            let scene = over(home_scene(), &fresh(kind), &EN);
            assert!(scene
                .texts()
                .any(|i| matches!(i, Item::Text { text, .. } if text == message)));
            assert!(scene
                .texts()
                .any(|i| matches!(i, Item::Text { text, .. } if text == "UNDO ON THE PAGE")));
        }
    }

    /// The providers over the count in words, every provider and the most one session can change
    /// (two reads of `P_CONN_APPLY_MAX` items) whole on their lines.
    #[test]
    fn the_connectors_toast_names_the_providers_over_the_count() {
        use nota_core::params::P_CONN_APPLY_MAX;
        let most = u32::try_from(2 * P_CONN_APPLY_MAX).expect("fits");
        let say = |kind: ToastKind| {
            (
                EN.toast_kind(&kind),
                EN.toast_message(&kind),
                EN.toast_detail(&kind),
            )
        };
        let detail = Some("UNDO ON THE PAGE".to_owned());
        assert_eq!(
            say(ToastKind::Synced(3, Kinds::one(Kind::Google))),
            ("GOOGLE".to_owned(), "3 changes".to_owned(), detail.clone())
        );
        assert_eq!(
            say(ToastKind::Synced(1, Kinds::one(Kind::CalDav))),
            ("CALDAV".to_owned(), "1 change".to_owned(), detail.clone())
        );
        assert_eq!(
            say(ToastKind::Synced(
                5,
                Kinds::two(Kind::Google, Kind::Microsoft)
            )),
            (
                "GOOGLE \u{b7} MICROSOFT".to_owned(),
                "5 changes".to_owned(),
                detail
            )
        );
        for kinds in [
            Kinds::one(Kind::CalDav),
            Kinds::one(Kind::Microsoft),
            Kinds::two(Kind::Microsoft, Kind::Google),
        ] {
            let kind = ToastKind::Synced(most, kinds);
            let (line, message) = (EN.toast_kind(&kind), EN.toast_message(&kind));
            assert!(font::measure(Face::Label, &line) <= LINE_W, "{line}");
            assert!(font::measure(Face::Title, &message) <= LINE_W, "{message}");
            assert_valid(&over(home_scene(), &fresh(kind), &EN));
        }
    }
}
