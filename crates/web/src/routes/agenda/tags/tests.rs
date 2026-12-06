// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

use nota_core::agenda::edit::TaskForm;
use nota_core::recording::RecordingId;

use crate::backend::{MemoResult, WebBackend};
use crate::fake::{blank_task, FakeBackend};
use crate::http::percent_encode;
use crate::pages::strings;
use crate::routes::test_http::{get, post, request, Answer};

const SAME: &str = "Sec-Fetch-Site: same-origin\r\n";
const CROSS: &str = "Sec-Fetch-Site: cross-site\r\n";
/// Hostile text: every place the page shows some must escape it.
const HOSTILE: &str = "<script>alert(1)</script>";
const ESCAPED: &str = "&lt;script&gt;alert(1)&lt;/script&gt;";

fn memo(n: u32) -> RecordingId {
    RecordingId::new(n).expect("recording id")
}

/// Three memos and three tags: `Küche` (1, key `kuche`) on memo 1 and two tasks, `home` (2) on
/// memo 1 and 2 and one task together with `Küche`, `Work Stuff` (3, key `work stuff`) on nothing.
fn fake() -> FakeBackend {
    let fake = FakeBackend::new(3);
    fake.add_tag(1, "Küche");
    fake.add_tag(2, "home");
    fake.add_tag(3, "Work Stuff");
    fake.add_task(TaskForm {
        tags: vec![1, 2],
        ..blank_task("Order the oven")
    });
    fake.add_task(TaskForm {
        tags: vec![1],
        ..blank_task("Paint the wall")
    });
    fake.add_task(blank_task("Untagged"));
    fake.set_result(
        memo(1),
        MemoResult {
            tags: vec!["küche".to_string(), "home".to_string()],
            ..MemoResult::titled("Kitchen plans")
        },
    );
    fake.set_result(
        memo(2),
        MemoResult {
            tags: vec!["home".to_string()],
            ..MemoResult::titled("Chores")
        },
    );
    fake
}

fn form(pairs: &[(&str, &str)]) -> String {
    pairs
        .iter()
        .map(|(name, value)| format!("{name}={}", percent_encode(value)))
        .collect::<Vec<_>>()
        .join("&")
}

fn stamp(fake: &FakeBackend, tag: u32) -> String {
    fake.tag_stamp(tag).expect("tag").get().to_string()
}

/// A post with the cross-site rule satisfied, carrying the tag's current stamp.
fn same(fake: &FakeBackend, target: &str, tag: u32, pairs: &[(&str, &str)]) -> Answer {
    let changed = stamp(fake, tag);
    let mut all = vec![("changed", changed.as_str())];
    all.extend_from_slice(pairs);
    post(fake, target, SAME, &form(&all))
}

fn assert_redirect(answer: &Answer, location: &str) {
    assert_eq!(answer.code, 303, "{}", answer.head);
    assert_eq!(answer.header("location"), Some(location));
}

fn names_of(fake: &FakeBackend, memo_number: u32) -> Vec<String> {
    fake.memo_result(memo(memo_number))
        .expect("memo")
        .result
        .expect("result")
        .tags
}

// ---- the list --------------------------------------------------------------------------------

#[test]
fn the_list_has_a_chip_per_tag_with_its_count_in_the_order_of_the_names() {
    let fake = fake();
    let answer = get(&fake, "/tags");
    assert_eq!(answer.code, 200);
    assert_eq!(answer.header("cache-control"), Some("no-store"));
    let html = answer.text();
    assert!(html.contains("<h1>tags<small>3</small></h1>"), "{html}");
    // Küche: 1 memo and 2 tasks; home: 2 memos and 1 task; Work Stuff: nothing.
    assert!(html.contains("<a class=\"row chip\" href=\"/tags?edit=2\" aria-label=\"home, 2 MEMOS · 1 TASKS\">home<span class=\"c\">3</span></a>"), "{html}");
    assert!(html.contains("<a class=\"row chip\" href=\"/tags?edit=1\" aria-label=\"Küche, 1 MEMOS · 2 TASKS\">Küche<span class=\"c\">3</span></a>"), "{html}");
    assert!(html.contains("href=\"/tags?edit=3\""));
    let at = |needle: &str| html.find(needle).expect(needle);
    assert!(at("edit=2") < at("edit=1") && at("edit=1") < at("edit=3"));
}

