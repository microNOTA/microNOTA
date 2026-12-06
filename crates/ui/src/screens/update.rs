// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The `UPDATE` card (opened from `UPDATE ›`): the big
//! card of `SENDING ›` with the context `UPDATE`. With an offer: `NEW VERSION`, the version in TITLE, its size and date (or the
//! owner's card file, or a kept part), the dotted rule, `RUNNING` and the last look, `TAKES ABOUT 1 MIN` at the foot; A short
//! `START` (`RESUME`). Without one: `UP TO DATE`, the running version in TITLE, the channel, the rule, the last look or its failure
//! with the reason, and when the next look comes. A long `BACK`, B short `CHECK` (Check now).
//!
//! [`run`] draws the same card while the update runs: `UPDATE TO 0.2.0` over one list of
//! steps, the current one inverted and the finished ones ticked, the download's bar under its row; until the keeping the header says
//! `REC` and the rail `STOP`, from the keeping on no button is labelled and the foot says so. The toasts and the question are drawn
//! over cards by `screens::toast` and `screens::dialog`.

use nota_core::nav::{self, Rail, Screen};
use nota_core::refresh::Tone;
use nota_core::update::flow::ports::Phase;
use nota_core::update::flow::store::LookStatus;
use nota_core::update::shown::{Offer, Source};
use nota_core::view::{UpdateRunView, UpdateView};

use crate::components::{self, PROGRESS_W};
use crate::font::Face;
use crate::icons::Icon;
use crate::scene::{Align, Item, Scene};
use crate::screens::card::{big_card, Flow};
use crate::shell::{self, HeaderRight};
use crate::strings::Strings;

pub fn update(view: &UpdateView, strings: &Strings) -> Scene {
    let mut scene = Scene::new(Tone::Light);
    let labels = nav::labels(&Screen::Update, &view.label_state());
    let right = HeaderRight {
        context: strings.setting_update,
        battery: shell::battery_step(&view.battery),
        glyph: view.glyph,
        ..HeaderRight::default()
    };
    scene.extend(shell::frame(&labels, view.rail, &right, strings));
    let (card, inner) = big_card(shell::content_box(view.rail));
    scene.extend(card);

    let mut flow = Flow::new(inner);
    match &view.shown.offer {
        Some(offer) => offered(&mut scene, &mut flow, view, offer, strings),
        None => up_to_date(&mut scene, &mut flow, view, strings),
    }
    scene
}

/// The offer, then what runs now.
fn offered(
    scene: &mut Scene,
    flow: &mut Flow,
    view: &UpdateView,
    offer: &Offer,
    strings: &Strings,
) {
    flow.top(scene, strings.upd_new_version, None);
    flow.line(scene, Face::Title, &offer.version.to_string());
    let detail = match offer.source {
        Source::Release { size, .. } => strings.fmt_upd_release(size, view.published.as_ref()),
        Source::CardFile => strings.upd_card_file.to_string(),
        Source::Paused { have, size } => strings.fmt_upd_part(have, size),
    };
    if !detail.is_empty() {
        flow.line(scene, Face::Label, &detail);
    }
    flow.rule(scene);
    flow.pair(
        scene,
        Face::Label,
        strings.upd_running,
        &view.shown.running.to_string(),
    );
    look(scene, flow, view, strings);
    flow.foot(scene, strings.upd_takes, 0);
}

/// The running version and the channel, then the last look and the next one.
fn up_to_date(scene: &mut Scene, flow: &mut Flow, view: &UpdateView, strings: &Strings) {
    flow.top(scene, strings.upd_up_to_date, None);
    flow.line(scene, Face::Title, &view.shown.running.to_string());
    flow.line(scene, Face::Label, strings.upd_channel(view.shown.channel));
    flow.rule(scene);
    look(scene, flow, view, strings);
    if let Some(LookStatus::Failed(why)) = view.shown.result {
        flow.line(
            scene,
            Face::Label,
            &strings.look_failure(why).to_uppercase(),
        );
    }
    flow.pair(
        scene,
        Face::Label,
        strings.upd_next_look,
        strings.upd_with_a_sync,
    );
}

