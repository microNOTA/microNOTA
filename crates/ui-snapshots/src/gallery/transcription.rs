// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The transcription design sheet: the transcription glyph's three drawings, the header's right group
//! with the glyph and its count, the memo list's marks, the memo detail's preview block and the two
//! Settings rows.
//!
//! The header bars are the shell's own (its goldens equal the composed bars of the approved sheet),
//! and so is the preview block (the memo detail draws it).

use nota_core::nav::{self, Label, LabelState, Labels, Rail, Screen};
use nota_core::settings::KeyState;
use nota_core::transcribe::preview::Excerpt;
use nota_core::transcribe::session::{Glyph, GlyphState};
use nota_core::transcribe::state::{MemoState, Reason};
use nota_core::tz::UTC;
use nota_core::view::{
    ListHeader, Mark, MemoDetailView, MemosKind, MemosView, PlayState, Preview, SettingKey,
    SettingState, SettingsLevel, SettingsView, WebUi, WifiState, FIRMWARE_VERSION,
};
use nota_core::{BatteryReading, RecordingId, Theme, Tone};
use nota_ui::font::Face;
use nota_ui::screens::memo_detail::memo_detail;
use nota_ui::screens::memos::memos;
use nota_ui::screens::settings::settings;
use nota_ui::shell::{self, HeaderRight};
use nota_ui::{Align, Icon, Item, Paint, Scene, EN};

use crate::{model, subject, Dates, Fallible, Fixture};

/// The glyph's state as the sheet names it; `None` is *absent*.
#[derive(Clone, Copy)]
enum Tx {
    Waiting(u32),
    Working(u32),
    Attention,
}

impl Tx {
    fn glyph(self) -> Glyph {
        match self {
            Tx::Waiting(count) => Glyph {
                state: GlyphState::Waiting,
                count,
            },
            Tx::Working(count) => Glyph {
                state: GlyphState::Working,
                count,
            },
            Tx::Attention => Glyph {
                state: GlyphState::Attention,
                count: 0,
            },
        }
    }
}

/// One header: what the shell's `HeaderRight` holds, plus the glyph.
struct Bar {
    labels: Labels,
    context: &'static str,
    todo: bool,
    tx: Option<Tx>,
    icon: Option<Icon>,
    battery: Option<u8>,
}

fn labels_of(screen: Screen) -> Labels {
    nav::labels(&screen, &LabelState::default())
}

/// The header bar the shell draws (these goldens are the proof that it matches the
/// approved sheet), moved down to `top`.
fn bar(top: i32, bar: &Bar) -> Vec<Item> {
    let right = HeaderRight {
        context: bar.context,
        icon: bar.icon,
        battery: bar.battery,
        todo: bar.todo,
        glyph: bar.tx.map_or(Glyph::ABSENT, Tx::glyph),
        update: false,
    };
    shell::frame(&bar.labels, Rail::None, &right, &EN)
        .into_iter()
        .map(|item| down(item, top))
        .collect()
}

/// `item` `dy` pixels lower (every item of the scene has a `y`).
fn down(mut item: Item, dy: i32) -> Item {
    match &mut item {
        Item::Text { y, .. }
        | Item::VText { y, .. }
        | Item::Marquee { y, .. }
        | Item::Rect { y, .. }
        | Item::Rule { y, .. }
        | Item::VRule { y, .. }
        | Item::Triangle { y, .. }
        | Item::Pill { y, .. }
        | Item::Glyph { y, .. }
        | Item::Invert { y, .. }
        | Item::Bitmap { y, .. }
        | Item::Modules { y, .. }
        | Item::Raster { y, .. } => *y += dy,
    }
    item
}

fn label(x: i32, y: i32, text: &str) -> Item {
    Item::line(x, y, 196 - x, Align::Left, Face::Label, text, false)
}

