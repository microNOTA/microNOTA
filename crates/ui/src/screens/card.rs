// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The big card: the dialog's 2 px frame and +4/+4 hard shadow nearly as big as the content box,
//! over the dot backdrop. `SENDING ›` is the first card: when recordings go online and what stops
//! it now, and the outlet's state, from `nota_core::settings::sending` (the page's settings
//! section shows the same text).
//!
//! The memo screen's transcript and summary draw into the same card: [`big_card`] gives
//! the frame and the inner box, [`top_line`] the view's name with `n/m` (the paging slot: the page
//! count of `nota_core::paging` goes in as `Some((page, pages))`), and [`Flow`] lays the lines
//! under it.
//!
//! `big_card` and `big_card_at` (frame, shadow, inner box), `top_line` and `Flow` (the paging slot),
//! `sending` (`SENDING ›`, three pages).

use nota_core::connect::Line;
use nota_core::format::fmt_ratio;
use nota_core::nav::{self, LabelState, Screen};
use nota_core::refresh::Tone;
use nota_core::settings::sending::{
    MOMENTS, NOTHING_STOPS, NOW, OUTLET, PAGES, SENT_FOR, STOPPED_BY,
};
use nota_core::view::SendingView;

use crate::components;
use crate::font::Face;
use crate::scene::{Align, Item, Paint, Scene};
use crate::shell::{self, HeaderRight, Rect};
use crate::strings::Strings;

/// Least backdrop around the big card and its shadow.
const CARD_MARGIN: i32 = 4;
/// Space between the card's blocks (the moments, the rule, the state).
const BLOCK_GAP: i32 = 6;
/// Space between two lines of a block.
const LINE_GAP: i32 = 2;

/// The big card over `backdrop`: the items and the `(x, y, w, h)` inside.
/// The same pixels as `components::dialog_box_at`, drawn with less work: the dots only where
/// they show, the shadow as an L, the frame as four bars and one paper fill (`dialog_box_at` fills
/// the backdrop, the shadow and the card twice, 124 541 span pixels against the card's 113 000
/// ceiling of `tests/render_cost.rs`).
pub fn big_card(backdrop: Rect) -> (Vec<Item>, (i32, i32, i32, i32)) {
    let shadow = components::DIALOG_SHADOW;
    let area = Rect {
        x: backdrop.x + CARD_MARGIN,
        y: backdrop.y + CARD_MARGIN,
        w: backdrop.w - 2 * CARD_MARGIN - shadow,
        h: backdrop.h - 2 * CARD_MARGIN - shadow,
    };
    big_card_at(backdrop, area)
}

/// The big card with its frame at `card` (the shadow lies outside it) over `backdrop`: the hello
/// screen's card is smaller than the content box, so the dots show above and below it.
pub fn big_card_at(backdrop: Rect, card: Rect) -> (Vec<Item>, (i32, i32, i32, i32)) {
    let shadow = components::DIALOG_SHADOW;
    let border = components::DIALOG_BORDER;
    let (x, y, w, h) = (card.x, card.y, card.w, card.h);
    let dots = |x, y, w, h| Item::Rect {
        x,
        y,
        w,
        h,
        paint: Paint::Dots,
        outline: false,
    };
    let ink = |x, y, w, h| Item::Rect {
        x,
        y,
        w,
        h,
        paint: Paint::Ink,
        outline: false,
    };
    let (right, bottom) = (x + w + shadow, y + h + shadow);
    let items = vec![
        dots(backdrop.x, backdrop.y, backdrop.w, y - backdrop.y),
        dots(backdrop.x, bottom, backdrop.w, backdrop.bottom() - bottom),
        dots(backdrop.x, y, x - backdrop.x, bottom - y),
        dots(right, y, backdrop.right() - right, bottom - y),
        dots(x + w, y, shadow, shadow),
        dots(x, y + h, shadow, shadow),
        ink(x + w, y + shadow, shadow, h),
        ink(x + shadow, y + h, w, shadow),
        Item::Rect {
            x: x + border,
            y: y + border,
            w: w - 2 * border,
            h: h - 2 * border,
            paint: Paint::Paper,
            outline: false,
        },
        ink(x, y, w, border),
        ink(x, y + h - border, w, border),
        ink(x, y + border, border, h - 2 * border),
        ink(x + w - border, y + border, border, h - 2 * border),
    ];
    (items, components::dialog_inner_of((x, y, w, h)))
}

