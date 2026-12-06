// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)]

//! The desktop runner's server: a fixture's Home is fetched
//! over HTTP as a BMP and compared, pixel for pixel, with the golden of the same screen (`memos`:
//! `home_no_stats`; `sample`, which has the agenda: `home`). The BMP is decoded
//! here by its own reader, so the writer is not tested against itself. The keys are driven over
//! HTTP with browser times of the test's choosing and compared with a second device that the sim's
//! scripted buttons drive (the gestures are the app's own: only the time mapping is the runner's).

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::thread;

use nota_core::frame::{HEIGHT, WIDTH};
use nota_core::params::{ToneKind, P_CHORD, P_HOLD};
use nota_core::{Button, Screen, UnixSecs};
use nota_sim::{ms, Script, World};
use nota_ui_snapshots::desk::{bind, bmp, serve, world_for, Desk, SCALE};

/// Starts a runner on a free loopback port and returns the address to talk to.
fn start(fixture: &str) -> String {
    start_with(world_for(fixture).expect("a fixture")).0
}

/// As `start` for a world of the test's own; the desk is returned to look inside.
fn start_with(world: World) -> (String, Arc<Mutex<Desk>>) {
    let listener = bind(0).expect("a free loopback port");
    let addr = listener.local_addr().expect("the bound address");
    assert!(
        addr.ip().is_loopback(),
        "the runner must listen on loopback only: {addr}"
    );
    let desk = Arc::new(Mutex::new(Desk::new(world)));
    let served = Arc::clone(&desk);
    thread::spawn(move || serve(listener, served));
    (addr.to_string(), desk)
}

/// The status line, the headers and the body of the answer to `request`.
fn fetch(addr: &str, request: &str) -> (String, String, Vec<u8>) {
    let mut stream = TcpStream::connect(addr).expect("connect");
    stream.write_all(request.as_bytes()).expect("send");
    let mut answer = Vec::new();
    stream.read_to_end(&mut answer).expect("read");
    let split = answer
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("the end of the headers");
    let head = String::from_utf8(answer[..split].to_vec()).expect("text headers");
    let (status, headers) = head.split_once("\r\n").unwrap_or((&head, ""));
    (
        status.to_string(),
        headers.to_string(),
        answer[split + 4..].to_vec(),
    )
}

fn get(addr: &str, path: &str) -> (String, String, Vec<u8>) {
    fetch(
        addr,
        &format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\n\r\n"),
    )
}

fn le(bytes: &[u8], at: usize, len: usize) -> usize {
    bytes[at..at + len]
        .iter()
        .rev()
        .fold(0, |acc, b| acc << 8 | usize::from(*b))
}

/// A 1-bit, two-colour, bottom-up BMP as rows of `true` = white, top row first.
fn decode_bmp(bytes: &[u8]) -> Vec<Vec<bool>> {
    assert_eq!(&bytes[..2], b"BM");
    assert_eq!(le(bytes, 2, 4), bytes.len(), "the file size field");
    let (offset, width, height) = (le(bytes, 10, 4), le(bytes, 18, 4), le(bytes, 22, 4));
    assert_eq!(le(bytes, 26, 2), 1, "one plane");
    assert_eq!(le(bytes, 28, 2), 1, "one bit per pixel");
    assert_eq!(le(bytes, 30, 4), 0, "no compression");
    assert_eq!(le(bytes, 46, 4), 2, "two colours");
    assert_eq!(bytes[54..58], [0, 0, 0, 0], "colour 0 is black");
    assert_eq!(bytes[58..62], [0xFF, 0xFF, 0xFF, 0], "colour 1 is white");
    let stride = width.div_ceil(32) * 4;
    assert_eq!(bytes.len(), offset + stride * height);
    let mut rows: Vec<Vec<bool>> = (0..height)
        .map(|n| {
            let row = &bytes[offset + n * stride..][..stride];
            (0..width)
                .map(|x| row[x / 8] & (0x80 >> (x % 8)) != 0)
                .collect()
        })
        .collect();
    rows.reverse();
    rows
}

/// The golden's pixels, top row first, `true` = white.
fn golden(name: &str) -> Vec<Vec<bool>> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("golden")
        .join(format!("{name}.png"));
    let mut reader = png::Decoder::new(std::io::Cursor::new(std::fs::read(path).expect("golden")))
        .read_info()
        .expect("a PNG");
    let mut buffer = vec![0; reader.output_buffer_size().expect("a size")];
    reader.next_frame(&mut buffer).expect("pixels");
    let stride = WIDTH / 8;
    (0..HEIGHT)
        .map(|y| {
            (0..WIDTH)
                .map(|x| buffer[y * stride + x / 8] & (0x80 >> (x % 8)) != 0)
                .collect()
        })
        .collect()
}

