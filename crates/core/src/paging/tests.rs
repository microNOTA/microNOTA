// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

use std::sync::Arc;

use super::*;
use crate::recording::RecordingId;
use crate::transcribe::preview::{preview, ELLIPSIS};

/// Every character is 6 px wide.
fn fixed(text: &str) -> i32 {
    i32::try_from(text.chars().count()).unwrap_or(i32::MAX) * 6
}

/// A narrow `i` and `.`, a wide `m` and `w`, the umlauts at the middle width.
fn uneven(text: &str) -> i32 {
    text.chars()
        .map(|c| match c {
            'i' | '.' | ' ' | 'l' => 3,
            'm' | 'w' => 10,
            _ => 6,
        })
        .sum()
}

fn id(n: u32) -> RecordingId {
    RecordingId::new(n).unwrap()
}

fn all_lines(
    text: &str,
    starts: &[u32],
    lines: usize,
    width: i32,
    m: impl Fn(&str) -> i32 + Copy,
) -> Vec<String> {
    (0..starts.len())
        .flat_map(|page| page_lines(text, starts, page, lines, width, m))
        .collect()
}

#[test]
fn an_empty_text_a_blank_one_and_no_room_have_no_pages() {
    assert!(pages("", 4, 60, fixed).is_empty());
    assert!(pages(" \n\t ", 4, 60, fixed).is_empty());
    assert!(pages("abc", 0, 60, fixed).is_empty());
    assert!(pages("abc", 4, 5, fixed).is_empty());
    assert!(pages("abc", 4, 0, fixed).is_empty());
    assert!(pages("abc", 4, -10, fixed).is_empty());
}

#[test]
fn a_short_text_is_one_page_that_starts_at_its_first_word() {
    let text = "  hello there";
    assert_eq!(pages(text, 4, 60, fixed), vec![2]);
    assert_eq!(page_text(text, &[2], 0), "hello there");
}

#[test]
fn text_that_fills_its_pages_exactly_has_no_empty_page_after_them() {
    // ten characters a line, two lines a page
    let width = 60;
    let line = "aaaa bbbb ";
    let four_lines = line.repeat(4);
    assert_eq!(pages(&four_lines, 2, width, fixed).len(), 2);
    let three = line.repeat(3);
    assert_eq!(pages(&three, 2, width, fixed).len(), 2);
    let two = line.repeat(2);
    assert_eq!(pages(&two, 2, width, fixed).len(), 1);
    let one = line.to_string();
    assert_eq!(pages(&one, 2, width, fixed).len(), 1);
}

#[test]
fn the_second_page_starts_at_the_first_word_of_its_first_line() {
    // 10 per line: "aaaa bbbb" | "cccc dddd" | "eeee"
    let text = "aaaa bbbb cccc dddd eeee";
    let starts = pages(text, 2, 60, fixed);
    assert_eq!(starts, vec![0, 20]);
    assert_eq!(page_text(text, &starts, 0), "aaaa bbbb cccc dddd ");
    assert_eq!(page_text(text, &starts, 1), "eeee");
    assert_eq!(page_text(text, &starts, 2), "");
    assert_eq!(
        page_lines(text, &starts, 0, 2, 60, fixed),
        ["aaaa bbbb", "cccc dddd"]
    );
    assert_eq!(page_lines(text, &starts, 1, 2, 60, fixed), ["eeee"]);
}

#[test]
fn line_breaks_and_blank_lines_count_as_spaces() {
    let text = "eins\n\nzwei\r\ndrei\tvier";
    let starts = pages(text, 1, 120, fixed);
    assert_eq!(starts, vec![0]);
    assert_eq!(
        page_lines(text, &starts, 0, 1, 120, fixed),
        ["eins zwei drei vier"]
    );
}

#[test]
fn a_word_longer_than_a_line_is_broken_where_the_line_is_full() {
    let text = "ab abcdefghijklmnopqrstuvwxyz cd";
    let starts = pages(text, 2, 60, fixed);
    assert_eq!(
        all_lines(text, &starts, 2, 60, fixed),
        ["ab", "abcdefghij", "klmnopqrst", "uvwxyz cd"]
    );
    assert_eq!(starts.len(), 2);
    assert_eq!(
        page_text(text, &starts, 1),
        "klmnopqrst".to_string() + "uvwxyz cd"
    );
}

#[test]
fn umlauts_are_one_character_and_never_split() {
    let text = "Äpfel über Öl und Müßiggang gäbe äußerst größere Möglichkeiten";
    for width in [30, 36, 42, 60, 90] {
        let starts = pages(text, 2, width, fixed);
        assert!(starts.iter().all(|&s| text.is_char_boundary(s as usize)));
        let lines = all_lines(text, &starts, 2, width, fixed);
        assert!(
            lines.iter().all(|l| fixed(l) <= width),
            "{width}: {lines:?}"
        );
        let joined: String = lines.join(" ");
        assert_eq!(
            joined.split_whitespace().collect::<String>(),
            text.split_whitespace().collect::<String>()
        );
    }
}

