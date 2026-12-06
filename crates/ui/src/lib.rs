// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![forbid(unsafe_code)]

//! Scene model, screen views, strings and layout.
//!
//! Every screen is a pure function from application state to a [`Scene`]; a [`SceneRenderer`]
//! turns a scene into a [`nota_core::Frame`].

pub mod components;
pub mod draw;
pub mod font;
pub mod icons;
pub mod mailbox;
pub mod marquee;
pub mod png;
pub mod qr;
pub mod scene;
pub mod screens;
pub mod shell;
pub mod strings;

pub use icons::Icon;
pub use mailbox::Mailbox;
pub use marquee::cut;
pub use nota_core::ViewModel;
pub use scene::{Align, Dir, GestureGlyph, Item, Paint, Scene, SceneRenderer};
pub use screens::memo_card::pager;
pub use strings::{Strings, EN};

/// Width and height of the screen in pixels.
pub const SCREEN: i32 = nota_core::frame::WIDTH as i32;

/// The scene of the boot that erases the device: the `RESETTING` screen, with
/// the number of card files erased so far once the card wipe has begun.
pub fn resetting_scene(erased: Option<u32>) -> Scene {
    screens::resetting::resetting(&EN, erased)
}

/// The scene of `model` in English.
pub fn view(model: &ViewModel) -> Scene {
    view_with(model, &EN)
}

