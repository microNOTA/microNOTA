// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The memo screen's transcript and summary cards: the big card of `screens::card` with the view's name and `n/m` on its
//! top line, the transcript in ROW (12 lines on the expanded rail) or the summary in BODY with the
//! bullets, then `TAGS` and `PEOPLE` over up to two BODY lines, filled by height; a memo with
//! nothing to show says its state in words. B short is the next page and A short the previous,
//! labelled `DOWN` and `UP` only where they act (`nav::labels`); A long BACK.
//!
//! [`pager`] is what the `App` asks of the drawer to cut the transcript and the summary into pages
//! (`nota_core::paging::Pager`): the same geometry as the drawing, so a page count and a page
//! never disagree.

use nota_core::format::fmt_number;
use nota_core::nav::{self, LabelState, Rail, Screen};
use nota_core::paging::{PageStart, Pager, TextBox};
use nota_core::refresh::Tone;
use nota_core::view::{CardBody, CardKind, MemoCardView, SummaryBlock};

use super::card::{big_card, top_line};
use crate::font::{self, Face};
use crate::scene::{Align, Item, Paint, Scene};
use crate::shell::{self, HeaderRight};
use crate::strings::Strings;

/// The transcript's face (chosen over BODY: 12 lines a page).
const TEXT_FACE: Face = Face::Row;
/// The card's top line (the view's name and `n/m`) to the first line of text.
const TEXT_DY: i32 = 14;
/// A summary bullet: the square and the indent of its text (the workbench's).
const SQUARE: i32 = 4;
const SQUARE_DY: i32 = 6;
const INDENT: i32 = 8;
/// Space above a LABEL heading of the summary (tags, people).
const BLOCK_GAP: i32 = 4;
/// Lines a tags or people block may take (a bullet takes as many as it needs).
const NAMES_LINES: usize = 2;
/// Lines of a state word.
const STATE_LINES: usize = 3;

pub fn memo_card(view: &MemoCardView, strings: &Strings) -> Scene {
    let mut scene = Scene::new(Tone::Light);
    let state = LabelState {
        chord: Some(view.chord),
        card: Some((view.page, view.pages)),
        ..LabelState::default()
    };
    let labels = nav::labels(&Screen::MemoDetail, &state);
    let number = fmt_number(view.number);
    let right = HeaderRight {
        context: &number,
        icon: view.chrome.web.map(shell::web_icon),
        battery: shell::battery_step(&view.chrome.battery),
        todo: false,
        glyph: view.chrome.glyph,
        update: false,
    };
    let rail = view.chrome.rail;
    scene.extend(shell::frame(&labels, rail, &right, strings));
    let (card, inner) = big_card(shell::content_box(rail));
    scene.extend(card);
    let name = match view.kind {
        CardKind::Transcript => strings.card_transcript,
        CardKind::Summary => strings.card_summary,
    };
    let page = Some((view.page as u32 + 1, view.pages as u32));
    scene.extend(top_line(inner, name, page));
    let at = (inner.0, inner.1 + TEXT_DY, inner.2);
    match &view.body {
        CardBody::State(word) => {
            let lines = strings.status_lines(*word, at.2, STATE_LINES);
            lines_at(&mut scene, at, Face::Body, &lines);
        }
        CardBody::Lines(lines) => lines_at(&mut scene, at, TEXT_FACE, lines),
        CardBody::Blocks { blocks, skip } => {
            let room = inner.3 - TEXT_DY;
            blocks_at(&mut scene, at, room, (blocks, *skip), strings);
        }
    }
    scene
}

/// The drawer's metrics of the card for the `App`'s page tables.
pub fn pager() -> Pager {
    Pager {
        text,
        measure: |text| font::measure(TEXT_FACE, text),
        blocks: breaks,
        bench: super::workbench::fit,
    }
}

/// The inner box of the card on `rail`.
fn inner(rail: Rail) -> (i32, i32, i32, i32) {
    big_card(shell::content_box(rail)).1
}