/// The three drawings in ink on paper, inverted as the header shows them, and next to the icons
/// they stand beside in the header (web, hotspot) and the ones they could be taken for (calendar,
/// check); then the four states in a Home header.
fn sheet_glyphs() -> Scene {
    let mut scene = Scene::new(Tone::Light);
    scene.push(label(4, 2, "WAITING  WORKING  ATTENTION"));
    let glyphs = [Icon::TxWaiting, Icon::TxWorking, Icon::TxAttention];
    for (i, icon) in glyphs.into_iter().enumerate() {
        let x = 4 + i as i32 * 46;
        scene.push(Item::icon(x, 14, icon, false));
        scene.push(Item::Rect {
            x: x + 14,
            y: 14,
            w: 10,
            h: 10,
            paint: Paint::Ink,
            outline: false,
        });
        scene.push(Item::icon(x + 14, 14, icon, true));
    }
    scene.push(label(4, 30, "NEXT TO WIFI HOTSPOT CAL CHECK"));
    let neighbours = [
        Icon::Wifi,
        Icon::TxWaiting,
        Icon::Hotspot,
        Icon::TxWorking,
        Icon::Calendar,
        Icon::TxAttention,
        Icon::Check,
        Icon::TxWaiting,
    ];
    for (i, icon) in neighbours.into_iter().enumerate() {
        scene.push(Item::icon(4 + i as i32 * 14, 42, icon, false));
    }
    scene.push(label(4, 58, "HOME: ABSENT WAITING WORKING ATTN"));
    let home = labels_of(Screen::Home);
    let states = [
        None,
        Some(Tx::Waiting(3)),
        Some(Tx::Working(3)),
        Some(Tx::Attention),
    ];
    for (i, tx) in states.into_iter().enumerate() {
        scene.extend(bar(
            70 + i as i32 * 22,
            &Bar {
                labels: home,
                context: "",
                todo: false,
                tx,
                icon: Some(Icon::Wifi),
                battery: Some(4),
            },
        ));
    }
    scene.push(label(4, 160, "WITHOUT WEB MODE: WAITING 12"));
    scene.extend(bar(
        172,
        &Bar {
            labels: home,
            context: "",
            todo: false,
            tx: Some(Tx::Waiting(12)),
            icon: None,
            battery: Some(4),
        },
    ));
    scene
}

/// The right group's fits: one-, two-digit and `99+` counts next to the web icon and
/// the battery on the screens with the longest contexts and labels; the `TODO` chip drops before
/// the glyph, the context is shortened first.
fn sheet_fits() -> Scene {
    let mut scene = Scene::new(Tone::Light);
    let memos = labels_of(Screen::Memos);
    let detail = nav::labels(
        &Screen::MemoDetail,
        &LabelState {
            playing: true,
            ..LabelState::default()
        },
    );
    let recording = labels_of(Screen::Recording);
    let tasks = labels_of(Screen::Tasks);
    let bars = [
        (
            memos,
            "48/1027",
            false,
            Some(Tx::Waiting(3)),
            Some(Icon::Wifi),
        ),
        (
            memos,
            "48/1027",
            false,
            Some(Tx::Working(12)),
            Some(Icon::Wifi),
        ),
        (
            memos,
            "1027/1027",
            false,
            Some(Tx::Waiting(250)),
            Some(Icon::Hotspot),
        ),
        (
            memos,
            "1027/1027",
            false,
            Some(Tx::Attention),
            Some(Icon::Wifi),
        ),
        (
            detail,
            "MEMO 048",
            false,
            Some(Tx::Working(99)),
            Some(Icon::Wifi),
        ),
        (
            recording,
            "",
            false,
            Some(Tx::Working(99)),
            Some(Icon::Wifi),
        ),
        (tasks, "2/5", true, Some(Tx::Waiting(3)), None),
        (tasks, "2/5", true, Some(Tx::Waiting(12)), Some(Icon::Wifi)),
        (tasks, "2/5", true, Some(Tx::Waiting(100)), Some(Icon::Wifi)),
    ];
    for (i, (labels, context, todo, tx, icon)) in bars.into_iter().enumerate() {
        scene.extend(bar(
            i as i32 * 22,
            &Bar {
                labels,
                context,
                todo,
                tx,
                icon,
                battery: Some(3),
            },
        ));
    }
    scene
}

fn battery() -> BatteryReading {
    BatteryReading::new(3900, 80).unwrap_or_else(BatteryReading::none)
}

/// The memo list with every mark: *done*, *queued* (hatched), *failed*, *no speech*, *not
/// queued*, the cursor on `cursor`.
fn sheet_marks(cursor: u32) -> Fallible<Scene> {
    let states = [
        MemoState::Done,
        MemoState::Queued,
        MemoState::Failed(Reason::RejectedAudio),
        MemoState::NoSpeech,
        MemoState::NotQueued,
    ];
    let model = model(5, cursor, Dates::Known)?;
    let header = ListHeader {
        battery: battery(),
        web: None,
        glyph: Default::default(),
    };
    let state_of = |id: RecordingId| Mark::of(states[(5 - id.number()) as usize]);
    let view = MemosView::from_model(MemosKind::Normal, &model, header, Rail::Expanded, UTC)
        .marked(state_of);
    let scene = memos(&view, &EN);
    Ok(scene)
}