#[test]
fn the_memos_device_home_arrives_as_the_golden_enlarged() {
    let addr = start("memos");
    let (status, headers, body) = get(&addr, "/panel.bmp");
    assert_eq!(status, "HTTP/1.1 200 OK");
    assert!(headers.contains("Content-Type: image/bmp"), "{headers}");
    assert!(
        headers.contains(&format!("Content-Length: {}", body.len())),
        "{headers}"
    );
    let picture = decode_bmp(&body);
    assert_eq!(
        (picture.len(), picture[0].len()),
        (HEIGHT * SCALE, WIDTH * SCALE)
    );
    assert_eq!(
        differing(&picture, "home_no_stats"),
        0,
        "pixels that differ from golden/home_no_stats.png"
    );
}

/// How many pixels of the enlarged picture differ from the golden's (the golden enlarged).
fn differing(picture: &[Vec<bool>], name: &str) -> usize {
    let expected = golden(name);
    picture
        .iter()
        .enumerate()
        .map(|(y, row)| {
            row.iter()
                .enumerate()
                .filter(|(x, white)| **white != expected[y / SCALE][x / SCALE])
                .count()
        })
        .sum()
}

#[test]
fn the_page_shows_the_picture_and_nothing_else_is_served() {
    let addr = start("sample");
    let (status, headers, body) = get(&addr, "/");
    assert_eq!(status, "HTTP/1.1 200 OK");
    assert!(headers.contains("text/html"), "{headers}");
    assert!(String::from_utf8(body)
        .expect("text")
        .contains("src=\"/panel.bmp\""));
    assert!(
        get(&addr, "/panel.bmp?t=1").0.ends_with("200 OK"),
        "a query is ignored"
    );
    assert!(get(&addr, "/other").0.ends_with("404 Not Found"));
    let (status, ..) = fetch(
        &addr,
        "POST /panel.bmp HTTP/1.1\r\nContent-Length: 0\r\n\r\n",
    );
    assert!(status.ends_with("405 Method Not Allowed"), "{status}");
}

#[test]
fn an_unknown_fixture_is_none() {
    assert!(world_for("nothing").is_none());
}

// --- the keys ----------------------------------------------------------------------------------

fn post(addr: &str, path: &str) -> (String, String) {
    let (status, _, body) = fetch(
        addr,
        &format!("POST {path} HTTP/1.1\r\nHost: {addr}\r\nContent-Length: 0\r\n\r\n"),
    );
    (status, String::from_utf8(body).expect("text"))
}

fn key(addr: &str, key: char, edge: &str, t: u64) -> String {
    let (status, body) = post(addr, &format!("/key/{key}/{edge}?t={t}"));
    assert_eq!(status, "HTTP/1.1 200 OK", "{body}");
    body
}

fn tick(addr: &str, t: u64) {
    let (status, body) = post(addr, &format!("/tick?t={t}"));
    assert_eq!(status, "HTTP/1.1 200 OK", "{body}");
}

fn screen(desk: &Mutex<Desk>) -> Screen {
    desk.lock().expect("desk").world().app.screen()
}

fn picture(addr: &str) -> Vec<u8> {
    get(addr, "/panel.bmp").2
}

/// The picture and screen of a second sample device that the sim's scripted buttons drive for
/// `total` milliseconds: what the keys over HTTP must come to.
fn reference(script: &Script, total: u64) -> (Vec<u8>, Screen) {
    let mut world = world_for("sample").expect("a fixture");
    world.play(script);
    world.run_for(ms(total));
    let desk = Desk::new(world);
    (bmp(desk.frame(), SCALE), desk.world().app.screen())
}

#[test]
fn a_short_b_is_down_and_arrives_as_the_scripted_short() {
    let (addr, desk) = start_with(world_for("sample").expect("a fixture"));
    let home = picture(&addr);
    tick(&addr, 1_000);
    key(&addr, 'b', "down", 1_000);
    key(&addr, 'b', "up", 1_100);
    tick(&addr, 3_000);
    let (expected, expected_screen) = reference(&Script::new().press(Button::B, ms(100)), 2_000);
    assert_eq!(screen(&desk), expected_screen);
    assert_ne!(expected_screen, Screen::Home, "a short B must do something");
    assert!(
        picture(&addr) == expected,
        "the picture of the scripted short B"
    );
    assert!(picture(&addr) != home);
}