#[test]
fn the_pages_hold_the_same_lines_as_one_long_preview() {
    let words = [
        "Morgen",
        "um",
        "neun",
        "Uhr",
        "muss",
        "ich",
        "Milch",
        "und",
        "Äpfel",
        "kaufen",
        "wirklich",
        "unglaublichlangeswortdasnichtpasst",
        "i",
        "mm",
        "ill",
        "ö",
    ];
    let mut text = String::new();
    let mut seed = 7_u32;
    for n in 0..600 {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        text.push_str(words[(seed >> 16) as usize % words.len()]);
        text.push(if n % 17 == 0 { '\n' } else { ' ' });
    }
    for (lines, width) in [(1, 60), (3, 90), (5, 120), (12, 144), (7, 37)] {
        for measure in [fixed as fn(&str) -> i32, uneven] {
            let starts = pages(&text, lines, width, measure);
            let whole = preview(&text, usize::MAX, width, measure);
            assert_eq!(
                all_lines(&text, &starts, lines, width, measure),
                whole,
                "{lines} lines, width {width}"
            );
            assert_eq!(starts.len(), whole.len().div_ceil(lines));
            assert!(starts.windows(2).all(|w| w[0] < w[1]));
        }
    }
}

#[test]
fn a_word_with_no_end_is_not_looked_at_again_for_every_line() {
    let text = "x".repeat(100_000);
    let calls = std::cell::Cell::new(0_usize);
    let starts = pages(&text, 10, 60, |t| {
        calls.set(calls.get() + t.len());
        fixed(t)
    });
    assert_eq!(starts.len(), 1_000);
    // a line is ten characters: the work stays a small multiple of the text, not its square
    assert!(calls.get() < 40 * text.len(), "{}", calls.get());
}

#[test]
fn a_transcript_cut_at_the_limit_ends_with_the_ellipsis_on_its_last_page() {
    let text = format!("{}wort{ELLIPSIS}", "wort ".repeat(20));
    let starts = pages(&text, 3, 60, fixed);
    let last = page_lines(&text, &starts, starts.len() - 1, 3, 60, fixed);
    assert_eq!(last.last().map(String::as_str), Some("wort\u{2026}"));
}

fn read(id: RecordingId, text: &str) -> StoreEvent {
    StoreEvent::Transcript(id, Ok(TranscriptText::new(text)))
}

#[test]
fn the_slot_asks_once_per_memo_and_reads_the_card_once() {
    let mut slot = TranscriptSlot::default();
    assert_eq!(slot.want(id(7)), Some(StoreCmd::Transcript(id(7))));
    assert_eq!(slot.want(id(7)), None);
    assert_eq!(slot.reading(id(7)), Reading::Loading);
    assert!(slot.on_read(&read(id(7), "hallo welt")));
    assert_eq!(slot.want(id(7)), None);
    assert!(matches!(slot.reading(id(7)), Reading::Text(t) if t.as_str() == "hallo welt"));
    assert_eq!(slot.reading(id(8)), Reading::Loading);
}

#[test]
fn a_failed_read_is_kept_and_not_asked_again() {
    let mut slot = TranscriptSlot::default();
    slot.want(id(7));
    let failed = StoreEvent::Transcript(id(7), Err(TranscriptError::Card));
    assert!(slot.on_read(&failed));
    assert_eq!(slot.reading(id(7)), Reading::Failed(TranscriptError::Card));
    assert_eq!(slot.want(id(7)), None);
    let (text, starts) = slot.starts(3, 60, fixed);
    assert!(text.is_empty() && starts.is_empty());
}

#[test]
fn the_text_is_dropped_when_the_memo_screen_closes() {
    let shared = TranscriptText::new("hallo welt");
    let weak = Arc::downgrade(&shared.0);
    let mut slot = TranscriptSlot::default();
    slot.want(id(7));
    assert!(slot.on_read(&StoreEvent::Transcript(id(7), Ok(shared))));
    assert!(weak.upgrade().is_some(), "the slot holds the text");
    slot.release();
    assert!(weak.upgrade().is_none(), "nothing holds the text any more");
    assert_eq!(slot.id(), None);
    assert_eq!(slot.reading(id(7)), Reading::Loading);
}

#[test]
fn another_memo_drops_the_text_of_the_first() {
    let first = TranscriptText::new("eins");
    let weak = Arc::downgrade(&first.0);
    let mut slot = TranscriptSlot::default();
    slot.want(id(1));
    slot.on_read(&StoreEvent::Transcript(id(1), Ok(first)));
    assert_eq!(slot.want(id(2)), Some(StoreCmd::Transcript(id(2))));
    assert!(weak.upgrade().is_none());
}