/// `LOOKED TODAY 14:02`, `LOOK FAILED …`, or `LOOKED NEVER` before the first look.
fn look(scene: &mut Scene, flow: &mut Flow, view: &UpdateView, strings: &Strings) {
    let head = match view.shown.result {
        Some(LookStatus::Failed(_)) => strings.upd_look_failed,
        _ => strings.upd_looked,
    };
    let when = match (view.shown.look, view.looked) {
        (None, _) => strings.upd_never.to_string(),
        (Some(_), Some(stamp)) => stamp.text().to_uppercase(),
        (Some(_), None) => String::new(),
    };
    flow.pair(scene, Face::Label, head, &when);
}

/// The steps of a run, in order; a step before the current one is done.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Step {
    Download,
    Check,
    Keep,
    Restart,
}

impl Step {
    /// The step a phase is in; the trial of the new A is the restart's wait.
    fn of(phase: Phase) -> Step {
        match phase {
            Phase::Idle | Phase::Downloading => Step::Download,
            Phase::Checking => Step::Check,
            Phase::Keeping => Step::Keep,
            Phase::HandingOver | Phase::Trial => Step::Restart,
        }
    }
}

/// Where the next row of the list starts: the left edge and the bottom of the last text.
fn pen(scene: &Scene) -> (i32, i32) {
    scene
        .items
        .iter()
        .rev()
        .find_map(|item| match item {
            Item::Text { x, y, face, .. } => Some((*x, *y + face.metrics().line_height)),
            _ => None,
        })
        .unwrap_or((0, 0))
}

/// The list of steps of a running update.
pub fn run(view: &UpdateRunView, strings: &Strings) -> Scene {
    let mut scene = Scene::new(Tone::Light);
    let right = HeaderRight {
        context: strings.setting_update,
        battery: shell::battery_step(&view.battery),
        glyph: view.glyph,
        ..HeaderRight::default()
    };
    scene.extend(shell::frame(&view.labels(), Rail::Slim, &right, strings));
    let (card, inner) = big_card(shell::content_box(Rail::Slim));
    scene.extend(card);

    let mut flow = Flow::new(inner);
    flow.top(&mut scene, &strings.fmt_upd_to(&view.to), None);
    let (x, mut y) = pen(&scene);
    let step = Step::of(view.phase);
    let downloading = step == Step::Download;
    let size = if view.total == 0 {
        String::new()
    } else {
        strings.fmt_upd_size(view.total)
    };
    let rows = [
        (Step::Download, strings.upd_step_download.to_owned(), size),
        (
            Step::Check,
            strings.upd_step_check.to_owned(),
            String::new(),
        ),
        (
            Step::Keep,
            strings.fmt_upd_keep(&view.running),
            String::new(),
        ),
        (
            Step::Restart,
            strings.upd_step_restart.to_owned(),
            strings.upd_step_minute.to_owned(),
        ),
    ];
    let (text_x, w) = (x + ROW_INDENT, PROGRESS_W + 6 - ROW_INDENT);
    for (row, name, right) in rows {
        y += ROW_GAP;
        let right = if row == Step::Download && downloading && view.total > 0 {
            strings.fmt_upd_progress(view.done, view.total)
        } else {
            right
        };
        scene.push(Item::line(
            text_x,
            y,
            w,
            Align::Left,
            Face::Label,
            &name,
            false,
        ));
        scene.push(Item::line(
            text_x,
            y,
            w,
            Align::Right,
            Face::Label,
            &right,
            false,
        ));
        if row < step {
            scene.push(Item::icon(x, y - 1, Icon::Check, false));
        }
        let line = Face::Label.metrics().line_height;
        if row == step {
            scene.push(Item::Invert {
                x: x - 2,
                y: y - 4,
                w: PROGRESS_W + 10,
                h: line + 7,
            });
        }
        y += line + 4;
        if row == Step::Download && downloading {
            scene.extend(components::progress(x, y + 2, view.segments()));
            y += components::PROGRESS_H + 4;
        }
    }
    if view.phase.owns_buttons() {
        flow.foot(&mut scene, strings.upd_no_buttons, 1);
        flow.foot(&mut scene, strings.upd_until_restart, 0);
    } else {
        flow.foot(&mut scene, strings.upd_hold_to_record, 0);
    }
    scene
}

/// Between the list's rows, and the step names' indent for the tick.
const ROW_GAP: i32 = 10;
const ROW_INDENT: i32 = 14;

#[cfg(test)]
mod tests {
    use nota_core::nav::{Label, Rail};
    use nota_core::params::UpdateChannel;
    use nota_core::settings::sending::{Day, Hm, Stamp};
    use nota_core::time::{LocalTime, UnixSecs};
    use nota_core::update::flow::store::LookFailure;
    use nota_core::update::shown::UpdateShown;
    use nota_core::update::version::Version;
    use nota_core::BatteryReading;

