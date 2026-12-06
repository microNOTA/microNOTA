// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The dialog: the shell of the screen it was
//! opened from with the dialog's own labels (`YES`, `NO`), the content box covered by the dot
//! backdrop, and the box (fitted to the content box, so it never covers the rail) with the LABEL title, the TITLE question, the memo it is about and the
//! two drawn buttons, `▲ YES` filled (A) and `■ NO` outline (B). The header keeps the battery and
//! the web icon of the screen below and names the memo. A question too long for one TITLE line
//! runs over two; the memo line and the buttons move down by
//! one line pitch, and the box grows by the same pitch so the pills keep the one-line margin.

use nota_core::boot::ResetScope;
use nota_core::cardcrypt::CardFormat;
use nota_core::format::{fmt_duration, fmt_items_question, fmt_number};
use nota_core::nav::{self, DialogKind, LabelState, Place, Rail, Screen};
use nota_core::refresh::Tone;
use nota_core::view::{CardDialogView, DialogView, InstallDialogView, ResetDialogView, ViewModel};
use nota_core::web::WebIcon;
use nota_core::BatteryReading;

use crate::components;
use crate::font::{self, Face};
use crate::scene::{Align, GestureGlyph, Item, Scene};
use crate::shell::{self, HeaderRight};
use crate::strings::Strings;

/// The lines below the top of `components::dialog_inner`.
const QUESTION_DY: i32 = 14;
const MEMO_DY: i32 = 38;
const BUTTONS_DY: i32 = 60;
/// What a second TITLE line pushes the memo line and the buttons down.
const QUESTION_PITCH: i32 = 19;
/// The NO button's group starts this far right of the YES group.
const NO_DX: i32 = 60;
/// Between a glyph slot and its pill.
const GLYPH_GAP: i32 = 4;

/// What a dialog keeps of the screen below it: the rail width, the battery and the web icon.
/// A screen without a rail (none opens a dialog) gets the expanded one, which shows `NO`.
fn chrome_of(under: &ViewModel) -> (Rail, BatteryReading, Option<WebIcon>) {
    match under {
        ViewModel::Home(view) => (view.rail, view.battery, view.web),
        ViewModel::Memos(view) => (view.rail, view.header.battery, view.header.web),
        ViewModel::MemoDetail(view) => (view.rail, view.battery, view.web),
        ViewModel::Workbench(view) => (view.chrome.rail, view.chrome.battery, view.chrome.web),
        ViewModel::Question(view) => (view.chrome.rail, view.chrome.battery, view.chrome.web),
        ViewModel::Dialog(view) => chrome_of(&view.under),
        ViewModel::ResetDialog(view) => chrome_of(&view.under),
        ViewModel::InstallDialog(view) => chrome_of(&view.under),
        ViewModel::CardDialog(view) => chrome_of(&view.under),
        ViewModel::Update(view) => (view.rail, view.battery, None),
        ViewModel::CardNotReadable(view) => (Rail::Expanded, view.battery, None),
        ViewModel::Toast { under, .. } => chrome_of(under),
        _ => (Rail::Expanded, BatteryReading::none(), None),
    }
}

