// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The secrecy sweep of the pages: a device with a **marked token** and a **URL with a marked path
//! and query** answers every page of the site and every post of the Outlet group in every state of
//! the outlet (each problem, a gap, each result of the test, the questions), and no answer, head or
//! body, holds the token. The URL's path and query are in the answers only where the user types or
//! reads them: the Outlet group of the settings page and the form or question that echoes what was
//! posted, in the one place each, escaped; any other page and any head (a `Location`) has neither.
//! The same markers are swept in the sessions and on the card by `nota-sim/tests/outlet_secrecy.rs`
//! (a new secret is a new entry of [`SECRETS`], a new page or post a new entry of [`PAGES`] or
//! [`POSTS`]).
//!
//! The web side of the secrecy sweep: a marked token, a URL with a marked path and query
//! and marked content, searched in the pages and answers; `ALLOWED` has the reasons.

use nota_core::agenda::edit::EventForm;
use nota_core::agenda::journal::EndRow;
use nota_core::outlet::answer::{Class, Problem};
use nota_core::outlet::existing::{Counts, View};
use nota_core::outlet::sendtest::{SendTest, TestDone};
use nota_core::outlet::settings::{validate_token, OutletForm, OutletUrl};
use nota_core::outlet::state::Note;
use nota_core::settings::SettingsChange;
use nota_core::time::UnixSecs;
use nota_core::web::{ApInfo, WebReply};

use crate::backend::WebBackend;
use crate::fake::FakeBackend;
use crate::html::Html;
use crate::http::percent_encode;
use crate::routes::test_http::{get, post, Answer};

const SAME: &str = "Sec-Fetch-Site: same-origin\r\n";
const TOKEN: &str = "tok-MARKTOKEN-7f3a91c2";
const URL: &str = "https://n8n.example.com/hook-MARKPATH-5d2e/in?key=MARKQUERY-88b1&x=1";
/// The address a post names, as a user types it: its marks are the same.
const OTHER: &str = "https://n8n.example.net/other-MARKPATH-77/z?key=MARKQUERY-99";

/// What no answer may hold anywhere.
const SECRETS: [&str; 2] = [TOKEN, "MARKTOKEN"];
/// What only the places that show the URL may hold.
const ADDRESS_MARKS: [&str; 3] = ["MARKPATH", "MARKQUERY", "/in?key"];

/// The pages of the site, read with GET.
const PAGES: [&str; 49] = [
    "/",
    "/settings",
    "/settings/device",
    "/settings/wifi",
    "/settings/transcription",
    "/settings/connections",
    "/settings/access",
    "/settings/data",
    "/settings/advanced",
    "/settings/connections?msg=outlet-saved",
    "/settings/connections?msg=outlet-token-saved",
    "/settings/connections?msg=outlet-token-removed",
    "/settings/connections?msg=outlet-cleared",
    "/status",
    "/data/export.tar",
    "/stats",
    "/crashes",
    "/crashes.txt",
    "/settings/card",
    "/settings/card?msg=card-started",
    "/settings/card/on",
    "/settings/card/off",
    "/settings/update",
    "/settings/update?msg=upd-started",
    "/settings/update/install?from=release&version=0.3.0",
    "/settings/update/install?from=release&version=0.1.0",
    "/settings/update/install?from=previous",
    "/settings/update/key",
    "/settings/update/key/remove",
    "/tasks",
    "/tasks/new",
    "/calendar",
    "/events/new",
    "/e/1.ics",
    "/calendar.ics?week=2026-W45",
    "/calendar.ics?month=2026-11",
    "/data/import",
    "/data/import/preview",
    "/projects",
    "/tags",
    "/questions",
    "/org/all",
    "/tx/all",
    "/settings/outlet/clear",
    "/settings/outlet/test",
    "/settings/outlet/existing",
    "/settings/key/remove",
    "/settings/key/check",
    "/settings/reset",
];