/// The card's top line: the view's name in LABEL on the left and, for a card of several pages,
/// `page/pages` (1-based) on the right.
pub fn top_line(inner: (i32, i32, i32, i32), name: &str, page: Option<(u32, u32)>) -> Vec<Item> {
    let (x, y, w, _) = inner;
    let mut items = vec![Item::line(x, y, w, Align::Left, Face::Label, name, false)];
    if let Some((page, pages)) = page.filter(|(_, pages)| *pages > 1) {
        let ratio = fmt_ratio(page, pages);
        items.push(Item::line(
            x,
            y,
            w,
            Align::Right,
            Face::Label,
            &ratio,
            false,
        ));
    }
    items
}

/// Lines laid under each other inside the card's inner box.
pub struct Flow {
    x: i32,
    y: i32,
    w: i32,
    bottom: i32,
}

impl Flow {
    pub fn new(inner: (i32, i32, i32, i32)) -> Flow {
        Flow {
            x: inner.0,
            y: inner.1,
            w: inner.2,
            bottom: inner.1 + inner.3,
        }
    }

    /// The card's top line (see [`top_line`]) and the line gap under it.
    pub fn top(&mut self, scene: &mut Scene, name: &str, page: Option<(u32, u32)>) {
        let inner = (self.x, self.y, self.w, self.bottom - self.y);
        scene.extend(top_line(inner, name, page));
        self.y += Face::Label.metrics().line_height + LINE_GAP;
    }

    /// The box the lines lie in: (x, y, w, h) as given to [`Flow::new`].
    pub fn inner(&self) -> (i32, i32, i32, i32) {
        (self.x, self.y, self.w, self.bottom - self.y)
    }

    /// Where the next line starts.
    pub fn at(&self) -> (i32, i32) {
        (self.x, self.y)
    }

    /// The lines' width.
    pub fn width(&self) -> i32 {
        self.w
    }

    /// A line of `face` left empty, then the line gap.
    pub fn skip(&mut self, face: Face) {
        self.y += face.metrics().line_height + LINE_GAP;
    }

    /// Where [`Flow::foot`] puts its line `up` lines above the last: (x, y).
    pub fn foot_at(&self, up: usize) -> (i32, i32) {
        let h = Face::Label.metrics().line_height;
        (self.x, self.bottom - h - up as i32 * (h + LINE_GAP))
    }

    /// One line of `face`, then the line gap.
    pub fn line(&mut self, scene: &mut Scene, face: Face, text: &str) {
        let h = face.metrics().line_height;
        scene.push(Item::line(
            self.x,
            self.y,
            self.w,
            Align::Left,
            face,
            text,
            false,
        ));
        self.y += h + LINE_GAP;
    }

    /// `left` and `right` on one line of `face`, at the box's two edges, then the line gap
    /// (the `COSTS ›` card's rows).
    pub fn pair(&mut self, scene: &mut Scene, face: Face, left: &str, right: &str) {
        let h = face.metrics().line_height;
        scene.push(Item::line(
            self.x,
            self.y,
            self.w,
            Align::Left,
            face,
            left,
            false,
        ));
        scene.push(Item::line(
            self.x,
            self.y,
            self.w,
            Align::Right,
            face,
            right,
            false,
        ));
        self.y += h + LINE_GAP;
    }