/// The LABEL title and the TITLE question of a dialog, in at most two lines of `width`.
fn texts(kind: DialogKind, width: i32, strings: &Strings) -> (&'static str, Vec<String>) {
    let wrapped = |question: &str| font::wrap(Face::Title, question, width, 2);
    match kind {
        DialogKind::Delete => (
            strings.dialog_delete,
            vec![strings.dialog_delete_question.to_owned()],
        ),
        DialogKind::DeleteItems { tasks, events } => (
            strings.dialog_delete,
            wrapped(&fmt_items_question(
                strings.dialog_also_delete,
                tasks,
                events,
            )),
        ),
        DialogKind::DropQuestion => (strings.word_question, wrapped(strings.dialog_drop_question)),
        DialogKind::Reset => (strings.dialog_reset, wrapped(strings.dialog_reset_question)),
        DialogKind::ResetCard => (
            strings.dialog_reset,
            wrapped(strings.dialog_reset_card_question),
        ),
        DialogKind::ResetPassword => (
            strings.dialog_reset,
            strings
                .dialog_reset_password_question
                .map(str::to_owned)
                .to_vec(),
        ),
        DialogKind::UsbFlash => (
            strings.dialog_usb_flash,
            strings
                .dialog_usb_flash_question
                .map(str::to_owned)
                .to_vec(),
        ),
        DialogKind::Install => (
            strings.dialog_install,
            vec![strings.dialog_install_question.to_owned()],
        ),
        DialogKind::CardEncrypt => (
            strings.dialog_card_encrypt,
            strings
                .dialog_card_encrypt_question
                .map(str::to_owned)
                .to_vec(),
        ),
        DialogKind::CardPlain => (
            strings.dialog_card_plain,
            strings
                .dialog_card_plain_question
                .map(str::to_owned)
                .to_vec(),
        ),
        DialogKind::UndoAnyway => (
            strings.label_undo,
            strings
                .dialog_changed_since
                .iter()
                .map(|line| (*line).to_owned())
                .collect(),
        ),
    }
}

/// The LABEL line under the question: the memo (and its length for the delete dialog), the memo
/// and its day for a question, the changed item for an undo.
fn about(view: &DialogView, strings: &Strings) -> String {
    let memo = view.subject.title();
    match view.kind {
        DialogKind::DropQuestion => strings.fmt_memo_dated(&memo, view.subject.day().as_deref()),
        DialogKind::UndoAnyway => view.item.as_deref().unwrap_or(&memo).to_uppercase(),
        DialogKind::Delete | DialogKind::DeleteItems { .. } => memo.to_uppercase(),
        DialogKind::Reset => strings.dialog_reset_goes.to_string(),
        DialogKind::ResetCard => strings.dialog_reset_card_goes.to_string(),
        DialogKind::ResetPassword => strings.dialog_reset_password_goes.to_string(),
        DialogKind::UsbFlash => strings.dialog_usb_flash_goes.to_string(),
        DialogKind::Install => strings.dialog_install_goes.to_string(),
        DialogKind::CardEncrypt | DialogKind::CardPlain => strings.dialog_card_goes.to_string(),
    }
}

pub fn dialog(view: &DialogView, strings: &Strings) -> Scene {
    let number = fmt_number(view.subject.id.number());
    let over = Over {
        under: &view.under,
        kind: view.kind,
        context: &number,
    };
    let (rail, ..) = chrome_of(&view.under);
    let (_, _, w, _) = components::dialog_inner_of(components::dialog_rect(backdrop_of(rail)));
    let (title, question) = texts(view.kind, w, strings);
    let length = (view.kind == DialogKind::Delete).then(|| fmt_duration(view.length_secs));
    draw(
        &over,
        title,
        &question,
        &about(view, strings),
        length,
        strings,
    )
}