#[test]
fn a_long_b_acts_while_the_key_is_still_down_and_a_hold_just_short_of_it_is_a_short() {
    let hold = P_HOLD.get();
    let (addr, desk) = start_with(world_for("sample").expect("a fixture"));
    tick(&addr, 1_000);
    key(&addr, 'b', "down", 1_000);
    tick(&addr, 1_000 + hold - 50);
    assert_eq!(screen(&desk), Screen::Home, "not yet long");
    tick(&addr, 1_000 + hold + 50);
    assert_eq!(screen(&desk), Screen::Menu, "a long press acts at its time");
    key(&addr, 'b', "up", 1_000 + hold + 300);
    tick(&addr, 4_000);
    let script = Script::new().press(Button::B, ms(hold + 300));
    let (expected, expected_screen) = reference(&script, 3_000);
    assert_eq!(expected_screen, Screen::Menu);
    assert_eq!(screen(&desk), expected_screen);
    assert!(
        picture(&addr) == expected,
        "the picture of the scripted long B"
    );

    let (addr, desk) = start_with(world_for("sample").expect("a fixture"));
    tick(&addr, 1_000);
    key(&addr, 'b', "down", 1_000);
    key(&addr, 'b', "up", 1_000 + hold - 30);
    tick(&addr, 4_000);
    assert_ne!(
        screen(&desk),
        Screen::Menu,
        "the long-press time minus 30 ms is a short"
    );
    assert_ne!(screen(&desk), Screen::Home);
}

#[test]
fn a_and_b_within_the_chord_window_are_a_chord_and_later_they_are_not() {
    let (addr, desk) = start_with(world_for("sample").expect("a fixture"));
    tick(&addr, 1_000);
    key(&addr, 'a', "down", 1_000);
    key(&addr, 'b', "down", 1_000 + P_CHORD.get() - 20);
    key(&addr, 'a', "up", 1_150);
    key(&addr, 'b', "up", 1_160);
    tick(&addr, 3_000);
    let script = Script::new()
        .down(Button::A)
        .wait(ms(P_CHORD.get() - 20))
        .down(Button::B)
        .wait(ms(90))
        .up(Button::A)
        .wait(ms(10))
        .up(Button::B);
    let (expected, expected_screen) = reference(&script, 2_000);
    assert_eq!(screen(&desk), expected_screen);
    assert_eq!(
        expected_screen,
        Screen::Joining,
        "a short chord on Home is web mode"
    );
    assert!(
        picture(&addr) == expected,
        "the picture of the scripted chord"
    );

    let (addr, desk) = start_with(world_for("sample").expect("a fixture"));
    tick(&addr, 1_000);
    key(&addr, 'a', "down", 1_000);
    key(&addr, 'b', "down", 1_000 + P_CHORD.get() + 60);
    key(&addr, 'a', "up", 1_300);
    key(&addr, 'b', "up", 1_310);
    tick(&addr, 3_000);
    assert_ne!(screen(&desk), Screen::Joining, "too far apart for a chord");
}

#[test]
fn a_long_a_starts_a_recording_and_a_long_chord_opens_settings() {
    let hold = P_HOLD.get();
    let (addr, desk) = start_with(world_for("sample").expect("a fixture"));
    tick(&addr, 1_000);
    key(&addr, 'a', "down", 1_000);
    key(&addr, 'a', "up", 1_000 + hold + 100);
    tick(&addr, 3_000);
    assert_eq!(screen(&desk), Screen::Recording);

    let (addr, desk) = start_with(world_for("sample").expect("a fixture"));
    tick(&addr, 1_000);
    key(&addr, 'a', "down", 1_000);
    key(&addr, 'b', "down", 1_030);
    tick(&addr, 1_030 + hold + 50);
    key(&addr, 'b', "up", 1_030 + hold + 100);
    key(&addr, 'a', "up", 1_030 + hold + 110);
    tick(&addr, 3_000);
    assert!(matches!(screen(&desk), Screen::Settings(_)));
}