/// What the preview block shows.
enum Block {
    Transcript(&'static str),
    State(MemoState),
}

/// A transcript of three lines and more: the third ends with an ellipsis.
const LONG: &str = "Okay so for the sprint review on Thursday we need the demo build on the \
    board by noon, Ana takes the slides and I will write up the open questions about the \
    battery numbers.";
/// A transcript that fits one line.
const SHORT: &str = "Buy oat milk and batteries.";

/// The memo detail with the preview under the strip: `lines` of BODY wrapped to
/// the content width, or the state in words. The screen draws it, this sheet shows the
/// real screen.
fn sheet_preview(block: Block) -> Fallible<Scene> {
    let subject = subject(true)?;
    let preview = match block {
        Block::Transcript(text) => Preview::Text(Excerpt::new(text)),
        Block::State(state) => Preview::State(state),
    };
    let view = MemoDetailView {
        title: subject.title(),
        subject,
        length_secs: 185,
        play: PlayState::Stopped,
        elapsed_secs: 0,
        cursor: 0,
        preview,
        battery: battery(),
        web: None,
        rail: Rail::Expanded,
        glyph: Default::default(),
        chord: Some(Label::Text),
    };
    Ok(memo_detail(&view, &EN))
}

/// The two rows of transcription at their places in the settings tree:
/// `TRANSCRIBE` on the top level, `API KEY` on `ADVANCED ›`.
fn sheet_settings(transcribe: bool, key: KeyState, level: SettingsLevel) -> Scene {
    let state = SettingState {
        transcribe,
        key,
        ..SettingState::new(WifiState::Off { saved: 2 }, WebUi::Off)
    };
    let rows = state.rows(level);
    let cursor = rows
        .iter()
        .position(|row| matches!(row.key, SettingKey::Transcribe | SettingKey::ApiKey))
        .unwrap_or_default();
    settings(
        &SettingsView {
            level,
            rows,
            cursor,
            fw: FIRMWARE_VERSION,
            battery: battery(),
            rail: Rail::Expanded,
            glyph: Default::default(),
        },
        &EN,
    )
}

pub fn fixtures() -> Fallible<Vec<Fixture>> {
    let failed = MemoState::Failed(Reason::RejectedAudio);
    let service = MemoState::Failed(Reason::service("unsupported_audio_format"));
    let sheets = vec![
        ("tx_glyphs", sheet_glyphs(), Theme::NORMAL),
        ("tx_glyphs_inverted", sheet_glyphs(), Theme::INVERTED),
        ("tx_fits", sheet_fits(), Theme::NORMAL),
        ("tx_marks", sheet_marks(3)?, Theme::NORMAL),
        ("tx_marks_cursor", sheet_marks(2)?, Theme::NORMAL),
        ("tx_marks_inverted", sheet_marks(3)?, Theme::INVERTED),
        (
            "tx_preview_3",
            sheet_preview(Block::Transcript(LONG))?,
            Theme::NORMAL,
        ),
        (
            "tx_preview_1",
            sheet_preview(Block::Transcript(SHORT))?,
            Theme::NORMAL,
        ),
        (
            "tx_preview_not_transcribed",
            sheet_preview(Block::State(MemoState::NotQueued))?,
            Theme::NORMAL,
        ),
        (
            "tx_preview_waiting",
            sheet_preview(Block::State(MemoState::Queued))?,
            Theme::NORMAL,
        ),
        (
            "tx_preview_transcribing",
            sheet_preview(Block::State(MemoState::Working))?,
            Theme::NORMAL,
        ),
        (
            "tx_preview_no_speech",
            sheet_preview(Block::State(MemoState::NoSpeech))?,
            Theme::NORMAL,
        ),
        (
            "tx_preview_failed",
            sheet_preview(Block::State(failed))?,
            Theme::NORMAL,
        ),
        (
            "tx_preview_failed_service",
            sheet_preview(Block::State(service))?,
            Theme::NORMAL,
        ),
        (
            "tx_settings_transcribe",
            sheet_settings(true, KeyState::Set, SettingsLevel::Top),
            Theme::NORMAL,
        ),
        (
            "tx_settings_api_key",
            sheet_settings(false, KeyState::NoCredit, SettingsLevel::Advanced),
            Theme::NORMAL,
        ),
        (
            "tx_settings_rejected",
            sheet_settings(true, KeyState::Rejected, SettingsLevel::Advanced),
            Theme::NORMAL,
        ),
        (
            "tx_settings_rejected_inverted",
            sheet_settings(true, KeyState::Rejected, SettingsLevel::Advanced),
            Theme::INVERTED,
        ),
    ];
    Ok(sheets
        .into_iter()
        .map(|(name, scene, theme)| Fixture::themed(name, scene, theme))
        .collect())
}