#[test]
fn an_answer_that_comes_late_or_twice_is_ignored() {
    let mut slot = TranscriptSlot::default();
    // nothing asked
    assert!(!slot.on_read(&read(id(1), "x")));
    slot.want(id(1));
    slot.want(id(2));
    // the answer of the memo left behind
    let late = TranscriptText::new("eins");
    let weak = Arc::downgrade(&late.0);
    assert!(!slot.on_read(&StoreEvent::Transcript(id(1), Ok(late))));
    assert!(weak.upgrade().is_none(), "a dropped answer frees its text");
    assert!(slot.on_read(&read(id(2), "zwei")));
    // a second answer for the same memo does not replace the first
    assert!(!slot.on_read(&read(id(2), "drei")));
    assert!(matches!(slot.reading(id(2)), Reading::Text(t) if t.as_str() == "zwei"));
    // a released slot takes nothing
    slot.release();
    assert!(!slot.on_read(&read(id(2), "zwei")));
    assert!(!slot.on_read(&StoreEvent::NoCard));
}

#[test]
fn the_page_table_is_made_once_per_size() {
    let mut slot = TranscriptSlot::default();
    slot.want(id(7));
    let text = "aaaa bbbb cccc dddd eeee";
    slot.on_read(&read(id(7), text));
    let calls = std::cell::Cell::new(0_usize);
    let counting = |t: &str| {
        calls.set(calls.get() + 1);
        fixed(t)
    };
    assert_eq!(slot.starts(2, 60, counting).1, [0, 20]);
    let after_first = calls.get();
    assert!(after_first > 0);
    assert_eq!(slot.starts(2, 60, counting).1, [0, 20]);
    assert_eq!(calls.get(), after_first, "the same size reuses the table");
    assert_eq!(slot.starts(1, 60, counting).1, [0, 10, 20]);
    assert!(calls.get() > after_first);
}

#[test]
fn the_debug_of_text_and_slot_print_no_transcript() {
    let mut slot = TranscriptSlot::default();
    slot.want(id(7));
    slot.on_read(&read(id(7), "geheimer text"));
    let shown = format!("{slot:?} {:?}", read(id(7), "geheimer text"));
    assert!(!shown.contains("geheim"), "{shown}");
    assert!(
        shown.contains("13 bytes") || shown.contains("13 B"),
        "{shown}"
    );
}

#[test]
fn a_measure_that_finds_everything_narrow_still_ends_every_line_at_the_scan_limit() {
    // width 60 allows 61 characters to be looked at; the rest of a long word is a line of its own
    let text = "x".repeat(100);
    assert_eq!(pages(&text, 1, 60, |_| 0), vec![0, 61]);
}

fn bullets(n: usize) -> Vec<SummaryBlock> {
    (0..n)
        .map(|i| SummaryBlock::Bullet(format!("b{i}")))
        .collect()
}

fn summary_of(page: &CardBody) -> (&[SummaryBlock], usize) {
    match page {
        CardBody::Blocks { blocks, skip } => (blocks, *skip),
        other => panic!("not a summary page: {other:?}"),
    }
}

/// A page that begins at a block takes it whole.
#[test]
fn a_summary_page_that_starts_on_a_block_takes_the_blocks_up_to_the_next_start() {
    let blocks = bullets(5);
    let starts = [PageStart::FIRST, PageStart::at(2), PageStart::at(4)];
    let pages: Vec<_> = (0..3).map(|p| summary_page(&blocks, &starts, p)).collect();
    let sizes: Vec<_> = pages
        .iter()
        .map(summary_of)
        .map(|(b, skip)| (b.len(), skip))
        .collect();
    assert_eq!(sizes, [(2, 0), (2, 0), (1, 0)]);
}

/// A bullet that goes on over the next page is on both, the second without its
/// first `line` lines.
#[test]
fn a_bullet_split_over_two_pages_is_on_both_and_the_second_skips_what_the_first_showed() {
    let blocks = bullets(4);
    let starts = [
        PageStart::FIRST,
        PageStart { block: 2, line: 3 },
        PageStart::at(3),
    ];
    let pages: Vec<_> = (0..3).map(|p| summary_page(&blocks, &starts, p)).collect();
    assert_eq!(
        summary_of(&pages[0]),
        (&blocks[0..3], 0),
        "the split bullet starts here"
    );
    assert_eq!(
        summary_of(&pages[1]),
        (&blocks[2..3], 3),
        "and goes on here"
    );
    assert_eq!(summary_of(&pages[2]), (&blocks[3..4], 0));
}

#[test]
fn page_starts_order_by_block_then_line() {
    assert!(PageStart::at(1) < PageStart { block: 1, line: 2 });
    assert!(PageStart { block: 1, line: 9 } < PageStart::at(2));
}