#[test]
fn an_empty_list_says_so() {
    let fake = FakeBackend::new(1);
    let html = get(&fake, "/tags").text();
    assert!(html.contains(strings::NO_TAGS));
    assert!(!html.contains("class=\"chips\""));
}

#[test]
fn a_message_after_a_redirect_is_shown_once() {
    let fake = fake();
    assert!(get(&fake, "/tags?msg=tag-deleted")
        .text()
        .contains("The tag was deleted."));
}

// ---- the detail ------------------------------------------------------------------------------

#[test]
fn the_detail_lists_the_tasks_and_memos_that_carry_the_tag() {
    let fake = fake();
    let html = get(&fake, "/tag/kuche").text();
    assert!(html.contains("<h2 class=\"big\">Küche</h2>"), "{html}");
    assert!(html.contains("<span>1 MEMOS · 2 TASKS</span>"));
    for task in ["Order the oven", "Paint the wall"] {
        assert!(
            html.contains(&format!("<span class=\"t\">{task}</span>")),
            "{task}"
        );
    }
    assert!(!html.contains("Untagged"));
    assert!(
        html.contains("<a class=\"row\" href=\"/r/1\"><span class=\"t\">Kitchen plans</span></a>")
    );
    assert!(!html.contains("Chores"));
    assert!(html.contains("href=\"/tasks?page=1&amp;tag=K%C3%BCche\">All its tasks</a>"));
    assert!(html.contains("href=\"/?tag=K%C3%BCche\">All its memos</a>"));
    let changed = stamp(&fake, 1);
    assert!(html.contains(&format!(
        "<form method=\"post\" action=\"/tag/kuche/rename\"><input type=\"hidden\" name=\"changed\" value=\"{changed}\">"
    )));
    assert!(html.contains("href=\"/tag/kuche/merge\">Merge into another</a>"));
    assert!(html.contains("href=\"/tag/kuche/delete\">Delete</a>"));
}

#[test]
fn a_tag_is_found_by_the_key_of_any_spelling() {
    let fake = fake();
    for path in [
        "/tag/kuche",
        "/tag/K%C3%9CCHE",
        "/tag/K%C3%BCche",
        "/tag/kuche%20",
        "/tag/%20Kuche",
    ] {
        let answer = get(&fake, path);
        assert_eq!(answer.code, 200, "{path}");
        assert!(
            answer.text().contains("<h2 class=\"big\">Küche</h2>"),
            "{path}"
        );
    }
    for path in [
        "/tag/work%20stuff",
        "/tag/Work%20Stuff",
        "/tag/work-stuff",
        "/tag/WORK_STUFF",
    ] {
        assert!(
            get(&fake, path)
                .text()
                .contains("<h2 class=\"big\">Work Stuff</h2>"),
            "{path}"
        );
    }
}

#[test]
fn a_tag_that_is_not_there_or_a_path_that_is_not_one_is_a_404() {
    let fake = fake();
    let missing = get(&fake, "/tag/nothing");
    assert_eq!(missing.code, 404);
    assert!(missing.text().contains(strings::TAG_NOT_FOUND));
    for path in [
        "/tag/",
        "/tag",
        "/tag/home/other",
        "/tag/home/rename/x",
        "/tag/a/b",
    ] {
        assert_eq!(get(&fake, path).code, 404, "{path}");
    }
    // A tag that went in between is a notice.
    for path in ["/tag/nothing/merge", "/tag/nothing/delete"] {
        assert_redirect(&get(&fake, path), "/tags?msg=tag-gone");
    }
}

