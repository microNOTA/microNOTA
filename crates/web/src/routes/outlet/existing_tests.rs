// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! **Send existing data** on the page: the button of the
//! group, the question that names the counts, the box of the recordings' audio with their total size
//! (only when **send audio** is on, never ticked for the user) and the post that carries the count.

use nota_core::outlet::existing::{AudioTotal, Counts, View};
use nota_core::outlet::settings::{OutletForm, OutletUrl};
use nota_core::outlet::state::Note;
use nota_core::settings::SettingsChange;
use nota_core::web::WebReply;

use crate::backend::WebBackend;
use crate::fake::{FakeBackend, OutletOp};
use crate::pages::strings;
use crate::routes::test_http::{get, post, Answer};

const SAME: &str = "Sec-Fetch-Site: same-origin\r\n";
const CROSS: &str = "Sec-Fetch-Site: cross-site\r\n";
const URL: &str = "https://n8n.example.com/webhook/abc123";

const COUNTS: Counts = Counts {
    organised: 2,
    transcribed: 1,
    recorded: 4,
    tasks: 3,
    events: 5,
};

fn view(audio_on: bool) -> View {
    View {
        on: true,
        ready: true,
        running: false,
        audio_on,
        counts: COUNTS,
    }
}

/// A device with `recordings` memos, the outlet on at `URL` and `existing` as what it would send.
fn device(recordings: u32, audio: bool, existing: View) -> FakeBackend {
    let fake = FakeBackend::new(recordings);
    let form = OutletForm {
        on: true,
        url: Some(OutletUrl::parse(URL).expect("a URL")),
        audio,
        ..OutletForm::DEFAULT
    };
    assert_eq!(fake.change(SettingsChange::Outlet(form)), WebReply::Saved);
    fake.set_outbox(0, Note::None);
    fake.set_outlet_existing(existing);
    fake
}

fn assert_redirect(answer: &Answer, location: &str) {
    assert_eq!(answer.code, 303, "{}", answer.head);
    assert_eq!(answer.header("location"), Some(location));
}

fn sent(fake: &FakeBackend) -> Vec<OutletOp> {
    fake.outlet_ops()
        .into_iter()
        .filter(|op| matches!(op, OutletOp::SentExisting { .. }))
        .collect()
}

#[test]
fn the_group_offers_it_only_while_the_outlet_is_on() {
    let fake = device(3, false, view(false));
    let html = get(&fake, "/settings/connections").text();
    assert!(html.contains("href=\"/settings/outlet/existing\">Send existing data</a>"));
    let off = FakeBackend::new(3);
    let html = get(&off, "/settings/connections").text();
    assert!(!html.contains("/settings/outlet/existing"));
    assert_redirect(
        &get(&off, "/settings/outlet/existing"),
        "/settings/connections",
    );
}

#[test]
fn the_question_names_the_counts_and_carries_them() {
    let fake = device(3, false, view(false));
    let answer = get(&fake, "/settings/outlet/existing");
    assert_eq!(answer.code, 200);
    let html = answer.text();
    assert!(
        html.contains(
            "This puts 15 lines into the outbox: 7 memos (2 as memo.organised, 1 as memo.transcribed, 4 as memo.recorded), 3 open tasks as task.changed and 5 events as event.changed."
        ),
        "{html}"
    );
    assert!(html.contains("<form method=\"post\" action=\"/settings/outlet/existing\""));
    assert!(html.contains("<input type=\"hidden\" name=\"lines\" value=\"15\">"));
    assert!(html.contains("href=\"/settings/connections#outlet\">Cancel</a>"));
    assert!(sent(&fake).is_empty(), "asking sends nothing");
}

#[test]
fn the_audio_box_is_apart_unticked_and_names_the_total_size() {
    let fake = device(450, true, view(true));
    // 450 memos are three pages of the list: the box adds up all of them
    let mut all = Vec::new();
    for offset in [0, 200, 400] {
        all.extend(fake.list(offset, 200).expect("a page").rows);
    }
    assert_eq!(all.len(), 450);
    let total = AudioTotal::of(&all);
    assert!(total.count > 0 && total.bytes > 0);
    let html = get(&fake, "/settings/outlet/existing").text();
    let words = strings::out_existing_audio(total.count, total.bytes, total.too_long);
    assert!(html.contains(&words), "{words}\n{html}");
    assert!(html.contains(
        "<input type=\"checkbox\" name=\"audio\" value=\"1\"><span>Also send the audio of"
    ));
    assert!(!html.contains("checked"), "never ticked for the user");
    assert!(html.contains("<h3>Audio</h3>"));
    // the lines' sentence does not mention the audio
    let question = html.split("<form").next().expect("the question");
    assert!(!question.contains("audio of"));
}