fn text(rail: Rail) -> TextBox {
    let (_, _, width, height) = inner(rail);
    let line = TEXT_FACE.metrics().line_height;
    TextBox {
        lines: usize::try_from(((height - TEXT_DY) / line).max(1)).unwrap_or(1),
        width,
    }
}

fn lines_at(scene: &mut Scene, (x, y, w): (i32, i32, i32), face: Face, lines: &[String]) {
    let pitch = face.metrics().line_height;
    for (i, line) in lines.iter().enumerate() {
        scene.push(Item::line(
            x,
            y + i as i32 * pitch,
            w,
            Align::Left,
            face,
            line,
            false,
        ));
    }
}

/// A block of the summary as it is laid out: its lines, and the heading of the names blocks.
struct Laid<'a> {
    heading: Option<&'a str>,
    lines: Vec<String>,
}

fn lay<'a>(block: &'a SummaryBlock, width: i32, strings: &'a Strings) -> Laid<'a> {
    match block {
        SummaryBlock::Bullet(text) => Laid {
            heading: None,
            lines: font::wrap(Face::Body, text, width - INDENT, usize::MAX),
        },
        SummaryBlock::Tags(text) => Laid {
            heading: Some(strings.card_tags),
            lines: font::wrap(Face::Body, text, width, NAMES_LINES),
        },
        SummaryBlock::People(text) => Laid {
            heading: Some(strings.card_people),
            lines: font::wrap(Face::Body, text, width, NAMES_LINES),
        },
    }
}

/// What a page fills by height: a bullet's wrapped line (a bullet is as many units as it has
/// lines, so a long one goes on over the next page), or a names block whole.
struct Unit {
    block: usize,
    line: usize,
    height: i32,
}

/// The units of `blocks` in order, from `skip` lines into the first block.
fn units(blocks: &[SummaryBlock], width: i32, strings: &Strings, skip: usize) -> Vec<Unit> {
    let body = Face::Body.metrics().line_height;
    let mut out = Vec::new();
    for (block, item) in blocks.iter().enumerate() {
        let laid = lay(item, width, strings);
        if laid.heading.is_some() {
            let height =
                BLOCK_GAP + Face::Label.metrics().line_height + body * laid.lines.len() as i32;
            out.push(Unit {
                block,
                line: 0,
                height,
            });
        } else {
            let from = if block == 0 { skip } else { 0 };
            out.extend((from..laid.lines.len()).map(|line| Unit {
                block,
                line,
                height: body,
            }));
        }
    }
    out
}

/// Where each page starts: units fill a page by height, and the one that does not fit starts the
/// next (every unit is a line or a short names block, so a page never holds less than one).
fn breaks(rail: Rail, blocks: &[SummaryBlock]) -> Vec<PageStart> {
    let (_, _, width, height) = inner(rail);
    let room = height - TEXT_DY;
    let mut starts = vec![PageStart::FIRST];
    let mut used = 0;
    for unit in units(blocks, width, &crate::strings::EN, 0) {
        if used + unit.height > room && used > 0 {
            starts.push(PageStart {
                block: unit.block,
                line: unit.line,
            });
            used = 0;
        }
        used += unit.height;
    }
    starts
}

/// The page's units, as many as `room` holds: the rule of [`breaks`], so the last block of a page
/// that goes on is cut where the pager cut it.
fn blocks_at(
    scene: &mut Scene,
    (x, top, w): (i32, i32, i32),
    room: i32,
    (blocks, skip): (&[SummaryBlock], usize),
    strings: &Strings,
) {
    let laid: Vec<Laid> = blocks.iter().map(|b| lay(b, w, strings)).collect();
    let mut y = top;
    for unit in units(blocks, w, strings, skip) {
        if y - top + unit.height > room && y > top {
            break;
        }
        let block = &laid[unit.block];
        match block.heading {
            None => {
                if unit.line == 0 {
                    scene.push(Item::Rect {
                        x,
                        y: y + SQUARE_DY,
                        w: SQUARE,
                        h: SQUARE,
                        paint: Paint::Ink,
                        outline: false,
                    });
                }
                let line = &block.lines[unit.line..=unit.line];
                lines_at(scene, (x + INDENT, y, w - INDENT), Face::Body, line);
            }
            Some(heading) => {
                let label_y = y + BLOCK_GAP;
                scene.push(Item::line(
                    x,
                    label_y,
                    w,
                    Align::Left,
                    Face::Label,
                    heading,
                    false,
                ));
                let line_y = label_y + Face::Label.metrics().line_height;
                lines_at(scene, (x, line_y, w), Face::Body, &block.lines);
            }
        }
        y += unit.height;
    }
}

