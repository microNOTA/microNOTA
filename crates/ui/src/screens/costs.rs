// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `COSTS ›`: the big
//! card of `SENDING ›` with two blocks, `THIS MONTH` and `TOTAL`. Each block is its LABEL heading
//! with the sum in TITLE on its right and `TRANSCRIBE` / `ORGANISE` in LABEL under it with their
//! parts (no `$`); `~` stands before a sum or a part that holds estimated use, `~ SOME USE
//! ESTIMATED` is drawn above the foot only when one does, and `ESTIMATE IN USD` is the foot. The
//! slim rail, A long closes the card.
//!
//! Drawn with `card::Flow::{pair, headed, foot}` and `Strings::{fmt_cost_sum, fmt_cost_part}`.

use nota_core::nav::{self, LabelState, Screen};
use nota_core::refresh::Tone;
use nota_core::usage::Cost;
use nota_core::view::CostsView;

use crate::font::Face;
use crate::scene::Scene;
use crate::screens::card::{big_card, Flow};
use crate::shell::{self, HeaderRight};
use crate::strings::Strings;

pub fn costs(view: &CostsView, strings: &Strings) -> Scene {
    let mut scene = Scene::new(Tone::Light);
    let labels = nav::labels(&Screen::Costs, &LabelState::default());
    let right = HeaderRight {
        context: strings.setting_costs,
        battery: shell::battery_step(&view.battery),
        glyph: view.glyph,
        ..HeaderRight::default()
    };
    scene.extend(shell::frame(&labels, view.rail, &right, strings));
    let (card, inner) = big_card(shell::content_box(view.rail));
    scene.extend(card);

    let mut flow = Flow::new(inner);
    block(
        &mut scene,
        &mut flow,
        strings.costs_this_month,
        &view.month,
        strings,
    );
    flow.rule(&mut scene);
    block(
        &mut scene,
        &mut flow,
        strings.costs_total,
        &view.total,
        strings,
    );
    if view.any_estimated() {
        flow.foot(&mut scene, strings.costs_some_estimated, 1);
    }
    flow.foot(&mut scene, strings.costs_estimate_in_usd, 0);
    scene
}