/// The scene of `model` with the texts of `strings`. A pure function: the same model always gives
/// the same scene. A toast is composed over the scene of the screen below it; the
/// theme is applied by the renderer (`draw::Renderer`).
pub fn view_with(model: &ViewModel, strings: &Strings) -> Scene {
    match model {
        ViewModel::Home(view) => screens::home::home(view, strings),
        ViewModel::Standby(view) => screens::standby::standby(view, strings),
        ViewModel::Menu(view) => screens::menu::menu(view, strings),
        ViewModel::Settings(view) => screens::settings::settings(view, strings),
        ViewModel::Tutorial(view) => screens::tutorial::tutorial(view, strings),
        ViewModel::Sending(view) => screens::card::sending(view, strings),
        ViewModel::Costs(view) => screens::costs::costs(view, strings),
        ViewModel::Update(view) => screens::update::update(view, strings),
        ViewModel::About(view) => screens::about::about(view, strings),
        ViewModel::Lock(view) => screens::lock::lock(view, strings),
        ViewModel::UpdateRun(view) => screens::update::run(view, strings),
        ViewModel::Drive(view) => screens::drive::drive(view, strings),
        ViewModel::InstallDialog(view) => screens::dialog::install_dialog(view, strings),
        ViewModel::CardBusy(view) => screens::card_format::busy(view, strings),
        ViewModel::CardNotReadable(view) => screens::card_format::not_readable(view, strings),
        ViewModel::CardDialog(view) => screens::dialog::card_dialog(view, strings),
        ViewModel::Memos(view) => screens::memos::memos(view, strings),
        ViewModel::Recording(view) => screens::recording::recording(view, strings),
        ViewModel::MemoDetail(view) => screens::memo_detail::memo_detail(view, strings),
        ViewModel::Workbench(view) => screens::workbench::workbench(view, strings),
        ViewModel::MemoCard(view) => screens::memo_card::memo_card(view, strings),
        ViewModel::CalendarDay(view) => screens::day::day(view, strings),
        ViewModel::CalendarWeek(view) => screens::week::week(view, strings),
        ViewModel::CalendarMonth(view) => screens::month::month(view, strings),
        ViewModel::Undated(view) => screens::undated::undated(view, strings),
        ViewModel::Event(view) => screens::event::event(view, strings),
        ViewModel::TaskList(view) => screens::task_list::task_list(view, strings),
        ViewModel::ProjectList(view) => screens::project_list::project_list(view, strings),
        ViewModel::QuestionList(view) => screens::question_list::question_list(view, strings),
        ViewModel::Question(view) => screens::question::question(view, strings),
        ViewModel::Reminder(view) => screens::reminder::reminder(view, strings),
        ViewModel::Dialog(view) => screens::dialog::dialog(view, strings),
        ViewModel::ResetDialog(view) => screens::dialog::reset_dialog(view, strings),
        ViewModel::Toast { under, toast } => {
            screens::toast::over(view_with(under, strings), toast, strings)
        }
        ViewModel::Scrolled { under, offset } => {
            let mut scene = view_with(under, strings);
            marquee::scroll(&mut scene, *offset);
            scene
        }
        ViewModel::Unsupported => screens::unsupported::unsupported(strings),
        ViewModel::Hello => screens::hello::hello(strings),
        ViewModel::UsbFlash => screens::download::download(strings),
        ViewModel::Setup(view) => screens::setup::setup(view, strings),
        ViewModel::Ready(view) => screens::web::ready(view, strings),
        ViewModel::Joining(view) => screens::web::joining(view, strings),
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use nota_core::params::P_FULL_REFRESH_EVERY;
    use nota_core::ports::RefreshMode;
    use nota_core::refresh::{self, RefreshState};

    use nota_core::nav::Rail;

    use crate::font;
    use crate::icons::Icon;
    use crate::scene::{Item, Paint, Scene};
    use crate::shell;
    use crate::SCREEN;

    /// The box an item covers: (x, y, w, h).
    pub fn bounds(item: &Item) -> (i32, i32, i32, i32) {
        match item {
            Item::Text { x, y, w, face, .. } => (*x, *y, *w, face.metrics().line_height),
            Item::Marquee { x, y, w, face, .. } => (*x, *y, *w, face.metrics().line_height),
            Item::VText { x, y, h, face, .. } => (*x, *y, face.metrics().line_height, *h),
            Item::Rect { x, y, w, h, .. }
            | Item::Triangle { x, y, w, h, .. }
            | Item::Pill { x, y, w, h, .. }
            | Item::Invert { x, y, w, h } => (*x, *y, *w, *h),
            Item::Rule {
                x, y, w, thickness, ..
            } => (*x, *y, *w, *thickness),
            Item::VRule {
                x, y, h, thickness, ..
            } => (*x, *y, *thickness, *h),
            Item::Glyph { x, y, kind, .. } => {
                let (w, h) = kind.size();
                (*x, *y, w, h)
            }
            Item::Bitmap { x, y, icon, .. } => {
                let (w, h) = icon.dimensions();
                (*x, *y, w, h)
            }
            Item::Modules {
                x,
                y,
                module_px,
                quiet,
                code,
            } => {
                let side = Item::modules_side(code.size(), *module_px, *quiet);
                (*x, *y, side, side)
            }
            Item::Raster { x, y, w, h, .. } => (*x, *y, *w, *h),
        }
    }

    /// The blocks of dots of a list's hint of the next row, as `(x, y, w, h)`.
    pub fn hint_blocks(scene: &Scene) -> Vec<(i32, i32, i32, i32)> {
        scene
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Rect {
                    x,
                    y,
                    w,
                    h,
                    paint: Paint::Dots,
                    ..
                } => Some((*x, *y, *w, *h)),
                _ => None,
            })
            .collect()
    }

    /// Every item lies on the screen and every text fits its box.
    pub fn assert_valid(scene: &Scene) {
        for item in &scene.items {
            match item {
                Item::Text { w, face, text, .. } => {
                    let used = font::measure(*face, text);
                    assert!(used <= *w, "{text:?} needs {used} px of {w}");
                }
                Item::Marquee { .. } => {}
                Item::VText { h, face, text, .. } => {
                    let used = font::measure(*face, text);
                    assert!(used <= *h, "{text:?} needs {used} px of {h}");
                }
                Item::Pill { w, text, .. } => {
                    let used = font::measure(font::Face::Label, text);
                    assert!(used <= *w, "{text:?} needs {used} px of {w}");
                }
                Item::Rect { w, h, .. }
                | Item::Triangle { w, h, .. }
                | Item::Invert { w, h, .. } => assert!(*w >= 0 && *h >= 0, "{item:?}"),
                Item::Rule { w, thickness, .. } => {
                    assert!(*w >= 0 && *thickness >= 0, "{item:?}");
                }
                Item::VRule { h, thickness, .. } => {
                    assert!(*h >= 0 && *thickness >= 0, "{item:?}");
                }
                Item::Modules {
                    module_px, quiet, ..
                } => assert!(*module_px >= 1 && *quiet >= 0, "{item:?}"),
                _ => {}
            }
            let (x, y, w, h) = bounds(item);
            assert!(x >= 0 && y >= 0, "{item:?}");
            assert!(x + w <= SCREEN && y + h <= SCREEN, "{item:?}");
        }
    }

    /// `after` differs from `before` only in items inside the header bar (`shell::HEADER_H`), in
    /// the same tone: a visible change the planner shows as a partial refresh.
    pub fn assert_header_only_change(before: &Scene, after: &Scene) {
        assert_ne!(before, after, "nothing visible changed");
        assert_eq!(before.tone, after.tone);
        let only_in = |a: &Scene, b: &Scene| -> Vec<Item> {
            a.items
                .iter()
                .filter(|i| !b.items.contains(i))
                .cloned()
                .collect()
        };
        for item in only_in(before, after).iter().chain(&only_in(after, before)) {
            let (_, y, _, h) = bounds(item);
            assert!(y + h <= shell::HEADER_H, "{item:?} lies outside the header");
        }
        let mut shown = RefreshState::new();
        shown.shown(RefreshMode::Full, before.tone);
        assert_eq!(
            refresh::plan(
                &shown,
                after.tone,
                refresh::Change::NONE,
                P_FULL_REFRESH_EVERY
            ),
            RefreshMode::Partial
        );
    }

    /// The shell rule (`shell`): every item of `scene` is either one of
    /// `shell`'s own items or lies inside `content_box(rail)`; a screen never draws into the
    /// header or the rail. Overlays that may cover the rail (the toast) pass their items as part
    /// of `shell`.
    pub fn assert_shell_rule(scene: &Scene, shell: &[Item], rail: Rail) {
        let content = shell::content_box(rail);
        for item in &scene.items {
            if shell.contains(item) {
                continue;
            }
            let (x, y, w, h) = bounds(item);
            assert!(
                content.contains(shell::Rect { x, y, w, h }),
                "{item:?} lies outside the content box {content:?}"
            );
        }
    }

    pub fn icons(scene: &Scene) -> Vec<(i32, i32, Icon)> {
        scene
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Bitmap { x, y, icon, .. } => Some((*x, *y, *icon)),
                _ => None,
            })
            .collect()
    }
}