#[test]
fn a_name_with_a_slash_stays_one_key() {
    let fake = FakeBackend::new(1);
    fake.add_tag(1, "a/b");
    fake.add_tag(2, "a");
    let list = get(&fake, "/tags").text();
    assert!(list.contains("href=\"/tags?edit=1\""), "{list}");
    let card = get(&fake, "/tags?edit=1").text();
    assert!(card.contains("action=\"/tag/a%2Fb/rename\""), "{card}");
    let detail = get(&fake, "/tag/a%2Fb").text();
    assert!(detail.contains("<h2 class=\"big\">a/b</h2>"));
    assert!(detail.contains("action=\"/tag/a%2Fb/rename\""));
    assert!(get(&fake, "/tag/a")
        .text()
        .contains("<h2 class=\"big\">a</h2>"));
    let answer = same(&fake, "/tag/a%2Fb/rename", 1, &[("title", "a/c")]);
    assert_redirect(&answer, "/tag/a%2Fc?msg=tag-renamed");
    assert_eq!(fake.tag_names(), ["a/c", "a"]);
}

// ---- rename ----------------------------------------------------------------------------------

#[test]
fn a_rename_follows_the_tasks_and_memos_and_moves_the_address() {
    let fake = fake();
    let answer = same(&fake, "/tag/kuche/rename", 1, &[("title", "Kitchen")]);
    assert_redirect(&answer, "/tag/kitchen?msg=tag-renamed");
    assert_eq!(fake.tag_names()[0], "Kitchen");
    let detail = get(&fake, "/tag/kitchen?msg=tag-renamed").text();
    assert!(detail.contains("<h2 class=\"big\">Kitchen</h2>"));
    assert!(detail.contains("The tag was saved."));
    assert_eq!(get(&fake, "/tag/kuche").code, 404);
    // The task rows show the new name; the memo filter finds the memo by it.
    let tasks = get(&fake, "/tasks?tag=KITCHEN").text();
    assert!(tasks.contains("Order the oven") && tasks.contains("Paint the wall"));
    assert!(get(&fake, "/?tag=kitchen").text().contains("Kitchen plans"));
    assert_eq!(names_of(&fake, 1), ["Kitchen", "home"]);
}

#[test]
fn a_rename_that_only_changes_the_case_is_allowed() {
    let fake = fake();
    let answer = same(&fake, "/tag/home/rename", 2, &[("title", "HOME")]);
    assert_redirect(&answer, "/tag/home?msg=tag-renamed");
    assert_eq!(fake.tag_names()[1], "HOME");
}

#[test]
fn a_rename_onto_another_tags_name_points_to_the_merge() {
    let fake = fake();
    let writes = fake.project_writes();
    for name in ["home", "HOME", "Work-Stuff", "work_stuff"] {
        let answer = same(&fake, "/tag/kuche/rename", 1, &[("title", name)]);
        assert_eq!(answer.code, 400, "{name}");
        let html = answer.text();
        assert!(html.contains(strings::TAG_NAME_TAKEN_MERGE), "{name}");
        assert!(
            html.contains(&format!("value=\"{name}\"")),
            "the form keeps what was typed"
        );
    }
    assert_eq!(fake.project_writes(), writes);
    assert_eq!(fake.tag_names()[0], "Küche");
}

#[test]
fn a_name_without_a_letter_or_too_long_is_refused() {
    let fake = fake();
    let long = "x".repeat(41);
    for (name, reason) in [
        ("", "the title is empty"),
        (" - ", "the title is empty"),
        (long.as_str(), "at most 40"),
    ] {
        let answer = same(&fake, "/tag/kuche/rename", 1, &[("title", name)]);
        assert_eq!(answer.code, 400, "{name:?}");
        assert!(answer.text().contains(reason), "{name:?}");
    }
    assert_eq!(fake.tag_names()[0], "Küche");
}

// ---- merge -----------------------------------------------------------------------------------

#[test]
fn the_merge_picker_offers_every_other_tag() {
    let fake = fake();
    let html = get(&fake, "/tag/kuche/merge").text();
    assert!(html.contains("<h1>Merge tag</h1>"));
    assert!(html.contains(&strings::tag_merge_question("Küche", 1, 2)));
    assert!(html.contains("<option value=\"2\">home</option>"));
    assert!(html.contains("<option value=\"3\">Work Stuff</option>"));
    assert!(!html.contains("<option value=\"1\""), "not itself");
    let changed = stamp(&fake, 1);
    assert!(html.contains(&format!(
        "<form method=\"post\" action=\"/tag/kuche/merge\"><input type=\"hidden\" name=\"changed\" value=\"{changed}\">"
    )));
}