#[test]
fn edges_that_change_nothing_are_ignored_and_bad_requests_are_refused() {
    let addr = start("sample");
    tick(&addr, 1_000);
    assert!(
        key(&addr, 'a', "up", 1_010).contains("ignored"),
        "a release of a key that is up"
    );
    assert!(!key(&addr, 'a', "down", 1_020).contains("ignored"));
    assert!(
        key(&addr, 'a', "down", 1_030).contains("ignored"),
        "auto-repeat"
    );
    assert!(!key(&addr, 'a', "up", 1_100).contains("ignored"));
    assert!(
        post(&addr, "/key/a/down").0.ends_with("400 Bad Request"),
        "no time"
    );
    assert!(post(&addr, "/key/a/down?t=soon")
        .0
        .ends_with("400 Bad Request"));
    assert!(post(&addr, "/key/a/down?t=-5")
        .0
        .ends_with("400 Bad Request"));
    assert!(post(&addr, "/key/c/down?t=5").0.ends_with("404 Not Found"));
    assert!(get(&addr, "/key/a/down?t=5")
        .0
        .ends_with("405 Method Not Allowed"));
    assert!(get(&addr, "/next").0.ends_with("405 Method Not Allowed"));
    assert!(get(&addr, "/tick?t=5")
        .0
        .ends_with("405 Method Not Allowed"));
}

#[test]
fn the_page_posts_the_browsers_time_with_every_key_and_a_tick() {
    let addr = start("sample");
    let page = String::from_utf8(get(&addr, "/").2).expect("text");
    for needle in ["e.timeStamp", "/key/", "/tick?t=", "/next", "e.repeat"] {
        assert!(page.contains(needle), "the page script lacks {needle}");
    }
}

/// Presses `n` until the device sleeps; the answers.
fn n_until_nothing(addr: &str) -> Vec<String> {
    let mut answers = Vec::new();
    for _ in 0..12 {
        let (status, body) = post(addr, "/next");
        assert_eq!(status, "HTTP/1.1 200 OK", "{body}");
        let done = body.contains("nothing to wait for");
        answers.push(body);
        if done {
            return answers;
        }
    }
    panic!("n never ran out of deadlines: {answers:?}");
}

#[test]
fn n_runs_to_the_next_deadline_until_the_device_sleeps_and_a_wakes_it() {
    let (addr, desk) = start_with(world_for("memos").expect("a fixture"));
    let answers = n_until_nothing(&addr);
    assert!(answers[0].contains("moved"), "{answers:?}");
    assert_eq!(screen(&desk), Screen::Standby);
    assert_eq!(desk.lock().expect("desk").world().sleeps.len(), 1);
    assert_eq!(
        n_until_nothing(&addr).len(),
        1,
        "asleep with no alarm: nothing to wait for"
    );

    assert!(
        key(&addr, 'b', "down", 10).contains("ignored"),
        "only A wakes"
    );
    assert!(key(&addr, 'a', "down", 20).contains("woken"));
    assert_eq!(screen(&desk), Screen::Boot);
    key(&addr, 'a', "up", 700);
    tick(&addr, 2_700);
    assert_eq!(
        screen(&desk),
        Screen::Home,
        "the wake press does nothing by itself"
    );
    assert!(desk.lock().expect("desk").world().sleeps.is_empty());
}

#[test]
fn n_wakes_a_sleeping_device_by_the_clock_chips_alarm() {
    // the app clears the chip's alarm when it sleeps with nothing due: this one is set afterwards,
    // as a reminder's would have been (the agenda fixture and the reminder's alert are drawn elsewhere)
    let mut world = world_for("sample").expect("a fixture");
    world.run_for(ms(25_000));
    assert_eq!(world.sleeps.len(), 1);
    world.alarm = Some(UnixSecs::new(1_792_000_000));
    let (addr, desk) = start_with(world);
    let (status, body) = post(&addr, "/next");
    assert_eq!(status, "HTTP/1.1 200 OK");
    assert!(body.contains("woken by the alarm"), "{body}");
    assert_eq!(
        desk.lock().expect("desk").now(),
        1_500,
        "a new boot, run for its first frame"
    );
}

// --- the fixtures, the device's page and the sample's keys ---------------------------------------

use nota_core::agenda::model::TaskId;
use nota_core::nav::Rail;
use nota_core::transcribe::session::Glyph;
use nota_core::view::{
    Chrome, DueLabel, HomeView, MemoCount, TaskGroup, TaskLine, TasksFilter, TasksScope, TasksView,
    ViewModel, Window,
};
use nota_core::{BatteryReading, Theme};
use nota_ui::draw::Renderer;
use nota_ui::screens::task_list::task_list;
use nota_ui::EN;
use nota_ui_snapshots::desk::{serve_device_page, FIXTURES};