/// The reset questions: about the device, so the header has no
/// memo number and the LABEL line under the question says what goes.
pub fn reset_dialog(view: &ResetDialogView, strings: &Strings) -> Scene {
    let kind = match view.scope {
        ResetScope::Device => DialogKind::Reset,
        ResetScope::DeviceAndCard => DialogKind::ResetCard,
        ResetScope::Password => DialogKind::ResetPassword,
        ResetScope::Download => DialogKind::UsbFlash,
    };
    let over = Over {
        under: &view.under,
        kind,
        context: Default::default(),
    };
    let (rail, ..) = chrome_of(&view.under);
    let (_, _, w, _) = components::dialog_inner_of(components::dialog_rect(backdrop_of(rail)));
    let wrapped = |question: &str| font::wrap(Face::Title, question, w, 2);
    let (title, question, goes) = match view.scope {
        ResetScope::Device => (
            strings.dialog_reset,
            wrapped(strings.dialog_reset_question),
            if view.encrypted {
                strings.dialog_reset_card_stays
            } else {
                strings.dialog_reset_goes
            },
        ),
        ResetScope::DeviceAndCard => (
            strings.dialog_reset,
            wrapped(strings.dialog_reset_card_question),
            if view.encrypted {
                strings.dialog_reset_key_goes
            } else {
                strings.dialog_reset_card_goes
            },
        ),
        ResetScope::Password => (
            strings.dialog_reset,
            strings
                .dialog_reset_password_question
                .map(str::to_owned)
                .to_vec(),
            strings.dialog_reset_password_goes,
        ),
        ResetScope::Download => (
            strings.dialog_usb_flash,
            strings
                .dialog_usb_flash_question
                .map(str::to_owned)
                .to_vec(),
            strings.dialog_usb_flash_goes,
        ),
    };
    draw(&over, title, &question, goes, None, strings)
}

/// `Install 0.2.0 now?` before an update starts: about the device, so the header has no memo number and
/// the LABEL line says what it costs, the one thing the owner cannot do meanwhile.
pub fn install_dialog(view: &InstallDialogView, strings: &Strings) -> Scene {
    let over = Over {
        under: &view.under,
        kind: DialogKind::Install,
        context: Default::default(),
    };
    let question = vec![
        strings.dialog_install_question.to_owned(),
        strings.fmt_install_now(&view.version),
    ];
    draw(
        &over,
        strings.dialog_install,
        &question,
        strings.dialog_install_goes,
        None,
        strings,
    )
}

/// `Erase and encrypt it?` / `Erase and format it?`: the reset dialog's box over the screen
/// that asked, about the device, so the header has no memo number and the LABEL line says what goes.
pub fn card_dialog(view: &CardDialogView, strings: &Strings) -> Scene {
    let over = Over {
        under: &view.under,
        kind: DialogKind::Install,
        context: Default::default(),
    };
    let (title, question) = match view.kind {
        CardFormat::Encrypted => (
            strings.dialog_card_encrypt,
            strings.dialog_card_encrypt_question,
        ),
        CardFormat::Plain => (
            strings.dialog_card_plain,
            strings.dialog_card_plain_question,
        ),
    };
    let question = question.map(str::to_owned).to_vec();
    draw(
        &over,
        title,
        &question,
        strings.dialog_card_goes,
        None,
        strings,
    )
}

/// What a dialog needs of the screen it covers.
struct Over<'a> {
    under: &'a ViewModel,
    kind: DialogKind,
    /// The header's right-hand context (the memo number).
    context: &'a str,
}

fn backdrop_of(rail: Rail) -> (i32, i32, i32, i32) {
    let content = shell::content_box(rail);
    (content.x, content.y, content.w, content.h)
}