#[test]
fn a_tag_alone_has_nothing_to_merge_into() {
    let fake = FakeBackend::new(1);
    fake.add_tag(1, "alone");
    let html = get(&fake, "/tag/alone/merge").text();
    assert!(html.contains(strings::NO_MERGE_TAG));
    assert!(!html.contains("<select"));
}

#[test]
fn a_merge_gives_the_target_to_what_carried_the_tag_without_a_tag_twice() {
    let fake = fake();
    let answer = same(&fake, "/tag/kuche/merge", 1, &[("into", "2")]);
    assert_redirect(&answer, "/tag/home?msg=tag-merged");
    assert_eq!(get(&fake, "/tag/kuche").code, 404);
    assert_eq!(fake.tag_names(), ["home", "Work Stuff"]);
    let detail = get(&fake, "/tag/home").text();
    assert!(
        detail.contains("<span>2 MEMOS · 2 TASKS</span>"),
        "{detail}"
    );
    // The task that had both has `home` once; the memo too.
    let first = fake.task_form(fake.task_ids()[0]).expect("task");
    assert_eq!(first.tags, [2]);
    assert_eq!(names_of(&fake, 1), ["home"]);
    assert_eq!(names_of(&fake, 2), ["home"]);
    assert!(detail.contains("Paint the wall") && detail.contains("Kitchen plans"));
}

#[test]
fn a_bad_merge_target_is_refused() {
    let fake = fake();
    let writes = fake.project_writes();
    for into in ["1", "9", "0", "x", "", "-2"] {
        let answer = same(&fake, "/tag/kuche/merge", 1, &[("into", into)]);
        assert_eq!(answer.code, 400, "{into:?}");
        assert!(answer.text().contains(strings::TAG_PICK_TARGET), "{into:?}");
    }
    assert_eq!(same(&fake, "/tag/kuche/merge", 1, &[]).code, 400);
    assert_eq!(fake.project_writes(), writes);
    assert_eq!(fake.tag_names().len(), 3);
}

// ---- delete ----------------------------------------------------------------------------------

#[test]
fn a_delete_asks_first_then_removes_the_tag_from_its_tasks_and_memos() {
    let fake = fake();
    let confirm = get(&fake, "/tag/kuche/delete").text();
    assert!(confirm.contains("<h1>Delete tag</h1>"));
    assert!(confirm.contains("<p class=\"when\">Küche</p>"));
    assert!(
        confirm.contains("removed from 1 memo and 2 tasks"),
        "{confirm}"
    );
    assert!(confirm.contains("href=\"/tag/kuche\">Cancel</a>"));
    assert_eq!(fake.tag_names().len(), 3, "a GET deletes nothing");
    let answer = same(&fake, "/tag/kuche/delete", 1, &[]);
    assert_redirect(&answer, "/tags?msg=tag-deleted");
    assert_eq!(get(&fake, "/tag/kuche").code, 404);
    assert_eq!(fake.tag_names(), ["home", "Work Stuff"]);
    assert_eq!(names_of(&fake, 1), ["home"]);
    // The tasks stay; only the tag left them.
    assert_eq!(fake.task_ids().len(), 3);
    assert_eq!(
        fake.task_form(fake.task_ids()[1]).expect("task").tags,
        Vec::<u32>::new()
    );
}

#[test]
fn a_post_for_a_tag_that_is_gone_is_a_notice_not_an_error() {
    let fake = fake();
    let answer = post(&fake, "/tag/nothing/delete", SAME, "changed=1");
    assert_redirect(&answer, "/tags?msg=tag-gone");
    assert!(get(&fake, "/tags?msg=tag-gone")
        .text()
        .contains("That tag is gone."));
}

// ---- Changed since ---------------------------------------------------------------------------