#[cfg(test)]
mod assert_valid_tests {
    use nota_core::Tone;

    use crate::font::Face;
    use crate::scene::{Align, Dir, GestureGlyph, Item, Paint, Scene};
    use crate::test_support::{assert_valid, bounds};

    fn scene(item: Item) -> Scene {
        let mut scene = Scene::new(Tone::Light);
        scene.push(item);
        scene
    }

    fn rect(x: i32, y: i32, w: i32, h: i32) -> Item {
        Item::Rect {
            x,
            y,
            w,
            h,
            paint: Paint::Ink,
            outline: false,
        }
    }

    #[test]
    fn items_on_the_screen_are_valid_to_the_last_pixel() {
        let items = [
            rect(0, 0, 200, 200),
            Item::line(0, 189, 200, Align::Left, Face::Label, "ABC", false),
            Item::Rule {
                x: 0,
                y: 199,
                w: 200,
                thickness: 1,
                dotted: true,
            },
            Item::VRule {
                x: 199,
                y: 0,
                h: 200,
                thickness: 1,
                dotted: false,
            },
            Item::Triangle {
                x: 192,
                y: 195,
                w: 8,
                h: 5,
                dir: Dir::Up,
                invert: false,
            },
            Item::Glyph {
                x: 192,
                y: 192,
                kind: GestureGlyph::Long,
                invert: false,
            },
            Item::Invert {
                x: 0,
                y: 0,
                w: 200,
                h: 200,
            },
        ];
        for item in items {
            assert_valid(&scene(item));
        }
    }

    #[test]
    fn bounds_follow_the_face_metrics_and_the_glyph_boxes() {
        let line = Item::line(3, 4, 50, Align::Left, Face::Title, "Hi", false);
        assert_eq!(bounds(&line), (3, 4, 50, Face::Title.metrics().line_height));
        let glyph = Item::Glyph {
            x: 5,
            y: 6,
            kind: GestureGlyph::Pointer,
            invert: false,
        };
        assert_eq!(bounds(&glyph), (5, 6, 8, 5));
        let vrule = Item::VRule {
            x: 7,
            y: 8,
            h: 9,
            thickness: 2,
            dotted: false,
        };
        assert_eq!(bounds(&vrule), (7, 8, 2, 9));
    }

    #[test]
    #[should_panic]
    fn a_rect_past_the_right_edge_is_invalid() {
        assert_valid(&scene(rect(150, 0, 51, 10)));
    }

    #[test]
    #[should_panic]
    fn a_vrule_past_the_bottom_is_invalid() {
        let vrule = Item::VRule {
            x: 10,
            y: 150,
            h: 51,
            thickness: 1,
            dotted: false,
        };
        assert_valid(&scene(vrule));
    }