#[test]
fn without_send_audio_the_box_is_a_sentence_and_audio_is_not_posted() {
    let fake = device(5, false, view(false));
    let html = get(&fake, "/settings/outlet/existing").text();
    assert!(!html.contains("name=\"audio\""));
    assert!(html.contains(strings::OUT_EXISTING_AUDIO_OFF));
}

#[test]
fn a_post_carries_the_count_and_the_box() {
    let fake = device(5, true, view(true));
    assert_redirect(
        &post(&fake, "/settings/outlet/existing", SAME, "lines=15"),
        "/settings/connections?msg=outlet-existing",
    );
    assert_eq!(
        sent(&fake),
        [OutletOp::SentExisting {
            lines: 15,
            audio: false
        }],
        "audio only when ticked"
    );
    assert_redirect(
        &post(&fake, "/settings/outlet/existing", SAME, "lines=15&audio=1"),
        "/settings/connections?msg=outlet-existing",
    );
    assert_eq!(
        sent(&fake).last(),
        Some(&OutletOp::SentExisting {
            lines: 15,
            audio: true
        })
    );
    let page = get(&fake, "/settings/connections?msg=outlet-existing").text();
    assert!(page.contains(strings::NOTICE_OUTLET_EXISTING));
}

#[test]
fn a_count_that_is_no_longer_the_count_asks_again_and_sends_nothing() {
    let fake = device(5, false, view(false));
    assert_redirect(
        &post(&fake, "/settings/outlet/existing", SAME, "lines=14"),
        "/settings/outlet/existing",
    );
    assert!(sent(&fake).is_empty());
    // a post without a count, or with one that is not a number, asks as well
    for body in ["", "lines=many", "lines=-1", "audio=1"] {
        assert_redirect(
            &post(&fake, "/settings/outlet/existing", SAME, body),
            "/settings/outlet/existing",
        );
    }
    assert!(sent(&fake).is_empty());
}

#[test]
fn a_device_that_cannot_start_says_so() {
    let fake = device(5, false, view(false));
    fake.set_outlet_existing_reply(Some(WebReply::Failed));
    assert_redirect(
        &post(&fake, "/settings/outlet/existing", SAME, "lines=15"),
        "/settings/connections?msg=not-saved",
    );
    assert!(sent(&fake).is_empty());
}

#[test]
fn a_run_under_way_a_device_not_ready_and_an_empty_one_have_a_sentence_and_no_button() {
    let sentence = |existing: View, text: &str| {
        let fake = device(0, true, existing);
        let html = get(&fake, "/settings/outlet/existing").text();
        assert!(html.contains(text), "{text}\n{html}");
        assert!(!html.contains("name=\"lines\""), "{text}");
        assert!(!html.contains(strings::OUT_EXISTING_YES), "{text}");
        assert!(html.contains("href=\"/settings/connections#outlet\">Back to the settings</a>"));
    };
    sentence(
        View {
            running: true,
            ready: false,
            ..view(false)
        },
        strings::OUT_EXISTING_RUNNING,
    );
    sentence(
        View {
            ready: false,
            ..view(false)
        },
        strings::OUT_EXISTING_NOT_READY,
    );
    sentence(
        View {
            counts: Counts::default(),
            ..view(false)
        },
        strings::OUT_EXISTING_NOTHING,
    );
}

#[test]
fn the_post_takes_the_cross_site_rule_first_and_no_other_method() {
    let fake = device(5, false, view(false));
    for header in [
        CROSS,
        "Sec-Fetch-Site: same-site\r\n",
        "Origin: http://evil.example\r\n",
        "Referer: http://evil.example/page\r\n",
    ] {
        let answer = post(&fake, "/settings/outlet/existing", header, "lines=15");
        assert_eq!(answer.code, 403, "{header}");
    }
    assert!(sent(&fake).is_empty());
    let answer = crate::routes::test_http::request(
        &fake,
        "DELETE /settings/outlet/existing HTTP/1.1\r\nHost: nota.local\r\n\r\n",
    );
    assert_ne!(answer.code, 200);
    assert!(sent(&fake).is_empty());
}

#[test]
fn the_default_view_is_off_and_nothing_is_sent_by_a_device_without_the_outlet() {
    let fake = FakeBackend::new(2);
    assert_eq!(fake.outlet_existing(), View::OFF);
    assert_eq!(fake.outlet_send_existing(0, false), WebReply::Failed);
}