    /// A LABEL `head` on the left on the baseline of `right` in `face` on the right, then the line
    /// gap: a block's heading with its sum.
    pub fn headed(&mut self, scene: &mut Scene, head: &str, face: Face, right: &str) {
        let drop = face.metrics().ascent - Face::Label.metrics().ascent;
        scene.push(Item::line(
            self.x,
            self.y + drop,
            self.w,
            Align::Left,
            Face::Label,
            head,
            false,
        ));
        scene.push(Item::line(
            self.x,
            self.y,
            self.w,
            Align::Right,
            face,
            right,
            false,
        ));
        self.y += face.metrics().line_height + LINE_GAP;
    }

    /// A LABEL line `up` lines above the box's last one, whatever the lines before it took.
    pub fn foot(&self, scene: &mut Scene, text: &str, up: usize) {
        let h = Face::Label.metrics().line_height;
        let y = self.bottom - h - up as i32 * (h + LINE_GAP);
        scene.push(Item::line(
            self.x,
            y,
            self.w,
            Align::Left,
            Face::Label,
            text,
            false,
        ));
    }

    /// The dotted rule between two blocks, with the space around it.
    pub fn rule(&mut self, scene: &mut Scene) {
        self.y += BLOCK_GAP - LINE_GAP;
        scene.push(Item::Rule {
            x: self.x,
            y: self.y,
            w: self.w,
            thickness: 1,
            dotted: true,
        });
        self.y += 1 + BLOCK_GAP;
    }

    /// How many lines of `face` still fit.
    pub fn room(&self, face: Face) -> usize {
        let pitch = face.metrics().line_height + LINE_GAP;
        usize::try_from((self.bottom - self.y + LINE_GAP) / pitch).unwrap_or(0)
    }
}

/// `SENDING ›`'s card over Settings: three pages. The first says when recordings go online, then
/// what stops it now; the second the outlet's state and its one note; the third each
/// connection's read, problem and counts. B short walks to the next page and A short back (the
/// labels say where each acts), A long closes the card, and the rail is the slim one. More lines
/// than a page holds end in `+ n more`.
pub fn sending(view: &SendingView, strings: &Strings) -> Scene {
    let mut scene = Scene::new(Tone::Light);
    let page = view.page.min(PAGES - 1);
    let state = LabelState {
        card: Some((page, PAGES)),
        ..LabelState::default()
    };
    let labels = nav::labels(&Screen::Sending, &state);
    let right = HeaderRight {
        context: strings.setting_sending,
        battery: shell::battery_step(&view.battery),
        glyph: view.glyph,
        ..HeaderRight::default()
    };
    scene.extend(shell::frame(&labels, view.rail, &right, strings));
    let (card, inner) = big_card(shell::content_box(view.rail));
    scene.extend(card);

    let mut flow = Flow::new(inner);
    let ratio = Some((page as u32 + 1, PAGES as u32));
    if page == 0 {
        transcription_page(&mut scene, &mut flow, view, ratio, strings);
    } else if page == 1 {
        outlet_page(&mut scene, &mut flow, view, ratio);
    } else {
        connections_page(&mut scene, &mut flow, view, ratio, strings);
    }
    scene
}

/// Page 1: the three moments, then what stops sending now.
fn transcription_page(
    scene: &mut Scene,
    flow: &mut Flow,
    view: &SendingView,
    ratio: Option<(u32, u32)>,
    strings: &Strings,
) {
    flow.top(scene, SENT_FOR, ratio);
    for moment in MOMENTS {
        flow.line(scene, Face::Body, moment);
    }
    flow.rule(scene);
    if view.stops.is_empty() {
        flow.line(scene, Face::Label, NOW);
        flow.line(scene, Face::Body, NOTHING_STOPS);
        return;
    }
    flow.line(scene, Face::Label, STOPPED_BY);
    let lines = view.stops.lines();
    let room = flow.room(Face::Body);
    let shown = if lines.len() > room {
        room.saturating_sub(1)
    } else {
        lines.len()
    };
    for text in &lines[..shown] {
        flow.line(scene, Face::Body, text);
    }
    if shown < lines.len() {
        let more = strings.fmt_more_lines(lines.len() - shown);
        flow.line(scene, Face::Body, &more);
    }
}