    #[test]
    #[should_panic]
    fn a_glyph_past_the_edge_is_invalid() {
        let glyph = Item::Glyph {
            x: 193,
            y: 0,
            kind: GestureGlyph::Long,
            invert: false,
        };
        assert_valid(&scene(glyph));
    }

    #[test]
    #[should_panic]
    fn an_invert_box_with_a_negative_origin_is_invalid() {
        let invert = Item::Invert {
            x: -1,
            y: 0,
            w: 10,
            h: 10,
        };
        assert_valid(&scene(invert));
    }

    #[test]
    #[should_panic]
    fn a_negative_size_is_invalid() {
        assert_valid(&scene(rect(10, 10, -1, 5)));
    }

    #[test]
    #[should_panic]
    fn text_wider_than_its_box_is_invalid_by_measure_not_by_count() {
        let item = Item::Text {
            x: 0,
            y: 0,
            w: 20,
            align: Align::Left,
            face: Face::Title,
            text: "WWWWWWWW".to_string(),
            invert: false,
        };
        assert_valid(&scene(item));
    }

    #[test]
    #[should_panic]
    fn a_pill_text_wider_than_the_pill_is_invalid() {
        let item = Item::Pill {
            x: 0,
            y: 0,
            w: 20,
            h: 11,
            filled: true,
            text: "A LONG LABEL".to_string(),
        };
        assert_valid(&scene(item));
    }
}

#[cfg(test)]
mod dispatch_tests {
    use super::*;
    use nota_core::nav::{DialogKind, Rail};
    use nota_core::settings::{Secret, Ssid};
    use nota_core::tz::UTC;
    use nota_core::view::{
        Band, DialogView, HomeView, JoiningView, ListHeader, MemoCount, MemoDetailView, MemosKind,
        MemosView, MenuView, PlayState, RecordingView, SettingState, SettingsLevel, SettingsView,
        SetupPage, SetupView, StandbyView, Subject, ToastKind, ToastView, WebReadyView, WebUi,
        WifiState, FIRMWARE_VERSION,
    };
    use nota_core::web::{ApInfo, HotspotReason};
    use nota_core::{BatteryReading, ListModel, RecordingId};
    use std::net::Ipv4Addr;

    fn subject() -> Subject {
        Subject {
            id: RecordingId::FIRST,
            recorded_at: None,
            tz: UTC,
        }
    }