fn home_of(desk: &Mutex<Desk>) -> HomeView {
    match desk.lock().expect("desk").world().app.view() {
        ViewModel::Home(home) => home,
        other => panic!("Home is on show, not {other:?}"),
    }
}

#[test]
fn every_fixture_boots_to_home_and_the_cards_hold_what_their_names_say() {
    for name in FIXTURES {
        let (_, desk) = start_with(world_for(name).expect("a fixture"));
        assert_eq!(screen(&desk), Screen::Home, "{name}");
        let home = home_of(&desk);
        let memos = if name == "empty" { 0 } else { 47 };
        assert_eq!(home.memos, MemoCount::Count(memos), "{name}");
        let (tasks, events) = home.stats.map_or((0, 0), |s| (s.tasks, s.events));
        let agenda = if name == "sample" { (4, 3) } else { (0, 0) };
        assert_eq!((tasks, events), agenda, "{name}: the agenda's numbers");
    }
}

#[test]
fn the_sample_home_has_the_stat_band_of_its_golden_and_the_empty_one_lacks_only_that_band() {
    let addr = start("sample");
    assert_eq!(differing(&decode_bmp(&picture(&addr)), "home"), 0);

    // `empty` has no memos and no agenda: the golden of a Home with no memos has the band
    let addr = start("empty");
    let home = decode_bmp(&picture(&addr));
    let expected = golden("home_0_memos");
    let stray = home.iter().enumerate().any(|(y, row)| {
        row.iter()
            .enumerate()
            .any(|(x, white)| *white != expected[y / SCALE][x / SCALE] && y / SCALE < 150)
    });
    assert!(
        !stray,
        "above the stat band the empty device's Home is home_0_memos"
    );
    assert!(
        differing(&home, "home_0_memos") > 0,
        "the band is not there"
    );
}

/// Presses and releases `button` (a chord when `with`), the keys' edges `at` the browser times.
fn press(addr: &str, key_a: bool, key_b: bool, from: u64, held: u64) {
    tick(addr, from);
    if key_a {
        key(addr, 'a', "down", from);
    }
    if key_b {
        key(addr, 'b', "down", from + if key_a { 30 } else { 0 });
    }
    if held > P_HOLD.get() / 2 {
        tick(addr, from + held - 20);
    }
    if key_a {
        key(addr, 'a', "up", from + held);
    }
    if key_b {
        key(addr, 'b', "up", from + held + 10);
    }
    // the rail is still expanded a second after the screen opened, as the sheets draw it
    tick(addr, from + held + 1_000);
}

/// The Tasks screen the sample agenda must give a short A: the view written out by hand (the
/// titles and due labels of `desk_agenda`) and drawn by the real drawer. No golden has these rows
/// (`views_tasks_today`'s second overdue task is due after the sample's 22 October).
fn tasks_today_drawn() -> Vec<Vec<bool>> {
    let row = |id, title: &str, group, starts_group, due, bell| TaskLine {
        id: TaskId::new(id).expect("an id"),
        title: title.to_string(),
        done: false,
        group,
        starts_group,
        under: None,
        due,
        priority: 0,
        bell,
        missed: false,
    };
    let rows = vec![
        row(
            2,
            "Send the invoice",
            TaskGroup::Today,
            true,
            DueLabel::Today,
            false,
        ),
        row(
            1,
            "Call the dentist",
            TaskGroup::Today,
            false,
            DueLabel::Time(14 * 60),
            true,
        ),
        row(
            4,
            "Book the train",
            TaskGroup::Today,
            false,
            DueLabel::Time(17 * 60 + 30),
            false,
        ),
        row(
            3,
            "Buy oat milk",
            TaskGroup::Overdue,
            true,
            DueLabel::Date(nota_core::date::CivilDate::new(2026, 10, 21).expect("a date")),
            false,
        ),
    ];
    let view = TasksView {
        scope: TasksScope::View(TasksFilter::Today),
        window: Window {
            first: 0,
            total: rows.len(),
            cursor: Some(0),
        },
        open: rows.len() as u32,
        rows,
        chrome: Chrome {
            battery: BatteryReading::new(3900, 80).expect("a reading"),
            web: None,
            rail: Rail::Expanded,
            glyph: Glyph::ABSENT,
        },
    };
    let mut frame = nota_core::frame::Frame::white();
    Renderer::new(Theme::NORMAL)
        .render_into(&task_list(&view, &EN), &mut frame)
        .expect("the scene renders");
    decode_bmp(&bmp(&frame, SCALE))
}

