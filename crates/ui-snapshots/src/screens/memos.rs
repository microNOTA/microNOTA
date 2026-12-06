// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The memo list: first, middle, last and one memo, the second page of 1 000, empty,
//! no card, the widest row, the longest title, a processing memo, hour-long lengths, unknown
//! dates, metadata loading, each web icon, inverted and the slim rail.

use nota_core::nav::Rail;
use nota_core::params::P_TITLE_MAX;
use nota_core::tz::UTC;
use nota_core::view::{ListHeader, Mark, MemosKind, MemosView};
use nota_core::web::WebIcon;
use nota_core::{BatteryReading, ListModel, Meta, RecordingId, Select, Theme};
use nota_ui::screens::memos::memos;
use nota_ui::EN;

use nota_core::transcribe::session::GlyphState;

use super::{battery, tx};
use crate::{at, file_size, id, model, need, Dates, Fallible, Fixture};

fn header(web: Option<WebIcon>) -> ListHeader {
    ListHeader {
        battery: battery(80),
        web,
        glyph: Default::default(),
    }
}

pub(super) fn list(model: &ListModel, web: Option<WebIcon>, rail: Rail) -> MemosView {
    MemosView::from_model(MemosKind::Normal, model, header(web), rail, UTC)
}

fn no_rows(kind: MemosKind) -> MemosView {
    MemosView::from_model(kind, &ListModel::new(), header(None), Rail::Slim, UTC)
}

/// The five highest numbers, every length the longest shown, dated: the widest LABEL line.
fn widest() -> Fallible<ListModel> {
    let mut m = ListModel::new();
    m.load(
        (RecordingId::MAX - 4..=RecordingId::MAX).filter_map(RecordingId::new),
        Select::First,
    );
    for n in RecordingId::MAX - 4..=RecordingId::MAX {
        let meta = Meta::new(id(n)?, file_size(359_999), Some(at(30, 23, 59)?));
        m.insert_meta(need(meta, "meta")?);
    }
    Ok(m)
}

/// Twelve memos, each `secs` long, the seventh newest on the cursor.
fn lengths(secs: u64) -> Fallible<ListModel> {
    let mut m = ListModel::new();
    m.load((1..=12).filter_map(RecordingId::new), Select::Id(id(7)?));
    for n in 1..=12 {
        let meta = Meta::new(id(n)?, file_size(secs), Some(at(n as u8, 14, 32)?));
        m.insert_meta(need(meta, "meta")?);
    }
    Ok(m)
}

pub fn fixtures() -> Fallible<Vec<Fixture>> {
    let known = |total, selected| model(total, selected, Dates::Known);
    let twelve = known(12, 9)?;
    let mut titled = list(&known(12, 12)?, None, Rail::Expanded);
    let longest: String = "Sprint review notes abcd"
        .chars()
        .take(P_TITLE_MAX)
        .collect();
    titled.rows[0].title = longest;
    titled.rows[1].title = "Call with Ana about the".to_string();
    titled.rows[2].title = "Groceries".to_string();
    let mut generated = list(&twelve, None, Rail::Expanded);
    for (row, (title, mark)) in generated.rows.iter_mut().zip([
        ("Sprint review prep, dentist", Mark::None),
        ("Groceries and oat milk", Mark::Pending),
        ("Sprint review, slides, dentist and train", Mark::Failed),
        ("Call with Ana", Mark::NoSpeech),
    ]) {
        row.title = title.to_string();
        row.mark = mark;
    }
    let mut processing = list(&twelve, None, Rail::Expanded);
    processing.rows[0].processing = true;
    processing.rows[2].processing = true;
    let mut counted = list(&twelve, Some(WebIcon::Web), Rail::Expanded);
    counted.header.glyph = tx(GlyphState::Waiting, 250);
    let mut attention = list(&twelve, None, Rail::Slim);
    attention.header.glyph = tx(GlyphState::Attention, 0);
    let views: Vec<(&str, MemosView, Theme)> = vec![
        ("memos_tx_99plus", counted, Theme::NORMAL),
        ("memos_tx_attention_slim", attention, Theme::NORMAL),
        (
            "memos_first",
            list(&known(12, 12)?, None, Rail::Expanded),
            Theme::NORMAL,
        ),
        (
            "memos_middle",
            list(&known(12, 6)?, None, Rail::Expanded),
            Theme::NORMAL,
        ),
        (
            "memos_last",
            list(&known(12, 1)?, None, Rail::Expanded),
            Theme::NORMAL,
        ),
        (
            "memos_one",
            list(&known(1, 1)?, None, Rail::Expanded),
            Theme::NORMAL,
        ),
        (
            "memos_1000_first",
            list(&known(1000, 1000)?, None, Rail::Expanded),
            Theme::NORMAL,
        ),
        (
            "memos_1000_second_page",
            list(&known(1000, 994)?, None, Rail::Expanded),
            Theme::NORMAL,
        ),
        ("memos_empty", no_rows(MemosKind::Empty), Theme::NORMAL),
        ("memos_no_card", no_rows(MemosKind::NoCard), Theme::NORMAL),
        (
            "memos_widest_row",
            list(&widest()?, None, Rail::Expanded),
            Theme::NORMAL,
        ),
        ("memos_longest_title", titled, Theme::NORMAL),
        ("memos_generated_titles", generated, Theme::NORMAL),
        ("memos_processing", processing, Theme::NORMAL),
        (
            "memos_hour_long",
            list(&lengths(3725)?, None, Rail::Expanded),
            Theme::NORMAL,
        ),
        (
            "memos_unknown_date",
            list(&model(9, 5, Dates::Unknown)?, None, Rail::Expanded),
            Theme::NORMAL,
        ),
        (
            "memos_metadata_loading",
            list(&model(9, 5, Dates::Loading)?, None, Rail::Expanded),
            Theme::NORMAL,
        ),
        (
            "memos_twelve",
            list(&twelve, None, Rail::Expanded),
            Theme::NORMAL,
        ),
        (
            "memos_twelve_inverted",
            list(&twelve, None, Rail::Expanded),
            Theme::INVERTED,
        ),
        (
            "memos_web",
            list(&twelve, Some(WebIcon::Web), Rail::Expanded),
            Theme::NORMAL,
        ),
        (
            "memos_hotspot",
            list(&twelve, Some(WebIcon::Hotspot), Rail::Expanded),
            Theme::NORMAL,
        ),
        (
            "memos_battery_none",
            MemosView {
                header: ListHeader {
                    battery: BatteryReading::none(),
                    ..header(None)
                },
                ..list(&twelve, None, Rail::Expanded)
            },
            Theme::NORMAL,
        ),
        ("memos_slim", list(&twelve, None, Rail::Slim), Theme::NORMAL),
    ];
    Ok(views
        .into_iter()
        .map(|(name, view, theme)| Fixture::themed(name, memos(&view, &EN), theme))
        .collect())
}