    #[test]
    fn view_picks_the_screen_of_the_model() {
        let header = ListHeader {
            battery: BatteryReading::none(),
            web: None,
            glyph: Default::default(),
        };
        let list = MemosView::from_model(
            MemosKind::NoCard,
            &ListModel::new(),
            header,
            Rail::Expanded,
            UTC,
        );
        let playback = MemoDetailView {
            subject: subject(),
            title: subject().title(),
            length_secs: 2,
            play: PlayState::Paused,
            elapsed_secs: 1,
            cursor: 0,
            battery: BatteryReading::none(),
            web: None,
            rail: Rail::Expanded,
            glyph: Default::default(),
            preview: Default::default(),
            chord: None,
        };
        let recording = RecordingView {
            id: RecordingId::FIRST,
            elapsed_secs: 10,
            band: Band::EMPTY,
            glyph: Default::default(),
        };
        let dialog = DialogView {
            kind: DialogKind::Delete,
            subject: subject(),
            length_secs: 5,
            item: None,
            under: Box::new(ViewModel::MemoDetail(playback.clone())),
        };
        let toast = ToastView {
            kind: ToastKind::NoCard,
            countdown: Some(3),
        };
        let addr = Ipv4Addr::new(192, 168, 4, 1);
        let setup_view = SetupView {
            kind: HotspotReason::Setup,
            page: SetupPage::Join,
            ap: ApInfo {
                ssid: "NOTA-3F2A".to_string(),
                pass: Secret::new("k7mq2xpa9d".to_string()),
                addr,
            },
            first_run: false,
            battery: BatteryReading::none(),
            rail: Rail::Slim,
            glyph: Default::default(),
        };
        let ready = WebReadyView {
            name: "nota".to_string(),
            addr,
            first_run: false,
            battery: BatteryReading::none(),
            rail: Rail::Expanded,
            glyph: Default::default(),
        };
        let joining = JoiningView {
            ssid: Some(Ssid::parse("Home").expect("valid name")),
            battery: BatteryReading::none(),
            rail: Rail::Expanded,
            glyph: Default::default(),
        };
        let home = HomeView {
            now: None,
            memos: MemoCount::Count(3),
            stats: None,
            battery: BatteryReading::none(),
            web: None,
            rail: Rail::Expanded,
            shortcuts: nota_core::nav::LabelState::default().shortcuts,
            glyph: Default::default(),
            timeline: Vec::new(),
            zone_missing: false,
            plain_card: false,
            saver: false,
            update: false,
        };
        let standby = StandbyView {
            battery_pct: Some(50),
            now: None,
            next_event: None,
            to_transcribe: 0,
            saver: false,
            timeline: Vec::new(),
        };
        let menu = MenuView::new(
            MemoCount::Count(3),
            0,
            BatteryReading::none(),
            Rail::Expanded,
        );
        let settings = SettingsView {
            level: SettingsLevel::Top,
            rows: SettingState::new(WifiState::Hotspot, WebUi::Starting).rows(SettingsLevel::Top),
            cursor: 2,
            fw: FIRMWARE_VERSION,
            battery: BatteryReading::none(),
            rail: Rail::Slim,
            glyph: Default::default(),
        };
        let cases = [
            (
                ViewModel::Menu(menu.clone()),
                screens::menu::menu(&menu, &EN),
            ),
            (
                ViewModel::Settings(settings.clone()),
                screens::settings::settings(&settings, &EN),
            ),
            (
                ViewModel::Home(home.clone()),
                screens::home::home(&home, &EN),
            ),
            (
                ViewModel::Standby(standby.clone()),
                screens::standby::standby(&standby, &EN),
            ),
            (
                ViewModel::Memos(list.clone()),
                screens::memos::memos(&list, &EN),
            ),
            (
                ViewModel::Recording(recording),
                screens::recording::recording(&recording, &EN),
            ),
            (
                ViewModel::MemoDetail(playback.clone()),
                screens::memo_detail::memo_detail(&playback, &EN),
            ),
            (
                ViewModel::Dialog(dialog.clone()),
                screens::dialog::dialog(&dialog, &EN),
            ),
            (
                ViewModel::Toast {
                    under: Box::new(ViewModel::Home(home.clone())),
                    toast: toast.clone(),
                },
                screens::toast::over(screens::home::home(&home, &EN), &toast, &EN),
            ),
            (
                ViewModel::Unsupported,
                screens::unsupported::unsupported(&EN),
            ),
            (ViewModel::Hello, screens::hello::hello(&EN)),
            (ViewModel::UsbFlash, screens::download::download(&EN)),
            (
                ViewModel::Setup(setup_view.clone()),
                screens::setup::setup(&setup_view, &EN),
            ),
            (
                ViewModel::Ready(ready.clone()),
                screens::web::ready(&ready, &EN),
            ),
            (
                ViewModel::Joining(joining.clone()),
                screens::web::joining(&joining, &EN),
            ),
        ];
        for (model, expected) in cases {
            assert_eq!(view(&model), expected, "{model:?}");
            assert_eq!(view_with(&model, &EN), expected);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io;
    use std::path::Path;

    /// Files that may hold string literals: the table itself, the icon art, the PNG chunk names
    /// and the renderer's error texts (diagnostics, not screen text).
    const LITERAL_FILES: [&str; 5] = ["strings.rs", "icons.rs", "png.rs", "error.rs", "fold.rs"];

    fn sources(dir: &Path) -> io::Result<Vec<(String, String)>> {
        let mut found = Vec::new();
        for entry in fs::read_dir(dir)? {
            let path = entry?.path();
            if path.is_dir() {
                found.extend(sources(&path)?);
            } else if path.extension().is_some_and(|e| e == "rs") {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                found.push((name, fs::read_to_string(&path)?));
            }
        }
        Ok(found)
    }

    /// No user-visible string outside `strings.rs`. The code of every other file, up to
    /// its test module and without comment lines, contains no string literal at all; a `#[cfg(…)]`
    /// attribute names a build feature, not a text.
    #[test]
    fn no_string_literal_outside_the_string_table() -> io::Result<()> {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let files = sources(&dir)?;
        assert!(files.len() >= 4, "found {} source files", files.len());
        for (name, source) in files {
            if LITERAL_FILES.contains(&name.as_str()) {
                continue;
            }
            let code = source.split("#[cfg(test)]").next().unwrap_or_default();
            for (n, line) in code.lines().enumerate() {
                let line = line.trim_start();
                assert!(
                    line.starts_with("//") || line.starts_with("#[cfg(") || !line.contains('"'),
                    "{name}:{}: string literal outside strings.rs: {line}",
                    n + 1
                );
            }
        }
        Ok(())
    }
}