/// With the sample fixture, a chord, a long B, a short A and the clock moved to the
/// reminder give the pictures of the goldens (`joining_slim`, `menu`) and of the real drawer
/// (Tasks), and the reminder's alert, with its tone, is `ag_reminder`. Each starts from Home.
#[test]
fn the_chord_a_long_b_a_short_a_and_the_clock_at_a_reminder_show_the_goldens() {
    let hold = P_HOLD.get();
    let (addr, desk) = start_with(world_for("sample").expect("a fixture"));
    assert_eq!(differing(&decode_bmp(&picture(&addr)), "home"), 0);

    press(&addr, true, true, 1_000, 100);
    assert_eq!(screen(&desk), Screen::Joining, "a short chord on Home");
    assert_eq!(differing(&decode_bmp(&picture(&addr)), "joining_slim"), 0);

    let (addr, desk) = start_with(world_for("sample").expect("a fixture"));
    press(&addr, false, true, 1_000, hold + 300);
    assert_eq!(screen(&desk), Screen::Menu, "a long B");
    assert_eq!(differing(&decode_bmp(&picture(&addr)), "menu"), 0);

    let (addr, desk) = start_with(world_for("sample").expect("a fixture"));
    press(&addr, true, false, 1_000, 100);
    assert_eq!(screen(&desk), Screen::Tasks, "a short A");
    assert!(
        decode_bmp(&picture(&addr)) == tasks_today_drawn(),
        "the Tasks screen of the sample agenda"
    );

    let (addr, desk) = start_with(world_for("sample").expect("a fixture"));
    let mut woken = false;
    for _ in 0..8 {
        woken = post(&addr, "/next").1.contains("woken by the alarm");
        if woken {
            break;
        }
    }
    assert!(woken, "n reaches the sleep and then the alarm");
    assert_eq!(screen(&desk), Screen::Reminder { event: false });
    assert_eq!(differing(&decode_bmp(&picture(&addr)), "ag_reminder"), 0);
    let tones = desk.lock().expect("desk").world().tones.clone();
    assert_eq!(
        tones
            .iter()
            .filter(|(_, kind)| *kind == ToneKind::Reminder)
            .count(),
        1,
        "the alert rings once: {tones:?}"
    );
}

#[test]
fn n_wakes_the_sample_device_by_the_reminder_and_a_sleeping_device_does_not_run_its_deadlines() {
    // the app still names the reminder as a deadline after the idle sleep; only the alarm may
    // wake the device for it (the answer is "woken", not "moved 84 460 s")
    let (addr, desk) = start_with(world_for("sample").expect("a fixture"));
    let answers: Vec<String> = (0..5).map(|_| post(&addr, "/next").1).collect();
    assert!(
        answers[..4].iter().all(|a| a.contains("moved")),
        "{answers:?}"
    );
    assert!(answers[4].contains("woken by the alarm"), "{answers:?}");
    assert!(
        desk.lock().expect("desk").now() < 5_000,
        "a new boot, not a day later"
    );
}

#[test]
fn the_device_page_is_served_on_loopback_over_the_fake_device_of_the_fixture() {
    for (fixture, memos) in [("memos", 47), ("empty", 0)] {
        let (addr, _server) = serve_device_page(0, fixture).expect("a free loopback port");
        assert!(addr.ip().is_loopback(), "{addr}");
        let (status, headers, body) = get(&addr.to_string(), "/");
        assert_eq!(status, "HTTP/1.1 200 OK", "{headers}");
        let page = String::from_utf8(body).expect("a page");
        assert!(page.contains("microNOTA"), "the device's page");
        assert!(
            page.contains(&format!("<span class=\"c\">{memos}</span>")),
            "{fixture}: the rail counts {memos} memos"
        );
    }
    assert!(serve_device_page(0, "nothing").is_err(), "no such fixture");
}

#[test]
fn the_key_p_opens_the_device_page_on_the_port_the_runner_serves_it() {
    let desk = Desk::new(world_for("memos").expect("a fixture")).with_page_port(54_321);
    let listener = bind(0).expect("a free loopback port");
    let addr = listener
        .local_addr()
        .expect("the bound address")
        .to_string();
    let desk = Arc::new(Mutex::new(desk));
    thread::spawn(move || serve(listener, desk));
    let page = String::from_utf8(get(&addr, "/").2).expect("text");
    assert!(page.contains("e.key === \"p\""), "the key");
    assert!(
        page.contains("window.open(\"http://127.0.0.1:54321/\""),
        "the page's port"
    );
    assert!(!page.contains("@PAGE_PORT@"));
}