    use super::*;
    use crate::icons::Icon;
    use crate::scene::Item;
    use crate::strings::EN;
    use crate::test_support::{assert_shell_rule, assert_valid};

    fn view(offer: Option<Offer>, result: Option<LookStatus>, rail: Rail) -> UpdateView {
        UpdateView {
            shown: UpdateShown {
                running: Version::new(0, 1, 0),
                channel: UpdateChannel::Stable,
                look: result.map(|_| UnixSecs::new(1_790_000_000)),
                result,
                offer,
            },
            looked: result.map(|_| Stamp {
                day: Day::Today,
                at: Hm {
                    hour: 14,
                    minute: 2,
                },
            }),
            published: LocalTime::new(2026, 11, 12, 9, 0, 0),
            battery: BatteryReading::new(3900, 82).unwrap_or_else(BatteryReading::none),
            rail,
            glyph: Default::default(),
        }
    }

    fn release(size: Option<u64>) -> Option<Offer> {
        Some(Offer {
            version: Version::new(0, 2, 0),
            source: Source::Release {
                published: None,
                size,
            },
        })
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

    #[test]
    fn an_offer_says_the_version_its_size_and_date_and_what_runs() {
        let shown = texts(&update(
            &view(
                release(Some(4_587_520)),
                Some(LookStatus::Answered),
                Rail::Slim,
            ),
            &EN,
        ));
        for want in [
            "START",
            "BACK",
            "UPDATE",
            "NEW VERSION",
            "0.2.0",
            "4.4 MB \u{b7} 12 NOV",
            "RUNNING",
            "0.1.0",
            "LOOKED",
            "TODAY 14:02",
            "TAKES ABOUT 1 MIN",
        ] {
            assert!(shown.iter().any(|t| t == want), "{want:?} in {shown:?}");
        }
    }

    #[test]
    fn a_card_file_and_a_kept_part_say_where_the_version_is() {
        let card = Some(Offer {
            version: Version::new(0, 2, 0),
            source: Source::CardFile,
        });
        let shown = texts(&update(&view(card, None, Rail::Slim), &EN));
        assert!(shown.contains(&"FIRMWARE.BIN ON THE CARD".to_string()));
        assert!(shown.contains(&"NEVER".to_string()), "{shown:?}");
        let part = Some(Offer {
            version: Version::new(0, 2, 0),
            source: Source::Paused {
                have: 1_887_436,
                size: 4_587_520,
            },
        });
        let shown = texts(&update(&view(part, None, Rail::Slim), &EN));
        assert!(shown.contains(&"1.8 OF 4.4 MB ON THE CARD".to_string()));
        assert!(shown.contains(&"RESUME".to_string()), "{shown:?}");
    }

    #[test]
    fn without_an_offer_the_card_says_the_channel_the_look_and_its_failure() {
        let failed = Some(LookStatus::Failed(LookFailure::NoAnswer));
        let shown = texts(&update(&view(None, failed, Rail::Slim), &EN));
        let want = [
            "BACK",
            "UPDATE",
            "UP TO DATE",
            "0.1.0",
            "STABLE CHANNEL",
            "LOOK FAILED",
            "TODAY 14:02",
            "NO ANSWER",
            "NEXT LOOK",
            "WITH A SYNC",
        ];
        assert_eq!(shown, want, "no START without an offer");
    }

    #[test]
    fn every_state_is_valid_at_both_rails() {
        for rail in [Rail::Slim, Rail::Expanded] {
            for (offer, result) in [
                (release(Some(4_587_520)), Some(LookStatus::Answered)),
                (release(None), None),
                (
                    Some(Offer {
                        version: Version::new(10, 20, 30),
                        source: Source::Paused {
                            have: 99 << 20,
                            size: 100 << 20,
                        },
                    }),
                    Some(LookStatus::Failed(LookFailure::NoAnswer)),
                ),
                (None, Some(LookStatus::Failed(LookFailure::BadAnswer))),
                (None, None),
            ] {
                let view = view(offer, result, rail);
                let scene = update(&view, &EN);
                assert_valid(&scene);
                let shell = shell::frame(
                    &nav::labels(&Screen::Update, &view.label_state()),
                    rail,
                    &HeaderRight {
                        context: EN.setting_update,
                        battery: shell::battery_step(&view.battery),
                        ..HeaderRight::default()
                    },
                    &EN,
                );
                assert_shell_rule(&scene, &shell, rail);
            }
        }
    }

    fn run_view(phase: Phase, done: u64, total: u64) -> UpdateRunView {
        UpdateRunView {
            phase,
            to: Version::new(0, 2, 0),
            running: Version::new(0, 1, 0),
            done,
            total,
            battery: BatteryReading::new(3900, 82).unwrap_or_else(BatteryReading::none),
            glyph: Default::default(),
        }
    }

    /// The steps in order, the finished ones ticked, the current one inverted, the bar only under the
    /// download, and the foot says whose the buttons are.
    #[test]
    fn the_steps_tick_off_and_the_foot_says_whose_the_buttons_are() {
        let ticks = |scene: &Scene| {
            scene
                .items
                .iter()
                .filter(|i| {
                    matches!(
                        i,
                        Item::Bitmap {
                            icon: Icon::Check,
                            ..
                        }
                    )
                })
                .count()
        };
        let bars = |scene: &Scene| {
            scene
                .items
                .iter()
                .filter(|i| matches!(i, Item::Rect { h, .. } if *h == components::PROGRESS_H))
                .count()
        };
        for (phase, done_steps, own) in [
            (Phase::Downloading, 0, false),
            (Phase::Checking, 1, false),
            (Phase::Keeping, 2, true),
            (Phase::HandingOver, 3, true),
            (Phase::Trial, 3, true),
        ] {
            let scene = run(&run_view(phase, 1_887_436, 4_587_520), &EN);
            let shown = texts(&scene);
            for want in [
                "UPDATE TO 0.2.0",
                "DOWNLOAD",
                "CHECK",
                "KEEP 0.1.0",
                "RESTART",
                "~1 MIN",
            ] {
                assert!(
                    shown.iter().any(|t| t == want),
                    "{phase:?}: {want:?} in {shown:?}"
                );
            }
            assert_eq!(ticks(&scene), done_steps, "{phase:?}");
            assert_eq!(bars(&scene) > 0, phase == Phase::Downloading, "{phase:?}");
            assert_eq!(
                shown.iter().any(|t| t == "NO BUTTONS UNTIL"),
                own,
                "{phase:?}"
            );
            assert_eq!(
                shown.iter().any(|t| t == "HOLD A TO RECORD: IT STOPS"),
                !own,
                "{phase:?}"
            );
            let labels = run_view(phase, 0, 0).labels();
            assert_eq!(
                labels.a,
                if own {
                    [None; 2]
                } else {
                    [None, Some(Label::Rec)]
                }
            );
            assert_eq!(
                labels.b,
                if own {
                    [None; 2]
                } else {
                    [Some(Label::Stop), None]
                }
            );
        }
        let downloading = texts(&run(
            &run_view(Phase::Downloading, 1_887_436, 4_587_520),
            &EN,
        ));
        assert!(
            downloading.iter().any(|t| t == "1.8/4.4 MB"),
            "{downloading:?}"
        );
        let checking = texts(&run(&run_view(Phase::Checking, 4_587_520, 4_587_520), &EN));
        assert!(checking.iter().any(|t| t == "4.4 MB"), "{checking:?}");
    }

    #[test]
    fn the_bar_fills_with_the_bytes_and_never_past_the_end() {
        for (done, total, want) in [
            (0, 0, 0),
            (0, 4_587_520, 0),
            (1_887_436, 4_587_520, 4),
            (4_587_519, 4_587_520, 9),
            (4_587_520, 4_587_520, 10),
            (9_000_000, 4_587_520, 10),
        ] {
            assert_eq!(run_view(Phase::Downloading, done, total).segments(), want);
        }
    }

    #[test]
    fn every_phase_is_valid_on_the_slim_rail_and_keeps_the_shell() {
        for phase in [
            Phase::Idle,
            Phase::Downloading,
            Phase::Checking,
            Phase::Keeping,
            Phase::HandingOver,
            Phase::Trial,
        ] {
            let view = run_view(phase, 99 << 20, 100 << 20);
            let scene = run(&view, &EN);
            assert_valid(&scene);
            let shell = shell::frame(
                &view.labels(),
                Rail::Slim,
                &HeaderRight {
                    context: EN.setting_update,
                    battery: shell::battery_step(&view.battery),
                    ..HeaderRight::default()
                },
                &EN,
            );
            assert_shell_rule(&scene, &shell, Rail::Slim);
        }
    }
}