fn device() -> FakeBackend {
    let fake = FakeBackend::new(5);
    // An event in the week and the month the sweep asks for, so their calendar files are served.
    fake.add_event(EventForm {
        title: "Dentist".to_owned(),
        start_date: Some("2026-11-03".to_owned()),
        start_time: Some("14:30".to_owned()),
        end: EndRow::Length(45),
        place: String::new(),
        people: Vec::new(),
        notes: String::new(),
        reminders: Vec::new(),
    })
    .expect("an event");
    let form = OutletForm {
        on: true,
        url: Some(OutletUrl::parse(URL).expect("a URL")),
        audio: true,
        pull: true,
        ..OutletForm::DEFAULT
    };
    assert_eq!(fake.change(SettingsChange::Outlet(form)), WebReply::Saved);
    assert_eq!(
        fake.change(SettingsChange::SetOutletToken(
            validate_token(TOKEN).expect("a token")
        )),
        WebReply::Saved
    );
    fake.set_outlet_existing(View {
        on: true,
        ready: true,
        running: false,
        audio_on: true,
        counts: Counts {
            organised: 2,
            transcribed: 1,
            recorded: 4,
            tasks: 3,
            events: 5,
        },
    });
    fake.set_update_sample();
    fake.set_card_encrypted(false);
    fake
}

fn on_hotspot(fake: &FakeBackend) {
    fake.set_hotspot(
        ApInfo {
            ssid: "NOTA-3F2A".to_string(),
            pass: nota_core::settings::Secret::new("hotspot-pass".to_string()),
            addr: core::net::Ipv4Addr::new(192, 168, 4, 1),
        },
        false,
    );
}

/// Every state of the outbox's second line.
fn notes() -> Vec<Note> {
    let mut notes = vec![
        Note::None,
        Note::Last {
            at: UnixSecs::new(1_790_000_000),
            class: Class::Delivered,
        },
        Note::Gap(Some(40)),
        Note::Gap(None),
    ];
    notes.extend(Problem::ALL.map(Note::Problem));
    notes
}

/// Every state of the test.
fn tests() -> Vec<SendTest> {
    let mut tests = vec![
        SendTest::Idle,
        SendTest::Waiting,
        SendTest::Sending,
        SendTest::Done(TestDone::NotSent),
    ];
    for class in [Class::Delivered, Class::TryAgain]
        .into_iter()
        .chain(Problem::ALL.map(Class::Problem))
    {
        for status in [None, Some(200), Some(401), Some(503)] {
            tests.push(SendTest::Done(TestDone::Answered { class, status }));
        }
    }
    tests
}

/// The addresses a browser may legitimately be shown (escaped as the page writes them).
fn shown(address: &str) -> Vec<String> {
    vec![
        {
            let mut html = Html::new();
            html.text(address);
            html.into_string()
        },
        percent_encode(address),
        address.to_owned(),
    ]
}

/// `answer` holds no secret; its address marks are only in the places that echo `echoed`.
fn check(what: &str, answer: &Answer, echoed: &[&str]) {
    let head = &answer.head;
    let body = String::from_utf8_lossy(&answer.body).into_owned();
    for piece in SECRETS {
        assert!(
            !head.contains(piece),
            "{what}: the head shows {piece}: {head}"
        );
        assert!(!body.contains(piece), "{what}: the page shows {piece}");
    }
    for piece in ADDRESS_MARKS {
        assert!(
            !head.contains(piece),
            "{what}: the head shows {piece}: {head}"
        );
    }
    // the settings page, whichever answer shows it, has the Outlet group with the saved address
    let in_group: &[&str] = if body.contains("<section class=\"card\" id=\"outlet\">") {
        &[URL, OTHER]
    } else {
        &[]
    };
    let mut rest = body;
    for address in echoed.iter().chain(in_group) {
        for form in shown(address) {
            rest = rest.replace(&form, "");
        }
    }
    for piece in ADDRESS_MARKS {
        assert!(
            !rest.contains(piece),
            "{what}: the page shows {piece} outside the echo of the address"
        );
    }
}

