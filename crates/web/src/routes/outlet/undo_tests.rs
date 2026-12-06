// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! **Changes from n8n** on the page: the list newest first with an
//! Undo each, the title escaped, the post, the question `Undo anyway?` of an item edited since, and
//! the guard of every post.

use nota_core::outlet::undo::{Head, Item, Src, What};
use nota_core::time::UnixSecs;
use nota_core::web::WebReply;

use crate::fake::{FakeBackend, OutletOp};
use crate::routes::test_http::{get, post, Answer};

const SAME: &str = "Sec-Fetch-Site: same-origin\r\n";

fn head(n: u32, what: What, title: &str, undone: bool) -> Head {
    Head {
        n,
        at: UnixSecs::new(1_793_541_731 + i64::from(n)),
        src: Src::Command,
        lost: false,
        item: Item::Task(n),
        what,
        title: title.to_owned(),
        undone,
    }
}

fn device(changes: Vec<Head>) -> FakeBackend {
    let fake = FakeBackend::new(0);
    fake.set_outlet_changes(changes);
    fake
}

fn assert_redirect(answer: &Answer, location: &str) {
    assert_eq!(answer.code, 303, "{}", answer.head);
    assert_eq!(answer.header("location"), Some(location));
}

fn undos(fake: &FakeBackend) -> Vec<OutletOp> {
    fake.outlet_ops()
        .into_iter()
        .filter(|op| matches!(op, OutletOp::Undid { .. }))
        .collect()
}

#[test]
fn the_group_lists_the_changes_newest_first_with_an_undo_each_and_the_title_escaped() {
    let fake = device(vec![
        head(1, What::Done, "Call Anna", false),
        head(2, What::Changed, "Water <b>the</b> plants", true),
        head(3, What::Created, "Book the dentist", false),
    ]);
    let html = get(&fake, "/settings/connections").text();
    assert!(html.contains("<h3>Changes from n8n</h3>"), "{html}");
    let at = |needle: &str| {
        html.find(needle)
            .unwrap_or_else(|| panic!("{needle}\n{html}"))
    };
    assert!(at("Created task: Book the dentist") < at("Changed task: Water"));
    assert!(at("Changed task: Water") < at("Marked done: Call Anna"));
    assert!(
        html.contains("Water &lt;b&gt;the&lt;/b&gt; plants"),
        "escaped"
    );
    assert!(!html.contains("<b>the</b>"));
    let forms = html.matches("action=\"/settings/outlet/undo\"").count();
    assert_eq!(forms, 2, "none for the change that is undone");
    assert!(html.contains("<input type=\"hidden\" name=\"change\" value=\"3\">"));
    assert!(html.contains("<em>Undone</em>"));
}

#[test]
fn without_changes_the_group_says_so() {
    let fake = device(Vec::new());
    let html = get(&fake, "/settings/connections").text();
    assert!(html.contains("No changes from n8n yet."), "{html}");
    assert!(!html.contains("/settings/outlet/undo"));
}

#[test]
fn a_post_undoes_the_change_and_the_page_says_so() {
    let fake = device(vec![head(4, What::Done, "Call Anna", false)]);
    assert_redirect(
        &post(&fake, "/settings/outlet/undo", SAME, "change=4"),
        "/settings/connections?msg=outlet-undone",
    );
    assert_eq!(
        undos(&fake),
        [OutletOp::Undid {
            n: 4,
            anyway: false
        }]
    );
    let html = get(&fake, "/settings/connections?msg=outlet-undone").text();
    assert!(html.contains("The change was undone."));
    assert!(html.contains("<em>Undone</em>"), "the list follows");
    // a second post finds it undone
    assert_redirect(
        &post(&fake, "/settings/outlet/undo", SAME, "change=4"),
        "/settings/connections?msg=outlet-undo-gone",
    );
}

#[test]
fn an_item_edited_since_asks_and_the_second_post_says_anyway() {
    let fake = device(vec![head(4, What::Created, "Book the dentist", false)]);
    fake.set_outlet_undo_reply(Some(WebReply::ChangedSince));
    let answer = post(&fake, "/settings/outlet/undo", SAME, "change=4");
    assert_eq!(answer.code, 200);
    let html = answer.text();
    assert!(html.contains("Created task: Book the dentist"));
    assert!(html.contains("The item was edited after this change. Undo it anyway?"));
    assert!(html.contains("<input type=\"hidden\" name=\"change\" value=\"4\">"));
    assert!(html.contains("<input type=\"hidden\" name=\"anyway\" value=\"1\">"));
    assert!(html.contains("href=\"/settings/connections#outlet\">Cancel</a>"));
    assert!(undos(&fake).is_empty(), "asking undoes nothing");
    fake.set_outlet_undo_reply(None);
    assert_redirect(
        &post(&fake, "/settings/outlet/undo", SAME, "change=4&anyway=1"),
        "/settings/connections?msg=outlet-undone",
    );
    assert_eq!(undos(&fake), [OutletOp::Undid { n: 4, anyway: true }]);
}

#[test]
fn the_other_answers_have_their_own_words() {
    let fake = device(vec![head(4, What::Done, "Call Anna", false)]);
    for (reply, location) in [
        (
            WebReply::AlreadyGone,
            "/settings/connections?msg=outlet-undo-gone",
        ),
        (WebReply::Failed, "/settings/connections?msg=not-saved"),
        (WebReply::Full, "/settings/connections?msg=not-saved"),
    ] {
        fake.set_outlet_undo_reply(Some(reply));
        assert_redirect(
            &post(&fake, "/settings/outlet/undo", SAME, "change=4"),
            location,
        );
    }
}

#[test]
fn a_post_without_a_number_or_from_another_site_reaches_nothing() {
    let fake = device(vec![head(4, What::Done, "Call Anna", false)]);
    for body in ["", "change=", "change=x", "change=-1", "anyway=1"] {
        assert_redirect(
            &post(&fake, "/settings/outlet/undo", SAME, body),
            "/settings/connections",
        );
    }
    for header in [
        "Sec-Fetch-Site: cross-site\r\n",
        "Sec-Fetch-Site: same-site\r\n",
        "Origin: http://evil.example\r\n",
        "Referer: http://evil.example/page\r\n",
    ] {
        let answer = post(&fake, "/settings/outlet/undo", header, "change=4");
        assert_eq!(answer.code, 403, "{header}");
    }
    assert!(undos(&fake).is_empty());
    assert_eq!(get(&fake, "/settings/outlet/undo").code, 405);
}