#[cfg(test)]
mod tests {
    use nota_core::format::StatusWord;
    use nota_core::nav::Label;
    use nota_core::paging::{pages, summary_page};
    use nota_core::transcribe::session::Glyph;
    use nota_core::view::Chrome;
    use nota_core::BatteryReading;

    use super::*;
    use crate::strings::EN;
    use crate::test_support::assert_valid;

    fn chrome(rail: Rail) -> Chrome {
        Chrome {
            battery: BatteryReading::new(3900, 80).expect("reading"),
            web: None,
            rail,
            glyph: Glyph::ABSENT,
        }
    }

    fn card(kind: CardKind, body: CardBody, page: usize, pages: usize, rail: Rail) -> MemoCardView {
        MemoCardView {
            kind,
            body,
            page,
            pages,
            number: 48,
            chord: Label::Gist,
            chrome: chrome(rail),
        }
    }

    fn texts(scene: &Scene) -> Vec<String> {
        scene
            .texts()
            .filter_map(|item| match item {
                Item::Text { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    /// The page `page` of `blocks` as drawn.
    fn page_scene(blocks: &[SummaryBlock], starts: &[PageStart], page: usize, rail: Rail) -> Scene {
        memo_card(
            &card(
                CardKind::Summary,
                summary_page(blocks, starts, page),
                page,
                starts.len(),
                rail,
            ),
            &EN,
        )
    }

    /// The BODY lines of a scene, top to bottom, with the bottom of the lowest.
    fn body_lines(scene: &Scene) -> (Vec<String>, i32) {
        let mut found: Vec<(i32, String)> = scene
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Text {
                    y,
                    text,
                    face: Face::Body,
                    ..
                } => Some((*y, text.clone())),
                _ => None,
            })
            .collect();
        found.sort();
        let bottom = found
            .last()
            .map_or(0, |(y, _)| y + Face::Body.metrics().line_height);
        (found.into_iter().map(|(_, text)| text).collect(), bottom)
    }

    /// The transcript is in ROW, 12 lines a page (not 13), wider and as many on the slim rail; the text stays inside the frame.
    #[test]
    fn the_transcript_holds_twelve_lines_of_row_and_stays_inside_its_frame() {
        let pager = pager();
        let expanded = (pager.text)(Rail::Expanded);
        assert_eq!(expanded.lines, 12);
        let slim = (pager.text)(Rail::Slim);
        assert!(slim.width > expanded.width);
        assert_eq!(slim.lines, expanded.lines);
        let long = "word ".repeat(2_000);
        for rail in [Rail::Expanded, Rail::Slim] {
            let room = (pager.text)(rail);
            let starts = pages(&long, room.lines, room.width, pager.measure);
            let lines = nota_core::paging::page_lines(
                &long,
                &starts,
                0,
                room.lines,
                room.width,
                pager.measure,
            );
            let scene = memo_card(
                &card(
                    CardKind::Transcript,
                    CardBody::Lines(lines),
                    0,
                    starts.len(),
                    rail,
                ),
                &EN,
            );
            assert_valid(&scene);
            let (x, _, w, _) = inner(rail);
            for item in &scene.items {
                if let Item::Text {
                    x: tx,
                    w: tw,
                    face: Face::Row,
                    ..
                } = item
                {
                    assert!(*tx >= x && tx + tw <= x + w, "{rail:?}: {tx} {tw}");
                }
            }
        }
    }

    #[test]
    fn the_top_line_names_the_view_and_shows_n_of_m_only_for_several_pages() {
        let several = memo_card(
            &card(
                CardKind::Transcript,
                CardBody::Lines(vec!["a".into()]),
                1,
                5,
                Rail::Expanded,
            ),
            &EN,
        );
        let words = texts(&several);
        assert!(words.contains(&"TRANSCRIPT".to_string()), "{words:?}");
        assert!(words.contains(&"2/5".to_string()), "{words:?}");
        assert!(
            words.contains(&"048".to_string()),
            "the memo number in the header"
        );
        let one = memo_card(
            &card(
                CardKind::Summary,
                CardBody::State(StatusWord::NotOrganised),
                0,
                1,
                Rail::Slim,
            ),
            &EN,
        );
        let words = texts(&one);
        assert!(words.contains(&"SUMMARY".to_string()), "{words:?}");
        assert!(!words.iter().any(|w| w.contains('/')), "{words:?}");
        assert!(words.contains(&"Not organised".to_string()), "{words:?}");
    }

    /// The rail says `UP` and `DOWN` where they act and the chord's word on every page.
    #[test]
    fn the_rail_labels_follow_the_page() {
        let rail_words = |page, pages| {
            let scene = memo_card(
                &card(
                    CardKind::Transcript,
                    CardBody::Lines(vec![]),
                    page,
                    pages,
                    Rail::Expanded,
                ),
                &EN,
            );
            texts(&scene)
        };
        let first = rail_words(0, 3);
        assert!(first.contains(&"DOWN".to_string()) && !first.contains(&"UP".to_string()));
        assert!(first.contains(&"GIST".to_string()) && first.contains(&"BACK".to_string()));
        let last = rail_words(2, 3);
        assert!(last.contains(&"UP".to_string()) && !last.contains(&"DOWN".to_string()));
    }

    fn sample(n: usize) -> Vec<SummaryBlock> {
        let mut blocks: Vec<SummaryBlock> = (0..n)
            .map(|i| SummaryBlock::Bullet(format!("A bullet about thing number {i} that wraps")))
            .collect();
        blocks.push(SummaryBlock::Tags("sprint, dentist".into()));
        blocks.push(SummaryBlock::People("Ana, Ben".into()));
        blocks
    }

    /// The summary's pages are filled by height: no page is taller than the card, every wrapped
    /// line of every block is on exactly one page and in order, and a bullet taller than the rest
    /// of a page goes on at the top of the next without its square.
    #[test]
    fn the_summary_fills_pages_by_height_and_loses_no_line() {
        for rail in [Rail::Expanded, Rail::Slim] {
            let blocks = sample(9);
            let starts = breaks(rail, &blocks);
            assert_eq!(starts[0], PageStart::FIRST);
            assert!(starts.windows(2).all(|w| w[0] < w[1]), "{starts:?}");
            assert!(
                starts.len() > 1,
                "nine bullets need several pages on {rail:?}"
            );
            let (_, top, width, height) = inner(rail);
            let mut shown = Vec::new();
            for page in 0..starts.len() {
                let (lines, bottom) = body_lines(&page_scene(&blocks, &starts, page, rail));
                assert!(bottom <= top + height, "page {page} on {rail:?}: {bottom}");
                shown.extend(lines);
            }
            let want: Vec<String> = blocks
                .iter()
                .flat_map(|b| lay(b, width, &EN).lines)
                .collect();
            assert_eq!(shown, want, "{rail:?}");
        }
        assert_eq!(
            breaks(Rail::Expanded, &sample(0)),
            [PageStart::FIRST],
            "tags and people fit one page"
        );
    }

    /// A bullet that does not fit the rest of a page is begun there and goes on at
    /// the top of the next page, and only its first line has the square.
    #[test]
    fn a_bullet_taller_than_the_rest_of_a_page_goes_on_over_the_next() {
        let rail = Rail::Slim;
        let words = |tag: &str| {
            (0..30)
                .map(|n| format!("{tag}{n}"))
                .collect::<Vec<_>>()
                .join(" ")
        };
        let blocks = vec![
            SummaryBlock::Bullet(words("a")),
            SummaryBlock::Bullet(words("b")),
        ];
        let starts = breaks(rail, &blocks);
        let split = starts[1];
        assert_eq!(split.block, 1, "the second bullet is the one that is split");
        assert!(split.line > 0, "{starts:?}");
        let left = inner(rail).0;
        let squares = |page| {
            page_scene(&blocks, &starts, page, rail)
                .items
                .iter()
                .filter(|i| matches!(i, Item::Rect { x, w: SQUARE, .. } if *x == left))
                .count()
        };
        assert_eq!(squares(0), 2, "both bullets begin on the first page");
        assert_eq!(squares(1), 0, "the second page only goes on");
        let (second, _) = body_lines(&page_scene(&blocks, &starts, 1, rail));
        let (_, _, width, _) = inner(rail);
        let all = lay(&blocks[1], width, &EN).lines;
        assert_eq!(second[..all.len() - split.line], all[split.line..]);
    }

    /// Three bullets of many lines each (the view's half of a bug fix): every word is on some page,
    /// none is cut with an ellipsis, and the bullets read in order across the pages.
    #[test]
    fn long_bullets_are_wrapped_in_full_over_the_pages() {
        let long = |tag: &str| {
            (0..40)
                .map(|n| format!("{tag}{n}"))
                .collect::<Vec<_>>()
                .join(" ")
        };
        let bullets = [long("a"), long("b"), long("c")];
        for rail in [Rail::Expanded, Rail::Slim] {
            let blocks: Vec<SummaryBlock> = bullets
                .iter()
                .map(|b| SummaryBlock::Bullet(b.clone()))
                .collect();
            let starts = breaks(rail, &blocks);
            assert!(starts.len() > 1, "{rail:?}: three long bullets need pages");
            let mut shown: Vec<String> = Vec::new();
            for page in 0..starts.len() {
                let scene = page_scene(&blocks, &starts, page, rail);
                assert_valid(&scene);
                shown.extend(texts(&scene));
            }
            assert!(
                !shown.iter().any(|t| t.ends_with('\u{2026}')),
                "{rail:?}: a bullet was cut: {shown:?}"
            );
            let words: Vec<&str> = shown.iter().flat_map(|t| t.split(' ')).collect();
            for tag in ["a", "b", "c"] {
                for n in 0..40 {
                    let word = format!("{tag}{n}");
                    assert!(words.contains(&word.as_str()), "{rail:?}: {word} is lost");
                }
            }
        }
    }

    #[test]
    fn a_summary_page_draws_a_square_a_bullet_and_the_headings() {
        let scene = memo_card(
            &card(
                CardKind::Summary,
                CardBody::Blocks {
                    blocks: sample(1),
                    skip: 0,
                },
                0,
                1,
                Rail::Slim,
            ),
            &EN,
        );
        assert_valid(&scene);
        let words = texts(&scene);
        for heading in ["TAGS", "PEOPLE"] {
            assert!(words.contains(&heading.to_string()), "{words:?}");
        }
        let squares = scene
            .items
            .iter()
            .filter(|i| {
                matches!(
                    i,
                    Item::Rect {
                        w: SQUARE,
                        h: SQUARE,
                        paint: Paint::Ink,
                        ..
                    }
                )
            })
            .count();
        assert_eq!(squares, 1);
    }

    #[test]
    fn the_same_card_always_gives_the_same_scene() {
        let one = card(
            CardKind::Transcript,
            CardBody::Lines(vec!["x".into()]),
            0,
            2,
            Rail::Expanded,
        );
        assert_eq!(memo_card(&one, &EN), memo_card(&one, &EN));
    }
}