fn draw(
    on: &Over<'_>,
    title: &str,
    question: &[String],
    about: &str,
    length: Option<String>,
    strings: &Strings,
) -> Scene {
    let mut scene = Scene::new(Tone::Light);
    let (rail, battery, web) = chrome_of(on.under);
    let screen = Screen::Dialog {
        kind: on.kind,
        under: Box::new(Place::new(Screen::Home)),
    };
    let labels = nav::labels(&screen, &LabelState::default());
    let right = HeaderRight {
        context: on.context,
        icon: web.map(shell::web_icon),
        battery: shell::battery_step(&battery),
        todo: false,
        glyph: on.under.glyph().unwrap_or_default(),
        update: false,
    };
    scene.extend(shell::frame(&labels, rail, &right, strings));
    let backdrop = backdrop_of(rail);
    let fitted = components::dialog_rect(backdrop);
    let extra = QUESTION_PITCH * (question.len() as i32 - 1).max(0);
    let rect = (fitted.0, fitted.1, fitted.2, fitted.3 + extra);
    scene.extend(components::dialog_box_at(rect, backdrop));

    let (x, y, w, _) = components::dialog_inner_of(rect);
    scene.push(Item::line(x, y, w, Align::Left, Face::Label, title, false));
    for (i, line) in question.iter().enumerate() {
        scene.push(Item::line(
            x,
            y + QUESTION_DY + QUESTION_PITCH * i as i32,
            w,
            Align::Left,
            Face::Title,
            line,
            false,
        ));
    }
    scene.push(Item::line(
        x,
        y + MEMO_DY + extra,
        w,
        Align::Left,
        Face::Label,
        about,
        false,
    ));
    if let Some(length) = length {
        scene.push(Item::line(
            x,
            y + MEMO_DY,
            w,
            Align::Right,
            Face::Label,
            &length,
            false,
        ));
    }
    for (dx, glyph, filled, word) in [
        (0, GestureGlyph::Pointer, true, strings.label_yes),
        (NO_DX, GestureGlyph::Short, false, strings.label_no),
    ] {
        let line_y = y + BUTTONS_DY + extra;
        let slot_y = line_y + (components::PILL_H - components::GLYPH_SLOT) / 2;
        scene.push(components::gesture_glyph(x + dx, slot_y, glyph, false));
        let pill_x = x + dx + components::GLYPH_SLOT + GLYPH_GAP;
        scene.push(components::pill(pill_x, line_y, filled, word));
    }
    scene
}

#[cfg(test)]
mod tests {
    use nota_core::time::LocalTime;
    use nota_core::tz::{unix_from_civil, UTC};
    use nota_core::view::{MemoDetailView, PlayState, Subject, ToastKind, ToastView};
    use nota_core::RecordingId;

    use super::*;
    use crate::font;
    use crate::icons::Icon;
    use crate::scene::Paint;
    use crate::strings::EN;
    use crate::test_support::{assert_shell_rule, assert_valid, bounds, icons};

    fn subject() -> Subject {
        let at = LocalTime::new(2026, 10, 22, 14, 32, 0).expect("valid time");
        Subject {
            id: RecordingId::new(48).expect("valid id"),
            recorded_at: Some(unix_from_civil(&at)),
            tz: UTC,
        }
    }

    fn detail(rail: Rail, web: Option<WebIcon>) -> ViewModel {
        ViewModel::MemoDetail(MemoDetailView {
            subject: subject(),
            title: subject().title(),
            length_secs: 161,
            play: PlayState::Paused,
            elapsed_secs: 75,
            cursor: 0,
            battery: BatteryReading::new(3900, 80).expect("reading"),
            web,
            rail,
            glyph: Default::default(),
            preview: Default::default(),
            chord: None,
        })
    }

    fn view(under: ViewModel, length_secs: u64) -> DialogView {
        DialogView {
            kind: DialogKind::Delete,
            subject: subject(),
            length_secs,
            item: None,
            under: Box::new(under),
        }
    }

    /// The scene, checked: valid, and everything but the chrome inside the content box.
    fn check(view: &DialogView) -> Scene {
        let scene = dialog(view, &EN);
        assert_valid(&scene);
        let (rail, battery, web) = chrome_of(&view.under);
        let screen = Screen::Dialog {
            kind: view.kind,
            under: Box::new(Place::new(Screen::Home)),
        };
        let labels = nav::labels(&screen, &LabelState::default());
        let number = fmt_number(view.subject.id.number());
        let right = HeaderRight {
            context: &number,
            icon: web.map(shell::web_icon),
            battery: shell::battery_step(&battery),
            todo: false,
            glyph: view.under.glyph().unwrap_or_default(),
            update: false,
        };
        assert_shell_rule(&scene, &shell::frame(&labels, rail, &right, &EN), rail);
        for text in scene.texts() {
            if let Item::Text { text, .. } = text {
                assert!(!text.contains(font::ELLIPSIS), "{text:?} was cut");
            }
        }
        scene
    }