#[test]
fn a_stale_stamp_saves_nothing_and_shows_the_current_values() {
    let fake = fake();
    let old = stamp(&fake, 1);
    fake.touch_tag(1);
    let current = stamp(&fake, 1);
    assert_ne!(old, current);
    let writes = fake.project_writes();
    for (path, extra) in [
        ("/tag/kuche/rename", vec![("title", "Else")]),
        ("/tag/kuche/merge", vec![("into", "2")]),
        ("/tag/kuche/delete", vec![]),
    ] {
        let mut pairs = vec![("changed", old.as_str())];
        pairs.extend(extra);
        let answer = post(&fake, path, SAME, &form(&pairs));
        assert_eq!(answer.code, 200, "{path}");
        let html = answer.text();
        assert!(html.contains("<h2>Changed since</h2>"), "{path}");
        assert!(html.contains(strings::TAG_CHANGED_SINCE_TEXT), "{path}");
        assert!(html.contains("<h2 class=\"big\">Küche</h2>"), "{path}");
        assert!(
            html.contains(&format!("name=\"changed\" value=\"{current}\"")),
            "{path}"
        );
        assert!(!html.contains("Else"), "{path}");
    }
    assert_eq!(fake.tag_names().len(), 3);
    assert_eq!(fake.tag_names()[0], "Küche");
    assert_eq!(
        fake.project_writes(),
        writes + 3,
        "all reached the device and none wrote"
    );
    let answer = same(&fake, "/tag/kuche/rename", 1, &[("title", "Else")]);
    assert_eq!(answer.code, 303);
}

// ---- the guard, the methods, the failures ----------------------------------------------------

#[test]
fn every_post_is_behind_the_cross_site_rule() {
    let fake = fake();
    let writes = fake.project_writes();
    let changed = stamp(&fake, 1);
    for (path, pairs) in [
        (
            "/tag/kuche/rename",
            vec![("title", "Else"), ("changed", changed.as_str())],
        ),
        (
            "/tag/kuche/merge",
            vec![("into", "2"), ("changed", changed.as_str())],
        ),
        ("/tag/kuche/delete", vec![("changed", changed.as_str())]),
    ] {
        for header in [
            CROSS,
            "Sec-Fetch-Site: same-site\r\n",
            "Origin: http://evil.example\r\n",
        ] {
            let answer = post(&fake, path, header, &form(&pairs));
            assert_eq!(answer.code, 403, "{path} {header}");
        }
    }
    assert_eq!(fake.project_writes(), writes);
    assert_eq!(fake.tag_names().len(), 3);
}

#[test]
fn a_post_without_a_stamp_or_with_a_broken_one_is_a_bad_request() {
    let fake = fake();
    for path in ["/tag/kuche/rename", "/tag/kuche/merge", "/tag/kuche/delete"] {
        for body in [
            "title=x&into=2",
            "changed=&title=x",
            "changed=abc&title=x",
            "changed=1234567890123&title=x",
        ] {
            assert_eq!(post(&fake, path, SAME, body).code, 400, "{path} {body}");
        }
    }
    assert_eq!(fake.tag_names().len(), 3);
}

#[test]
fn methods_are_answered_with_what_each_path_takes() {
    let fake = fake();
    let allow = |method: &str, path: &str| {
        let answer = request(
            &fake,
            &format!("{method} {path} HTTP/1.1\r\nHost: nota.local\r\n\r\n"),
        );
        (answer.code, answer.header("allow").map(str::to_string))
    };
    assert_eq!(allow("POST", "/tags"), (405, Some("GET, HEAD".to_string())));
    assert_eq!(
        allow("POST", "/tag/home"),
        (405, Some("GET, HEAD".to_string()))
    );
    assert_eq!(
        allow("GET", "/tag/home/rename"),
        (405, Some("POST".to_string()))
    );
    assert_eq!(
        allow("PUT", "/tag/home/merge"),
        (405, Some("GET, HEAD, POST".to_string()))
    );
    assert_eq!(
        allow("PUT", "/tag/home/delete"),
        (405, Some("GET, HEAD, POST".to_string()))
    );
    assert_eq!(allow("HEAD", "/tags").0, 200);
}

#[test]
fn a_device_that_takes_nothing_answers_not_taken_and_keeps_what_was_typed() {
    let fake = fake();
    fake.set_project_edits_fail(true);
    let answer = same(&fake, "/tag/kuche/rename", 1, &[("title", "Else")]);
    assert_eq!(answer.code, 503);
    let html = answer.text();
    assert!(html.contains(strings::NOT_TAKEN));
    assert!(html.contains("value=\"Else\""));
    for (path, pairs) in [
        ("/tag/kuche/merge", vec![("into", "2")]),
        ("/tag/kuche/delete", vec![]),
    ] {
        assert_eq!(same(&fake, path, 1, &pairs).code, 503, "{path}");
    }
    assert_eq!(fake.tag_names().len(), 3);
}