/// One block: the heading with the sum, then the two parts.
fn block(scene: &mut Scene, flow: &mut Flow, head: &str, cost: &Cost, strings: &Strings) {
    let sum = strings.fmt_cost_sum(cost.total(), cost.estimated(), cost.total_small());
    flow.headed(scene, head, Face::Title, &sum);
    let tx = strings.fmt_cost_part(cost.tx(), cost.tx_estimated, cost.tx_small());
    flow.pair(scene, Face::Label, strings.setting_transcribe, &tx);
    let org = strings.fmt_cost_part(cost.org(), cost.org_estimated, cost.org_small());
    flow.pair(scene, Face::Label, strings.setting_organise, &org);
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used)]

    use nota_core::nav::Rail;
    use nota_core::usage::{cost, Cost, Prices, Usage};
    use nota_core::BatteryReading;

    use super::*;
    use crate::scene::Item;
    use crate::screens::card::big_card;
    use crate::strings::EN;
    use crate::test_support::{assert_shell_rule, assert_valid};

    fn view(month: Usage, total: Usage, rail: Rail) -> CostsView {
        CostsView {
            month: cost(&month, &Prices::REFERENCE),
            total: cost(&total, &Prices::REFERENCE),
            battery: BatteryReading::new(3900, 82).unwrap_or_else(BatteryReading::none),
            rail,
            glyph: Default::default(),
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

    /// 42 audio minutes and known token counts this month. The amounts are worked out
    /// here in millionths of a dollar from the reference prices (USD 0.0045 a minute,
    /// 0.10 and 0.50 per million tokens) and rounded half up to cents, a part at a time.
    #[test]
    fn the_card_says_each_amount_of_42_minutes_and_known_tokens() {
        let mut month = Usage::transcribed(42 * 60);
        month.add(&Usage::tokens(1_800_000, 600_000));
        let mut total = month;
        total.add(&Usage::transcribed(40 * 60));
        total.add(&Usage::tokens(200_000, 100_000));
        let cents = |micro: u64| (micro + 5_000) / 10_000;
        let (m_tx, m_org) = (cents(42 * 4_500), cents(1_800_000 / 10 + 600_000 / 2));
        let (t_tx, t_org) = (cents(82 * 4_500), cents(2_000_000 / 10 + 700_000 / 2));
        assert_eq!((m_tx, m_org, t_tx, t_org), (19, 48, 37, 55));
        let scene = costs(&view(month, total, Rail::Slim), &EN);
        let shown = texts(&scene);
        let wanted = [
            "THIS MONTH".to_string(),
            format!("${}.{:02}", (m_tx + m_org) / 100, (m_tx + m_org) % 100),
            "TRANSCRIBE".to_string(),
            format!("0.{m_tx:02}"),
            "ORGANISE".to_string(),
            format!("0.{m_org:02}"),
            "TOTAL".to_string(),
            format!("${}.{:02}", (t_tx + t_org) / 100, (t_tx + t_org) % 100),
            format!("0.{t_tx:02}"),
            format!("0.{t_org:02}"),
            "ESTIMATE IN USD".to_string(),
        ];
        assert_eq!(wanted[1], "$0.67");
        assert_eq!(wanted[7], "$0.92");
        for text in &wanted {
            assert!(shown.contains(text), "{text:?} in {shown:?}");
        }
        assert!(
            !shown.iter().any(|t| t.contains('~')),
            "every count is reported: no mark and no note: {shown:?}"
        );
    }

    #[test]
    fn a_block_with_an_estimate_is_marked_on_its_sum_and_part_and_the_note_comes_with_it() {
        // ten minutes are $0.045, five cents rounded half up
        let month = Usage::transcribed(600);
        let mut total = month;
        total.add(&Usage::tokens_est(1_000, 1_000));
        let shown = texts(&costs(&view(month, total, Rail::Slim), &EN));
        let want = [
            "BACK",
            "COSTS",
            "THIS MONTH",
            "$0.05",
            "TRANSCRIBE",
            "0.05",
            "ORGANISE",
            "0.00",
            "TOTAL",
            "~$0.05",
            "TRANSCRIBE",
            "0.05",
            "ORGANISE",
            "~<0.01",
            "~ SOME USE ESTIMATED",
            "ESTIMATE IN USD",
        ];
        assert_eq!(
            shown, want,
            "the sum and the part that holds it, nothing else"
        );
    }

    #[test]
    fn a_part_under_half_a_cent_is_less_than_a_cent_and_only_nothing_is_zero() {
        // 600 tokens in, 1 000 out: 0.0006 dollars, a sum of two lines that both round to 0.00
        let used = Usage::tokens(1_000, 1_000);
        let shown = texts(&costs(&view(used, used, Rail::Slim), &EN));
        assert_eq!(
            shown.iter().filter(|t| *t == "<$0.01").count(),
            2,
            "{shown:?}"
        );
        assert_eq!(
            shown.iter().filter(|t| *t == "<0.01").count(),
            2,
            "{shown:?}"
        );
        assert_eq!(
            shown.iter().filter(|t| *t == "0.00").count(),
            2,
            "{shown:?}"
        );
        let none = texts(&costs(&view(Usage::ZERO, Usage::ZERO, Rail::Slim), &EN));
        assert!(none.iter().all(|t| !t.contains('<')), "{none:?}");
    }

    #[test]
    fn the_empty_card_is_zero_and_every_state_fits_both_rails() {
        let est = Usage::transcribed_est(7_200);
        let big = Usage {
            tx_s: 3_600 * 999,
            ..Usage::tokens(900_000_000, 90_000_000)
        };
        for rail in [Rail::Slim, Rail::Expanded] {
            for (month, total) in [
                (Usage::ZERO, Usage::ZERO),
                (Usage::transcribed(60), est),
                (big, big),
            ] {
                let scene = costs(&view(month, total, rail), &EN);
                assert_valid(&scene);
                let shell = crate::shell::frame(
                    &nota_core::nav::labels(&Screen::Costs, &LabelState::default()),
                    rail,
                    &HeaderRight {
                        context: EN.setting_costs,
                        battery: shell::battery_step(
                            &BatteryReading::new(3900, 82).unwrap_or_else(BatteryReading::none),
                        ),
                        ..HeaderRight::default()
                    },
                    &EN,
                );
                assert_shell_rule(&scene, &shell, rail);
            }
        }
        let zero = texts(&costs(&view(Usage::ZERO, Usage::ZERO, Rail::Slim), &EN));
        assert_eq!(zero.iter().filter(|t| *t == "$0.00").count(), 2);
        assert_eq!(zero.iter().filter(|t| *t == "0.00").count(), 4);
    }

    #[test]
    fn every_line_lies_inside_the_card_and_a_sum_never_runs_into_its_heading() {
        let inner = big_card(shell::content_box(Rail::Slim)).1;
        let mut month = Usage::transcribed_est(3_600 * 99);
        month.add(&Usage::tokens_est(50_000_000, 5_000_000));
        let scene = costs(&view(month, month, Rail::Slim), &EN);
        for item in &scene.items {
            let Item::Text {
                x,
                y,
                w,
                face,
                text,
                ..
            } = item
            else {
                continue;
            };
            if *y < inner.1 || *x < inner.0 {
                continue; // the shell's
            }
            let bottom = y + face.metrics().line_height;
            assert!(bottom <= inner.1 + inner.3, "{text:?} ends at {bottom}");
            assert!(x + w <= inner.0 + inner.2);
        }
    }

    /// A sum up to `~$99999.99` and its heading share a line without touching.
    #[test]
    fn the_largest_sum_shown_leaves_room_for_its_heading() {
        let big = Cost {
            tx_micro: 99_999_000_000,
            org_micro: 990_000,
            tx_estimated: true,
            org_estimated: true,
        };
        let view = CostsView {
            month: big,
            total: big,
            battery: BatteryReading::none(),
            rail: Rail::Slim,
            glyph: Default::default(),
        };
        let inner = big_card(shell::content_box(Rail::Slim)).1;
        let sum = EN.fmt_cost_sum(big.total(), true, false);
        assert_eq!(sum, "~$99999.99");
        let used = crate::font::measure(Face::Title, &sum)
            + crate::font::measure(Face::Label, EN.costs_this_month);
        assert!(used < inner.2, "{used} px of {}", inner.2);
        assert_valid(&costs(&view, &EN));
    }
}