/// Page 2: the outlet's state in BODY, then (under the rule) the note's heading and lines.
fn outlet_page(scene: &mut Scene, flow: &mut Flow, view: &SendingView, ratio: Option<(u32, u32)>) {
    flow.top(scene, OUTLET, ratio);
    flow.line(scene, Face::Body, &view.outlet.state());
    let Some(note) = view.outlet.note() else {
        return;
    };
    flow.rule(scene);
    flow.line(scene, Face::Label, note.head);
    for text in &note.lines {
        flow.line(scene, Face::Body, text);
    }
}

/// Page 3: per connection, under a dotted rule, the row and its provider in LABEL, the read or the
/// cause in BODY, then LABEL lines for what waits, what is not synced, what is left out and what
/// to do.
fn connections_page(
    scene: &mut Scene,
    flow: &mut Flow,
    view: &SendingView,
    ratio: Option<(u32, u32)>,
    strings: &Strings,
) {
    flow.top(scene, strings.conn_page, ratio);
    for conn in &view.conns {
        flow.rule(scene);
        let provider = match conn.status.line {
            Line::NotConnected => None,
            _ => conn.kind,
        };
        let provider = provider.map_or_else(String::new, |kind| strings.conn_kind(kind).to_owned());
        flow.pair(scene, Face::Label, strings.conn_slot(conn.slot), &provider);
        let (state, note) = match conn.status.line {
            Line::NotConnected => (
                strings.conn_not_connected.to_owned(),
                strings.conn_connect_on_page.to_owned(),
            ),
            Line::Problem { cause, waiting } => (
                strings.conn_cause(conn.slot, cause).to_owned(),
                strings.fmt_conn_fix(waiting),
            ),
            Line::Connected { waiting, .. } => (
                strings.fmt_conn_read(conn.read),
                strings.fmt_conn_counts(waiting, conn.status.not_synced),
            ),
        };
        flow.line(scene, Face::Body, &state);
        flow.line(scene, Face::Label, &note);
        if conn.status.full > 0 {
            flow.line(
                scene,
                Face::Label,
                &strings.fmt_conn_full(conn.slot, conn.status.full),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used)]

    use nota_core::connect::{
        Kind, Line as ConnLine, Problem as ConnProblem, Slot, Status as ConnStatus,
    };
    use nota_core::nav::Rail;
    use nota_core::outlet::answer::{Class, Problem as Refusal};
    use nota_core::outlet::state::{Line, Note, Status};
    use nota_core::settings::sending::{ConnCard, Day, Hm, OutletCard, Stamp, Stop, Stops};
    use nota_core::transcribe::answer::Problem;
    use nota_core::UnixSecs;
    use nota_core::{BatteryReading, Frame, Theme};

    use super::*;
    use crate::draw::Renderer;
    use crate::font;
    use crate::strings::EN;
    use crate::SceneRenderer;

    fn frame_of(items: Vec<Item>) -> Frame {
        let mut scene = Scene::new(Tone::Light);
        scene.extend(items);
        Renderer::new(Theme::NORMAL)
            .render(&scene)
            .expect("renders")
    }

    fn view(stops: &[Stop]) -> SendingView {
        let mut list = Stops::none();
        for stop in stops {
            list.push(*stop);
        }
        SendingView {
            conns: nota_core::settings::sending::ConnCard::NONE,
            stops: list,
            outlet: OutletCard {
                status: Status {
                    line: Line::Idle,
                    note: Note::None,
                },
                stamp: None,
            },
            page: 0,
            battery: BatteryReading::new(3900, 82).unwrap_or_else(BatteryReading::none),
            rail: Rail::Slim,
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

    /// The big card draws the pixels of `components::dialog_box_at` at the same place.
    #[test]
    fn the_big_card_is_the_dialog_box_nearly_full_size() {
        for rail in [Rail::Slim, Rail::Expanded] {
            let backdrop = shell::content_box(rail);
            let (items, inner) = big_card(backdrop);
            let (x, y, w, h) = (inner.0 - 10, inner.1 - 10, inner.2 + 20, inner.3 + 20);
            let b = (backdrop.x, backdrop.y, backdrop.w, backdrop.h);
            let dialog = components::dialog_box_at((x, y, w, h), b);
            assert!(frame_of(items) == frame_of(dialog), "rail {rail:?}");
        }
    }

    #[test]
    fn the_top_line_has_the_ratio_only_for_several_pages() {
        let inner = big_card(shell::content_box(Rail::Expanded)).1;
        assert_eq!(top_line(inner, "TRANSCRIPT", None).len(), 1);
        assert_eq!(top_line(inner, "TRANSCRIPT", Some((1, 1))).len(), 1);
        let two = top_line(inner, "TRANSCRIPT", Some((2, 5)));
        assert_eq!(two.len(), 2);
        assert!(matches!(&two[1], Item::Text { text, .. } if text == "2/5"));
    }

    #[test]
    fn nothing_stopping_says_so_under_the_three_moments() {
        let scene = sending(&view(&[]), &EN);
        let mut shown = texts(&scene);
        shown.retain(|t| t != "1/3");
        let words = [
            "SENT FOR TRANSCRIPTION",
            "After a recording",
            "At a wake with memos",
            "In web mode at home",
            "NOW",
            "Nothing stops it.",
        ];
        assert_eq!(shown[shown.len() - words.len()..], words);
    }

    #[test]
    fn the_header_names_the_card_and_the_rail_is_slim() {
        let scene = sending(&view(&[Stop::Saver(20)]), &EN);
        assert!(texts(&scene).iter().any(|t| t == "SENDING"));
        assert!(!texts(&scene).iter().any(|t| t.contains("SETTINGS")));
        let labels = nav::labels(&Screen::Sending, &LabelState::default());
        assert!(!labels.has_b() && nav::a_long_is_back(&Screen::Sending, &LabelState::default()));
    }

    #[test]
    fn every_reason_the_card_can_name_is_drawn_or_counted() {
        let all = [
            Stop::TranscribeOff,
            Stop::NoKey,
            Stop::Problem(Problem::KeyRejected),
            Stop::NoNetwork,
            Stop::BatteryLow,
            Stop::Saver(10),
            Stop::Cooldown(Some(Hm {
                hour: 14,
                minute: 47,
            })),
        ];
        let scene = sending(&view(&all), &EN);
        let shown = texts(&scene);
        let lines = view(&all).stops.lines();
        let more = shown.last().expect("text");
        let hidden: usize = more
            .strip_prefix("+ ")
            .and_then(|rest| rest.strip_suffix(" more"))
            .and_then(|count| count.parse().ok())
            .expect("the last line counts what is left out");
        let drawn = shown.iter().filter(|t| lines.contains(t)).count();
        assert_eq!(
            drawn + hidden,
            lines.len(),
            "every line is drawn or counted"
        );
        assert!(hidden > 0 && drawn >= 2);
        for text in ["TRANSCRIBE is off", "No API key"] {
            assert!(shown.iter().any(|t| t == text), "{text}");
        }
        // nothing is drawn below the card's frame
        let (_, inner) = big_card(shell::content_box(Rail::Slim));
        for item in &scene.items {
            if let Item::Text { y, face, .. } = item {
                assert!(
                    *y + face.metrics().line_height <= inner.1 + inner.3,
                    "{item:?}"
                );
            }
        }
    }

    #[test]
    fn three_reasons_all_fit_without_a_count() {
        let scene = sending(
            &view(&[Stop::TranscribeOff, Stop::NoKey, Stop::NoNetwork]),
            &EN,
        );
        assert!(!texts(&scene).iter().any(|t| t.starts_with('+')));
    }

    #[test]
    fn the_card_text_is_the_core_text() {
        let stops = [Stop::BatteryLow, Stop::Saver(20)];
        let view = view(&stops);
        let shown = texts(&sending(&view, &EN));
        let lines = view.stops.lines();
        assert!(shown.ends_with(&lines));
    }

    fn on_page_2(status: Status, stamp: Option<Stamp>) -> SendingView {
        SendingView {
            conns: nota_core::settings::sending::ConnCard::NONE,
            outlet: OutletCard { status, stamp },
            page: 1,
            ..view(&[])
        }
    }

    fn status(line: Line, note: Note) -> Status {
        Status { line, note }
    }

    #[test]
    fn the_second_page_is_the_outlets_with_its_own_rail() {
        let problem = status(Line::Waiting(12), Note::Problem(Refusal::Token));
        let scene = sending(&on_page_2(problem, None), &EN);
        let shown = texts(&scene);
        let words = [
            "OUTLET",
            "2/3",
            "On, 12 waiting",
            "STOPPED BY",
            "Token refused",
            "Test it on the page",
        ];
        assert_eq!(shown[shown.len() - words.len()..], words);
        assert!(!shown.iter().any(|t| t == "SENT FOR TRANSCRIPTION"));
        assert!(shown.iter().any(|t| t == "UP"));
    }

    #[test]
    fn the_first_page_says_one_of_three_and_has_no_up() {
        let shown = texts(&sending(&view(&[]), &EN));
        assert!(shown.iter().any(|t| t == "1/3"));
        assert!(!shown.iter().any(|t| t == "UP"));
    }

    #[test]
    fn a_page_past_the_last_is_the_last() {
        let view = SendingView {
            conns: nota_core::settings::sending::ConnCard::NONE,
            page: 9,
            ..view(&[])
        };
        let shown = texts(&sending(&view, &EN));
        assert!(shown.iter().any(|t| t == "3/3"));
        assert!(shown.iter().any(|t| t == "CONNECTIONS"));
    }

    fn on_page_3(conns: [ConnCard; 2]) -> SendingView {
        SendingView {
            conns,
            page: 2,
            ..view(&[])
        }
    }

    fn conn(slot: Slot, kind: Option<Kind>, line: ConnLine) -> ConnCard {
        ConnCard {
            slot,
            kind,
            status: ConnStatus {
                line,
                full: 0,
                not_synced: 0,
            },
            read: None,
        }
    }

    #[test]
    fn the_third_page_names_each_row_its_provider_and_what_is_left_to_do() {
        let none = texts(&sending(&on_page_3(ConnCard::NONE), &EN));
        let words = [
            "CONNECTIONS",
            "3/3",
            "CALENDAR",
            "",
            "Not connected",
            "CONNECT ON THE PAGE",
            "TASKS",
            "",
            "Not connected",
            "CONNECT ON THE PAGE",
        ];
        assert_eq!(none[none.len() - words.len()..], words);

        let connected = ConnLine::Connected {
            last_read: None,
            waiting: 2,
        };
        let held = ConnLine::Problem {
            cause: ConnProblem::Gone,
            waiting: 5,
        };
        let mut cal = conn(Slot::Cal, Some(Kind::Google), connected);
        cal.read = Some(Stamp {
            day: Day::Yesterday,
            at: Hm { hour: 9, minute: 5 },
        });
        cal.status.not_synced = 3;
        cal.status.full = 40;
        let task = conn(Slot::Task, Some(Kind::CalDav), held);
        let shown = texts(&sending(&on_page_3([cal, task]), &EN));
        let words = [
            "CALENDAR",
            "GOOGLE",
            "Read yesterday 09:05",
            "2 WAITING · 3 NOT SYNCED",
            "FULL: 40 EVENTS LEFT OUT",
            "TASKS",
            "CALDAV",
            "List gone",
            "5 WAITING · FIX ON THE PAGE",
        ];
        assert_eq!(shown[shown.len() - words.len()..], words);
    }

    #[test]
    fn the_third_page_has_a_back_and_an_up_label_and_no_down() {
        let shown = texts(&sending(&on_page_3(ConnCard::NONE), &EN));
        assert!(shown.iter().any(|t| t == "UP"));
        assert!(!shown.iter().any(|t| t == "DOWN"));
    }

    /// Every state of both rows, the worst with the room all four lines take, stays inside the card.
    #[test]
    fn every_connection_state_fits_the_card() {
        let (_, inner) = big_card(shell::content_box(Rail::Slim));
        let width = inner.2;
        let problems = [
            ConnProblem::Revoked,
            ConnProblem::Password,
            ConnProblem::Server,
            ConnProblem::Certificate,
            ConnProblem::Gone,
            ConnProblem::Permission,
        ];
        let mut lines = vec![
            ConnLine::NotConnected,
            ConnLine::Connected {
                last_read: None,
                waiting: 999,
            },
        ];
        lines.extend(problems.map(|cause| ConnLine::Problem {
            cause,
            waiting: 999,
        }));
        for kind in [Kind::CalDav, Kind::Microsoft, Kind::Google] {
            for line in &lines {
                let mut cal = conn(Slot::Cal, Some(kind), *line);
                let mut task = conn(Slot::Task, Some(kind), *line);
                for row in [&mut cal, &mut task] {
                    row.status.full = 999;
                    row.status.not_synced = 999;
                    row.read = Some(Stamp {
                        day: Day::On { day: 28, month: 12 },
                        at: Hm {
                            hour: 14,
                            minute: 32,
                        },
                    });
                }
                check_inside(&sending(&on_page_3([cal, task]), &EN), inner, width);
            }
        }
    }

    /// Every state of page 2 stays inside the card's frame and inside its width.
    #[test]
    fn every_outlet_state_fits_the_card() {
        let at = |day| {
            Some(Stamp {
                day,
                at: Hm {
                    hour: 14,
                    minute: 32,
                },
            })
        };
        let last = |class| Note::Last {
            at: UnixSecs::new(0),
            class,
        };
        let mut states = vec![
            status(Line::Off, Note::None),
            status(Line::Waiting(999), Note::Gap(Some(9_999))),
            status(Line::Waiting(12), Note::Gap(None)),
        ];
        for problem in Refusal::ALL {
            states.push(status(Line::Waiting(12), Note::Problem(problem)));
        }
        let (_, inner) = big_card(shell::content_box(Rail::Slim));
        let width = inner.2;
        let days = [Day::Today, Day::Yesterday, Day::On { day: 28, month: 12 }];
        for class in [
            Class::Delivered,
            Class::TryAgain,
            Class::Problem(Refusal::Token),
        ] {
            states.push(status(Line::Waiting(12), last(class)));
            for day in days {
                let scene = sending(
                    &on_page_2(status(Line::Waiting(12), last(class)), at(day)),
                    &EN,
                );
                check_inside(&scene, inner, width);
            }
        }
        for state in states {
            check_inside(&sending(&on_page_2(state, None), &EN), inner, width);
        }
    }

    fn check_inside(scene: &Scene, inner: (i32, i32, i32, i32), width: i32) {
        for item in &scene.items {
            if let Item::Text { y, face, text, .. } = item {
                if *y >= inner.1 {
                    let bottom = *y + face.metrics().line_height;
                    assert!(bottom <= inner.1 + inner.3, "{text}");
                    assert!(font::measure(*face, text) <= width, "{text}");
                }
            }
        }
    }
}