// ---- escaping --------------------------------------------------------------------------------

#[test]
fn text_of_a_tag_is_escaped_on_every_page() {
    let fake = fake();
    fake.add_tag(4, HOSTILE);
    fake.add_task(TaskForm {
        tags: vec![4],
        ..blank_task(HOSTILE)
    });
    fake.set_result(
        memo(3),
        MemoResult {
            tags: vec![HOSTILE.to_string()],
            ..MemoResult::titled(HOSTILE)
        },
    );
    let key = strings::tag_link(&nota_core::normalise::key(HOSTILE));
    let mut pages = vec![
        ("list", get(&fake, "/tags").text()),
        ("detail", get(&fake, &key).text()),
        ("merge picker", get(&fake, "/tag/kuche/merge").text()),
        ("merge of it", get(&fake, &format!("{key}/merge")).text()),
        ("delete", get(&fake, &format!("{key}/delete")).text()),
        ("task list", get(&fake, "/tasks").text()),
    ];
    let refused = same(&fake, "/tag/kuche/rename", 1, &[("title", HOSTILE)]);
    assert_eq!(refused.code, 400);
    pages.push(("rename refused", refused.text()));
    let stale = {
        let old = stamp(&fake, 4);
        fake.touch_tag(4);
        post(
            &fake,
            &format!("{key}/rename"),
            SAME,
            &form(&[("changed", &old), ("title", "x")]),
        )
    };
    assert_eq!(stale.code, 200);
    pages.push(("changed since", stale.text()));
    for (name, html) in pages {
        assert!(
            !html.contains("<script>alert"),
            "{name} holds the hostile text raw"
        );
        assert!(html.contains(ESCAPED), "{name} does not show the text");
    }
}

// --- the edit card ------------------------------------------------------

/// The part of the page from the card's wrapper on.
fn card_of(html: &str) -> &str {
    let at = html.find("<div class=\"cardwrap\"").expect("the card");
    &html[at..]
}

#[test]
fn a_tag_opens_in_a_card_over_the_chips() {
    let fake = fake();
    let answer = get(&fake, "/tags?edit=2");
    assert_eq!(answer.code, 200);
    let html = answer.text();
    let chips = html.find("<div class=\"chips\">").expect("the chips");
    let card = html.find("<div class=\"cardwrap\"").expect("the card");
    assert!(chips < card && card < html.find("</main>").expect("main"));
    let card = card_of(&html);
    assert!(card.contains("<dialog class=\"editcard\" open aria-label=\"Edit entry\">"));
    assert!(card.contains("<h2 class=\"big\">home</h2>"));
    assert!(card.contains("action=\"/tag/home/rename\""));
    assert!(card.contains("data-close=\"/tags\""));
    assert!(card.contains("<a class=\"backdrop\" href=\"/tags\""));
    assert!(card.contains("href=\"/tags\" data-close-card>Close</a>"));
    assert!(!card.contains("<script"));
    assert!(!get(&fake, "/tags").text().contains("<dialog"));
}

#[test]
fn a_tag_card_that_is_gone_is_a_notice_and_a_bad_number_is_refused() {
    let fake = fake();
    let html = get(&fake, "/tags?edit=99");
    assert_eq!(html.code, 200);
    let html = html.text();
    assert!(html.contains("That tag is gone."));
    assert!(!html.contains("<dialog"));
    for bad in ["abc", "0", "01", "-1", "1x", "", "99999999999"] {
        assert_eq!(
            get(&fake, &format!("/tags?edit={bad}")).code,
            400,
            "{bad:?}"
        );
    }
}

#[test]
fn the_tag_card_escapes_the_name() {
    let fake = FakeBackend::new(1);
    fake.add_tag(4, HOSTILE);
    let html = get(&fake, "/tags?edit=4").text();
    assert!(!html.contains(HOSTILE), "{html}");
    assert!(card_of(&html).contains("&lt;script&gt;"));
}