    #[test]
    fn the_backdrop_covers_exactly_the_content_box_at_both_rail_widths() {
        for rail in [Rail::Expanded, Rail::Slim] {
            let scene = check(&view(detail(rail, None), 161));
            let dots: Vec<_> = scene
                .items
                .iter()
                .filter(|i| {
                    matches!(
                        i,
                        Item::Rect {
                            paint: Paint::Dots,
                            ..
                        }
                    )
                })
                .map(bounds)
                .collect();
            let content = shell::content_box(rail);
            assert_eq!(
                dots,
                [(content.x, content.y, content.w, content.h)],
                "{rail:?}"
            );
        }
    }

    #[test]
    fn the_dialog_has_its_own_labels_and_keeps_the_battery_and_web_icon_below() {
        let scene = check(&view(detail(Rail::Expanded, Some(WebIcon::Web)), 161));
        let words: Vec<&str> = scene
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Text { text, .. } | Item::Pill { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        for word in [
            "YES",
            "NO",
            "048",
            "DELETE",
            "Delete memo?",
            "MEMO 048",
            "02:41",
        ] {
            assert!(words.contains(&word), "{word} in {words:?}");
        }
        assert!(!words.contains(&"PLAY") && !words.contains(&"DEL"));
        assert!(icons(&scene).iter().any(|&(_, _, icon)| icon == Icon::Wifi));
        assert!(scene
            .items
            .iter()
            .any(|i| matches!(i, Item::Pill { filled: true, text, .. } if text == "YES")));
        assert!(scene
            .items
            .iter()
            .any(|i| matches!(i, Item::Pill { filled: false, text, .. } if text == "NO")));
    }

    #[test]
    fn the_chrome_comes_from_the_screen_below_through_a_toast() {
        let toasted = ViewModel::Toast {
            under: Box::new(detail(Rail::Slim, Some(WebIcon::Hotspot))),
            toast: ToastView {
                kind: ToastKind::NotYet,
                countdown: Some(5),
            },
        };
        let (rail, battery, web) = chrome_of(&toasted);
        assert_eq!((rail, web), (Rail::Slim, Some(WebIcon::Hotspot)));
        assert_eq!(battery.percent(), Some(80));
        assert_eq!(chrome_of(&ViewModel::Unsupported).0, Rail::Expanded);
        check(&view(toasted, 3725));
    }

    #[test]
    fn a_dialog_over_a_question_keeps_the_questions_rail_battery_and_web_icon() {
        use nota_core::agenda::model::QuestionId;
        use nota_core::transcribe::session::Glyph;
        use nota_core::view::{AnswerState, Chrome, PendingView, QuestionItem, QuestionView};

        let question = ViewModel::Question(QuestionView {
            id: QuestionId::new(1).expect("id"),
            text: None,
            pending: PendingView::Reminder {
                title: "Dentist".to_string(),
            },
            candidates: Vec::new(),
            answer: AnswerState::None,
            items: vec![QuestionItem::Answer, QuestionItem::Drop],
            cursor: 1,
            playing: false,
            chrome: Chrome {
                battery: BatteryReading::new(3900, 80).expect("reading"),
                web: Some(WebIcon::Web),
                rail: Rail::Slim,
                glyph: Glyph::ABSENT,
            },
        });
        let (rail, battery, web) = chrome_of(&question);
        assert_eq!((rail, web), (Rail::Slim, Some(WebIcon::Web)));
        assert_eq!(battery.percent(), Some(80));
        let mut shown = view(question, 161);
        shown.kind = DialogKind::DropQuestion;
        let scene = check(&shown);
        assert!(icons(&scene).iter().any(|&(_, _, icon)| icon == Icon::Wifi));
    }

    /// The (x, y, face, text) of every text of the dialog's box, top to bottom.
    fn box_texts(scene: &Scene) -> Vec<(i32, i32, Face, String)> {
        let mut found: Vec<_> = scene
            .texts()
            .filter_map(|item| match item {
                Item::Text {
                    x, y, face, text, ..
                } if *y > shell::HEADER_H => Some((*x, *y, *face, text.clone())),
                _ => None,
            })
            .collect();
        found.sort_by_key(|t| t.1);
        found
    }

    fn question_dialog(kind: DialogKind, item: Option<&str>) -> DialogView {
        let mut shown = view(detail(Rail::Expanded, None), 161);
        shown.kind = kind;
        shown.item = item.map(str::to_owned);
        shown
    }

    #[test]
    fn the_long_questions_run_over_two_title_lines_and_move_the_rest_down() {
        let one = box_texts(&check(&question_dialog(DialogKind::Delete, None)));
        let one_title: Vec<_> = one.iter().filter(|t| t.2 == Face::Title).collect();
        assert_eq!(one_title.len(), 1);
        for (kind, lines) in [
            (
                DialogKind::DeleteItems {
                    tasks: 2,
                    events: 1,
                },
                ["Also delete 2", "tasks, 1 event?"],
            ),
            (DialogKind::DropQuestion, ["Drop this", "question?"]),
            (DialogKind::UndoAnyway, ["Changed since.", "Undo anyway?"]),
        ] {
            let scene = check(&question_dialog(kind, Some("Send the invoice")));
            let texts = box_texts(&scene);
            let title: Vec<_> = texts.iter().filter(|t| t.2 == Face::Title).collect();
            let said: Vec<&str> = title.iter().map(|t| t.3.as_str()).collect();
            assert_eq!(said, lines, "{kind:?}");
            assert_eq!(title[1].1 - title[0].1, QUESTION_PITCH);
            let about = texts
                .iter()
                .find(|t| t.2 == Face::Label && t.1 > title[1].1)
                .expect("the line about the thing");
            let one_about = one
                .iter()
                .find(|t| t.3 == "MEMO 048")
                .expect("the memo line of one line");
            assert_eq!(about.1 - one_about.1, QUESTION_PITCH, "{kind:?}");
            let pills: Vec<i32> = scene
                .items
                .iter()
                .filter_map(|i| match i {
                    Item::Pill { y, .. } => Some(*y),
                    _ => None,
                })
                .collect();
            assert_eq!(pills.len(), 2);
            let one_pills: Vec<i32> = check(&question_dialog(DialogKind::Delete, None))
                .items
                .iter()
                .filter_map(|i| match i {
                    Item::Pill { y, .. } => Some(*y),
                    _ => None,
                })
                .collect();
            assert_eq!(pills[0] - one_pills[0], QUESTION_PITCH, "{kind:?}");
        }
    }

    /// The box (the third item of `dialog_box_at`, after the backdrop and the shadow) and the
    /// lower edge of the pills.
    fn box_and_pill_bottom(scene: &Scene) -> ((i32, i32, i32, i32), i32) {
        let backdrop = scene
            .items
            .iter()
            .position(|i| {
                matches!(
                    i,
                    Item::Rect {
                        paint: Paint::Dots,
                        ..
                    }
                )
            })
            .expect("the backdrop");
        let rect = bounds(&scene.items[backdrop + 2]);
        let bottom = scene
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Pill { .. } => Some(bounds(i)),
                _ => None,
            })
            .map(|(_, y, _, h)| y + h)
            .max()
            .expect("the pills");
        (rect, bottom)
    }

    #[test]
    fn the_pills_sit_inside_the_box_with_the_same_margin_for_one_and_two_lines() {
        let margin = |kind, item| {
            let (rect, bottom) = box_and_pill_bottom(&check(&question_dialog(kind, item)));
            let border = rect.1 + rect.3 - components::DIALOG_BORDER;
            assert!(
                bottom < border,
                "{kind:?}: pills end at {bottom}, box at {border}"
            );
            (rect.3, border - bottom)
        };
        let (one_h, one_margin) = margin(DialogKind::Delete, None);
        assert_eq!(one_h, components::DIALOG_H);
        for (kind, item) in [
            (
                DialogKind::DeleteItems {
                    tasks: 2,
                    events: 1,
                },
                None,
            ),
            (DialogKind::DropQuestion, None),
            (DialogKind::UndoAnyway, Some("Send the invoice")),
        ] {
            let (h, two_margin) = margin(kind, item);
            assert_eq!(h, one_h + QUESTION_PITCH, "{kind:?}");
            assert_eq!(two_margin, one_margin, "{kind:?}");
        }
    }

    #[test]
    fn a_long_item_title_is_cut_at_the_width_of_the_line() {
        let long = "Send the invoice to Berger";
        let scene = dialog(&question_dialog(DialogKind::UndoAnyway, Some(long)), &EN);
        assert_valid(&scene);
        let line = box_texts(&scene)
            .into_iter()
            .find(|t| t.3.starts_with("SEND THE"))
            .expect("the item line");
        assert!(line.3.ends_with(font::ELLIPSIS), "{line:?}");
    }

    #[test]
    fn each_dialog_names_its_thing_in_a_label_line() {
        let find = |kind, item| {
            let scene = check(&question_dialog(kind, item));
            box_texts(&scene)
        };
        let delete = find(DialogKind::Delete, None);
        assert!(delete.iter().any(|t| t.3 == "MEMO 048"));
        assert!(delete.iter().any(|t| t.3 == "02:41"), "the length");
        let items = find(
            DialogKind::DeleteItems {
                tasks: 2,
                events: 1,
            },
            None,
        );
        assert!(items.iter().any(|t| t.3 == "MEMO 048"));
        assert!(
            !items.iter().any(|t| t.3 == "02:41"),
            "the dialog shows no length"
        );
        let drop = find(DialogKind::DropQuestion, None);
        assert!(drop.iter().any(|t| t.3 == "QUESTION"), "{drop:?}");
        assert!(drop.iter().any(|t| t.3 == "MEMO 048  22 OCT"), "{drop:?}");
        let undo = find(DialogKind::UndoAnyway, Some("Send the invoice"));
        assert!(undo.iter().any(|t| t.3 == "UNDO"));
        assert!(undo.iter().any(|t| t.3 == "SEND THE INVOICE"), "{undo:?}");
        let no_item = find(DialogKind::UndoAnyway, None);
        assert!(
            no_item.iter().any(|t| t.3 == "MEMO 048"),
            "falls back to the memo"
        );
    }

    fn reset_view(scope: ResetScope, rail: Rail) -> ResetDialogView {
        ResetDialogView {
            scope,
            encrypted: false,
            under: Box::new(detail(rail, None)),
        }
    }

    #[test]
    fn the_reset_questions_fit_both_rails_say_what_goes_and_have_no_memo_number() {
        for rail in [Rail::Expanded, Rail::Slim] {
            for (scope, question, goes) in [
                (
                    ResetScope::Device,
                    vec!["Reset the", "device?"],
                    "WIFI, KEY, SETTINGS",
                ),
                (
                    ResetScope::DeviceAndCard,
                    vec!["Reset device", "and card?"],
                    "EVERYTHING ON IT GOES",
                ),
                (
                    ResetScope::Password,
                    vec!["Remove the", "page password?"],
                    "AND EVERY API TOKEN",
                ),
                (
                    ResetScope::Download,
                    vec!["Restart as a", "USB device?"],
                    "NOTHING IS ERASED",
                ),
            ] {
                let scene = reset_dialog(&reset_view(scope, rail), &EN);
                assert_valid(&scene);
                let texts = box_texts(&scene);
                let title: Vec<_> = texts
                    .iter()
                    .filter(|t| t.2 == Face::Title)
                    .map(|t| t.3.as_str())
                    .collect();
                assert_eq!(title.join(" "), question.join(" "), "{scope:?}, {rail:?}");
                assert!(title.len() <= 2);
                let labels: Vec<_> = texts
                    .iter()
                    .filter(|t| t.2 == Face::Label)
                    .map(|t| t.3.as_str())
                    .collect();
                let labels: Vec<_> = labels.into_iter().filter(|l| *l != "NO").collect();
                let word = if scope == ResetScope::Download {
                    "USB FLASH"
                } else {
                    "RESET"
                };
                assert_eq!(labels, [word, goes], "{scope:?}, {rail:?}");
                for (x, _, face, text) in &texts {
                    let w = font::measure(*face, text);
                    let content = shell::content_box(rail);
                    assert!(
                        x + w <= content.x + content.w,
                        "{text:?} is wider than the box"
                    );
                }
                let screen = Screen::Dialog {
                    kind: match scope {
                        ResetScope::Device => DialogKind::Reset,
                        ResetScope::DeviceAndCard => DialogKind::ResetCard,
                        ResetScope::Password => DialogKind::ResetPassword,
                        ResetScope::Download => DialogKind::UsbFlash,
                    },
                    under: Box::new(Place::new(Screen::Home)),
                };
                let words = nav::labels(&screen, &LabelState::default());
                assert_eq!(
                    words.a,
                    [Some(nav::Label::Yes), Some(nav::Label::No)],
                    "A long leaves both: neither NO erases anything"
                );
            }
        }
    }

    #[test]
    fn the_reset_questions_differ_only_in_their_words_and_share_the_buttons() {
        let first = reset_dialog(&reset_view(ResetScope::Device, Rail::Expanded), &EN);
        let second = reset_dialog(&reset_view(ResetScope::DeviceAndCard, Rail::Expanded), &EN);
        let third = reset_dialog(&reset_view(ResetScope::Password, Rail::Expanded), &EN);
        let pills = |scene: &Scene| {
            scene
                .items
                .iter()
                .filter(|i| matches!(i, Item::Pill { .. }))
                .cloned()
                .collect::<Vec<_>>()
        };
        assert_eq!(pills(&first), pills(&second));
        assert_eq!(pills(&first), pills(&third));
        assert_ne!(first, second);
        assert_ne!(first, third);
    }

    /// `UPDATE` over `Install` / `0.2.0 now?`, what it costs, YES and NO; over the `UPDATE` card the dialog keeps
    /// the card's slim rail and battery, and the header carries no memo number.
    #[test]
    fn the_install_question_names_the_version_and_the_cost_over_the_card() {
        use nota_core::params::UpdateChannel;
        use nota_core::update::shown::UpdateShown;
        use nota_core::update::version::Version;
        use nota_core::view::{InstallDialogView, UpdateView};
        let card = ViewModel::Update(UpdateView {
            shown: UpdateShown {
                running: Version::new(0, 1, 0),
                channel: UpdateChannel::Stable,
                look: None,
                result: None,
                offer: None,
            },
            looked: None,
            published: None,
            battery: BatteryReading::new(3900, 80).expect("reading"),
            rail: Rail::Slim,
            glyph: Default::default(),
        });
        let scene = install_dialog(
            &InstallDialogView {
                version: Version::new(0, 2, 0),
                under: Box::new(card),
            },
            &EN,
        );
        crate::test_support::assert_valid(&scene);
        let words: Vec<&str> = scene
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Text { text, .. } | Item::Pill { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        for word in [
            "YES",
            "NO",
            "UPDATE",
            "Install",
            "0.2.0 now?",
            "NO RECORDING FOR 1 MIN",
        ] {
            assert!(words.contains(&word), "{word} in {words:?}");
        }
        assert_eq!(
            chrome_of(&ViewModel::InstallDialog(InstallDialogView {
                version: Version::new(0, 2, 0),
                under: Box::new(ViewModel::Hello),
            }))
            .0,
            Rail::Expanded,
            "a screen without a rail gets the expanded one"
        );
    }
}