#[test]
fn no_page_of_the_site_shows_the_token_or_the_address_outside_the_settings() {
    let (mut asked, mut answered) = (0, 0);
    for hotspot in [false, true] {
        for note in notes() {
            for test in tests() {
                let fake = device();
                if hotspot {
                    on_hotspot(&fake);
                }
                fake.set_outbox(7, note);
                fake.set_outlet_test(test);
                for path in PAGES {
                    let answer = get(&fake, path);
                    asked += 1;
                    answered += usize::from(answer.code == 200);
                    check(&format!("GET {path} ({note:?}, {test:?})"), &answer, &[]);
                }
            }
        }
    }
    // the control: most of the pages are answered (a redirect or a refusal has no page to sweep)
    assert!(
        answered * 10 >= asked * 7,
        "{answered} of {asked} pages answered"
    );
}

#[test]
fn the_settings_page_shows_the_address_in_the_group_alone_and_never_the_token() {
    let fake = device();
    let page = get(&fake, "/settings/connections").text();
    assert!(
        page.contains("MARKPATH"),
        "control: the user's address is there to edit"
    );
    let start = page
        .find("<section class=\"card\" id=\"outlet\">")
        .expect("the Outlet group");
    let end = start + page[start..].find("</section>").expect("its end");
    let (group, outside) = (
        &page[start..end],
        format!("{}{}", &page[..start], &page[end..]),
    );
    assert!(group.contains("MARKPATH"), "the address is in the group");
    assert!(
        !outside.contains("MARKPATH"),
        "and nowhere else on the page"
    );
    assert!(
        group.contains("name=\"token\"") && !group.contains("MARKTOKEN"),
        "control: the token is a write-only field"
    );
}

/// The posts of the group, with what they send.
fn posts() -> Vec<(&'static str, String)> {
    let form = |address: &str| {
        format!(
            "url={}&on=1&transcripts=1&pull=1&audio=1",
            percent_encode(address)
        )
    };
    vec![
        ("/settings/outlet", form(URL)),
        ("/settings/outlet", form(OTHER)),
        (
            "/settings/outlet",
            form("http://nope-MARKPATH/x?key=MARKQUERY"),
        ),
        ("/settings/outlet", String::new()),
        ("/settings/outlet/token", format!("token={TOKEN}")),
        ("/settings/outlet/token", format!("token={TOKEN}%20{TOKEN}")),
        ("/settings/outlet/token", "token=".to_owned()),
        ("/settings/outlet/token/remove", String::new()),
        ("/settings/outlet/clear", String::new()),
        ("/settings/outlet/test", String::new()),
        ("/settings/outlet/existing", "lines=15&audio=1".to_owned()),
        ("/settings/outlet/existing", "lines=3".to_owned()),
        ("/data/import/apply", "plan=1&settings=1".to_owned()),
    ]
}

#[test]
fn no_post_of_the_group_answers_with_the_token_or_an_address_it_was_not_given() {
    for (waiting, reply) in [
        (0, None),
        (7, None),
        (7, Some(WebReply::Failed)),
        (7, Some(WebReply::ChangedSince)),
    ] {
        for (path, body) in posts() {
            let fake = device();
            fake.set_outbox(waiting, Note::Problem(Problem::Token));
            fake.set_outlet_clear_reply(reply);
            fake.set_outlet_test_reply(reply);
            fake.set_outlet_existing_reply(reply);
            let answer = post(&fake, path, SAME, &body);
            // an address the post carried is echoed (a refused form as typed, the question's hidden field)
            let echoed: Vec<&str> = [URL, OTHER]
                .into_iter()
                .filter(|address| body.contains(&percent_encode(address)))
                .chain(
                    ["http://nope-MARKPATH/x?key=MARKQUERY"]
                        .into_iter()
                        .filter(|_| body.contains("nope")),
                )
                .collect();
            check(
                &format!("POST {path} {body:?} ({waiting} waiting)"),
                &answer,
                &echoed,
            );
            // and what follows the answer: the redirect's target page
            if let Some(location) = answer.header("location") {
                check(
                    &format!("then GET {location} after {path} {body:?}"),
                    &get(&fake, location),
                    &[],
                );
            }
        }
    }
}
