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

/// Three memos, `Inbox`, `Household` (2) and an archived `Kitchen` (3). Household has three
/// tasks, one of them done, and memo 1 names it as `household`.
fn fake() -> FakeBackend {
    let fake = FakeBackend::new(3);
    fake.add_project(2, "Household", false);
    fake.add_project(3, "Kitchen", true);
    for title in ["Buy milk", "Fix the tap", "Old news"] {
        fake.add_task(TaskForm {
            project: 2,
            ..blank_task(title)
        });
    }
    fake.add_task(blank_task("In the inbox"));
    let done = fake.task_ids()[2];
    fake.set_task_done(done, true, fake.now());
    fake.set_result(
        memo(1),
        MemoResult {
            projects: vec!["household".to_string()],
            ..MemoResult::titled("Tap talk")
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

fn stamp(fake: &FakeBackend, project: u32) -> String {
    fake.project_stamp(project)
        .expect("project")
        .get()
        .to_string()
}

/// A post with the cross-site rule satisfied, carrying the project's current stamp.
fn same(fake: &FakeBackend, target: &str, project: u32, pairs: &[(&str, &str)]) -> Answer {
    let changed = stamp(fake, project);
    let mut all = vec![("changed", changed.as_str())];
    all.extend_from_slice(pairs);
    post(fake, target, SAME, &form(&all))
}

fn assert_redirect(answer: &Answer, location: &str) {
    assert_eq!(answer.code, 303, "{}", answer.head);
    assert_eq!(answer.header("location"), Some(location));
}

// ---- the list --------------------------------------------------------------------------------

#[test]
fn the_list_has_cards_with_progress_and_counts_and_archived_ones_last() {
    let fake = fake();
    let answer = get(&fake, "/projects");
    assert_eq!(answer.code, 200);
    assert_eq!(answer.header("cache-control"), Some("no-store"));
    let html = answer.text();
    assert!(html.contains("<h1>projects<small>3</small></h1>"), "{html}");
    let at = |needle: &str| {
        html.find(needle)
            .unwrap_or_else(|| panic!("no {needle}: {html}"))
    };
    let (inbox, household, heading, kitchen) = (
        at("<a class=\"row tile\" href=\"/projects?edit=1\">"),
        at("<a class=\"row tile\" href=\"/projects?edit=2\">"),
        at("<p class=\"lbl\">ARCHIVED</p>"),
        at("<a class=\"row tile dim\" href=\"/projects?edit=3\">"),
    );
    assert!(inbox < household && household < heading && heading < kitchen);
    // One of three tasks done: three segments, as the device draws it.
    assert!(html.contains("<span class=\"t\">Household</span><span class=\"segs\" aria-hidden=\"true\"><i class=\"on\"></i><i class=\"on\"></i><i class=\"on\"></i><i></i>"));
    assert!(
        html.contains("<span class=\"meta lbl\"><span>1 MEMOS</span><span>2 OPEN</span></span>"),
        "{html}"
    );
    assert!(html.contains("action=\"/projects\""));
}

#[test]
fn the_projects_page_is_real_with_and_without_the_placeholders() {
    let fake = fake();
    assert_eq!(get(&fake, "/projects").code, 200);
    assert_eq!(get(&fake, "/tags").code, 200);
    // The old placeholder paths are gone.
    assert_eq!(get(&fake, "/projects/x").code, 404);
    assert_eq!(get(&fake, "/projects?show=1").code, 200);
    assert!(!get(&fake, "/projects?show=1").text().contains("TODO"));
}

#[test]
fn a_message_after_a_redirect_is_shown_once() {
    let fake = fake();
    let html = get(&fake, "/projects?msg=project-created").text();
    assert!(html.contains("The project was created."), "{html}");
}

// ---- the detail ------------------------------------------------------------------------------

#[test]
fn the_detail_shows_the_tasks_and_the_memos_that_name_it() {
    let fake = fake();
    fake.set_project_description(2, "Everything around the flat");
    let html = get(&fake, "/p/2").text();
    assert!(html.contains("<h2 class=\"big\">Household</h2>"), "{html}");
    assert!(html.contains("<p class=\"desc\">Everything around the flat</p>"));
    assert!(
        html.contains("<span>PROGRESS</span><span>30%</span>"),
        "{html}"
    );
    for task in ["Buy milk", "Fix the tap", "Old news"] {
        assert!(
            html.contains(&format!("<span class=\"t\">{task}</span>")),
            "{task}"
        );
    }
    assert!(!html.contains("In the inbox"));
    assert!(html.contains("<a class=\"row done\" href=\"/tasks?edit=3\">"));
    assert!(html.contains("<a class=\"row\" href=\"/r/1\"><span class=\"t\">Tap talk</span></a>"));
    assert!(html.contains("href=\"/tasks?page=1&amp;project=Household\">All its tasks</a>"));
    assert!(html.contains("href=\"/?project=Household\">All its memos</a>"));
    let changed = stamp(&fake, 2);
    assert!(html.contains(&format!(
        "<form method=\"post\" action=\"/p/2/rename\"><input type=\"hidden\" name=\"changed\" value=\"{changed}\">"
    )));
    assert!(html.contains("<input type=\"hidden\" name=\"archive\" value=\"1\"><button type=\"submit\">Archive</button>"));
    assert!(html.contains("href=\"/p/2/merge\">Merge into another</a>"));
    assert!(html.contains("href=\"/p/2/delete\">Delete</a>"));
}

#[test]
fn an_archived_project_offers_to_bring_it_back() {
    let fake = fake();
    let html = get(&fake, "/p/3").text();
    assert!(html.contains("Archived: the device"));
    assert!(html.contains("<input type=\"hidden\" name=\"archive\" value=\"0\"><button type=\"submit\">Bring back</button>"));
    assert!(html.contains(strings::NO_PROJECT_TASKS));
}

#[test]
fn a_project_that_is_not_there_is_a_404() {
    let fake = fake();
    for path in ["/p/9", "/p/9/merge", "/p/9/delete"] {
        let answer = get(&fake, path);
        if path == "/p/9" {
            assert_eq!(answer.code, 404, "{path}");
            assert!(answer.text().contains(strings::PROJECT_NOT_FOUND));
        } else {
            assert_redirect(&answer, "/projects?msg=project-gone");
        }
    }
    for path in [
        "/p/0",
        "/p/01",
        "/p/abc",
        "/p/",
        "/p/1x",
        "/p/2/other",
        "/p/2/rename/x",
    ] {
        assert_eq!(get(&fake, path).code, 404, "{path}");
    }
}

#[test]
fn inbox_has_no_form_that_cannot_work_and_refuses_them() {
    let fake = fake();
    let html = get(&fake, "/p/1").text();
    assert!(html.contains(strings::PROJECT_INBOX_NOTE));
    for action in ["rename", "archive", "merge", "delete"] {
        assert!(!html.contains(&format!("/p/1/{action}")), "{action}");
    }
    let writes = fake.project_writes();
    for (path, pairs) in [
        ("/p/1/rename", vec![("title", "Elsewhere")]),
        ("/p/1/archive", vec![("archive", "1")]),
        ("/p/1/merge", vec![("into", "2")]),
        ("/p/1/delete", vec![]),
    ] {
        let answer = same(&fake, path, 1, &pairs);
        assert_eq!(answer.code, 400, "{path}");
        assert!(
            answer.text().contains(strings::PROJECT_INBOX_FIXED),
            "{path}"
        );
    }
    for path in ["/p/1/merge", "/p/1/delete"] {
        assert_eq!(get(&fake, path).code, 400, "{path}");
    }
    assert_eq!(fake.project_writes(), writes);
    assert_eq!(fake.project_names()[0], "Inbox");
}

// ---- a new project ---------------------------------------------------------------------------

#[test]
fn a_new_project_is_created_with_its_name_trimmed() {
    let fake = fake();
    let answer = post(
        &fake,
        "/projects",
        SAME,
        &form(&[("title", "  Garden  "), ("description", "Beds and fence")]),
    );
    assert_redirect(&answer, "/projects?msg=project-created");
    assert_eq!(
        fake.project_names().last().map(String::as_str),
        Some("Garden")
    );
    let html = get(&fake, "/projects").text();
    assert!(html.contains("<h1>projects<small>4</small></h1>"));
    assert!(html.contains("<span class=\"t\">Garden</span>"));
}

#[test]
fn a_name_that_matches_one_is_refused_by_the_key_not_the_spelling() {
    let fake = fake();
    let writes = fake.project_writes();
    for (name, holder) in [
        ("household", "Household"),
        ("  HOUSEHOLD ", "Household"),
        ("Kitchen", "Kitchen"),
        ("kítchen", "Kitchen"),
        ("inbox", "Inbox"),
        ("INBOX", "Inbox"),
    ] {
        let answer = post(&fake, "/projects", SAME, &form(&[("title", name)]));
        assert_eq!(answer.code, 400, "{name}");
        assert!(
            answer
                .text()
                .contains(&strings::project_name_held(holder, false, false)),
            "{name} names {holder}"
        );
    }
    let answer = post(&fake, "/projects", SAME, &form(&[("title", "house_hold")]));
    assert_eq!(answer.code, 303, "a different name is a different project");
    assert_eq!(
        fake.project_writes(),
        writes + 1,
        "the refused ones never reached the device"
    );
}

#[test]
fn a_name_without_a_letter_or_too_long_is_refused_and_shown_again_as_typed() {
    let fake = fake();
    let long = "x".repeat(41);
    for (name, reason) in [
        ("", "the title is empty"),
        ("   ", "the title is empty"),
        (" - _ ", "the title is empty"),
        (long.as_str(), "at most 40"),
    ] {
        let answer = post(
            &fake,
            "/projects",
            SAME,
            &form(&[("title", name), ("description", "kept text")]),
        );
        assert_eq!(answer.code, 400, "{name:?}");
        let html = answer.text();
        assert!(html.contains("Not saved: "), "{html}");
        assert!(html.contains(reason), "{name:?}: {html}");
        assert!(html.contains("kept text</textarea>"));
    }
    assert_eq!(fake.project_names().len(), 3);
}

// ---- rename ----------------------------------------------------------------------------------

#[test]
fn a_rename_changes_the_name_everywhere_it_is_shown() {
    let fake = fake();
    let answer = same(
        &fake,
        "/p/2/rename",
        2,
        &[("title", "Home & Garden"), ("description", "The lot")],
    );
    assert_redirect(&answer, "/p/2?msg=project-saved");
    assert_eq!(fake.project_names()[1], "Home & Garden");
    let detail = get(&fake, "/p/2?msg=project-saved").text();
    assert!(detail.contains("<h2 class=\"big\">Home &amp; Garden</h2>"));
    assert!(detail.contains("The project was saved."));
    // The task rows and the memo filter follow the new name.
    let tasks = get(&fake, "/tasks").text();
    assert!(tasks.contains("Home &amp; Garden"));
    assert!(!tasks.contains("Household"));
    let memos = get(&fake, "/?project=Home%20%26%20Garden").text();
    assert!(memos.contains("Tap talk"), "{memos}");
    assert_eq!(
        fake.memo_result(memo(1))
            .expect("memo")
            .result
            .expect("result")
            .projects,
        vec!["Home & Garden".to_string()]
    );
}

#[test]
fn a_rename_that_only_changes_the_case_is_allowed() {
    let fake = fake();
    let answer = same(
        &fake,
        "/p/2/rename",
        2,
        &[("title", "HOUSEHOLD"), ("description", "")],
    );
    assert_redirect(&answer, "/p/2?msg=project-saved");
    assert_eq!(fake.project_names()[1], "HOUSEHOLD");
}

#[test]
fn a_rename_onto_another_projects_name_points_to_the_merge() {
    let fake = fake();
    let writes = fake.project_writes();
    let answer = same(
        &fake,
        "/p/2/rename",
        2,
        &[("title", "kitchen"), ("description", "mine")],
    );
    assert_eq!(answer.code, 400);
    let html = answer.text();
    assert!(html.contains(&strings::project_name_held("Kitchen", false, true)));
    assert!(
        html.contains("value=\"kitchen\""),
        "the form keeps what was typed"
    );
    assert!(html.contains("mine</textarea>"));
    assert_eq!(fake.project_writes(), writes);
    assert_eq!(fake.project_names()[1], "Household");
}

#[test]
fn a_refused_rename_keeps_the_stamp_so_a_retry_is_still_checked() {
    let fake = fake();
    let old = stamp(&fake, 2);
    let body = form(&[("changed", &old), ("title", ""), ("description", "")]);
    fake.touch_project(2);
    let answer = post(&fake, "/p/2/rename", SAME, &body);
    // Empty is refused by the page before the device; the stale stamp shows when it is not.
    assert_eq!(answer.code, 400);
    assert!(answer
        .text()
        .contains(&format!("name=\"changed\" value=\"{old}\"")));
}

// ---- archive ---------------------------------------------------------------------------------

#[test]
fn archiving_leaves_the_task_form_and_bringing_it_back_returns_it() {
    let fake = fake();
    let offered = |fake: &FakeBackend| {
        get(fake, "/tasks/new")
            .text()
            .contains("Household</option>")
    };
    assert!(offered(&fake));
    let answer = same(&fake, "/p/2/archive", 2, &[("archive", "1")]);
    assert_redirect(&answer, "/p/2?msg=project-archived");
    assert!(!offered(&fake));
    let list = get(&fake, "/projects").text();
    assert!(list.contains("<a class=\"row tile dim\" href=\"/projects?edit=2\">"));
    let answer = same(&fake, "/p/2/archive", 2, &[("archive", "0")]);
    assert_redirect(&answer, "/p/2?msg=project-restored");
    assert!(offered(&fake));
    assert_eq!(
        same(&fake, "/p/2/archive", 2, &[("archive", "maybe")]).code,
        400
    );
    assert_eq!(same(&fake, "/p/2/archive", 2, &[]).code, 400);
}

// ---- merge -----------------------------------------------------------------------------------

#[test]
fn the_merge_picker_offers_the_other_projects_that_are_not_archived() {
    let fake = fake();
    fake.add_project(4, "Garden", false);
    let html = get(&fake, "/p/2/merge").text();
    assert!(html.contains("<h1>Merge project</h1>"));
    assert!(html.contains(&strings::project_merge_question("Household", 3)));
    assert!(html.contains("<option value=\"1\">Inbox</option>"));
    assert!(html.contains("<option value=\"4\">Garden</option>"));
    assert!(!html.contains("<option value=\"2\""), "not itself");
    assert!(!html.contains("<option value=\"3\""), "not an archived one");
    let changed = stamp(&fake, 2);
    assert!(html.contains(&format!(
        "<form method=\"post\" action=\"/p/2/merge\"><input type=\"hidden\" name=\"changed\" value=\"{changed}\">"
    )));
}

#[test]
fn a_merge_moves_the_tasks_and_the_memos_and_removes_the_project() {
    let fake = fake();
    fake.add_project(4, "Garden", false);
    let answer = same(&fake, "/p/2/merge", 2, &[("into", "4")]);
    assert_redirect(&answer, "/p/4?msg=project-merged");
    assert_eq!(get(&fake, "/p/2").code, 404);
    assert!(!fake.project_names().contains(&"Household".to_string()));
    let target = get(&fake, "/p/4").text();
    for task in ["Buy milk", "Fix the tap", "Old news"] {
        assert!(target.contains(task), "{task}");
    }
    assert!(
        target.contains("Tap talk"),
        "the memo names the other project now"
    );
    assert!(
        target.contains("<span>1 MEMOS</span><span>2 OPEN</span>"),
        "{target}"
    );
    assert_eq!(
        fake.memo_result(memo(1))
            .expect("memo")
            .result
            .expect("result")
            .projects,
        vec!["Garden".to_string()]
    );
}

#[test]
fn a_merge_into_inbox_is_allowed_and_a_bad_target_is_refused() {
    let fake = fake();
    let writes = fake.project_writes();
    for into in ["2", "3", "9", "0", "x", "", "-1"] {
        let answer = same(&fake, "/p/2/merge", 2, &[("into", into)]);
        assert_eq!(answer.code, 400, "{into:?}");
        assert!(
            answer.text().contains(strings::PROJECT_PICK_TARGET),
            "{into:?}"
        );
    }
    assert_eq!(same(&fake, "/p/2/merge", 2, &[]).code, 400);
    assert_eq!(fake.project_writes(), writes, "none reached the device");
    let answer = same(&fake, "/p/2/merge", 2, &[("into", "1")]);
    assert_redirect(&answer, "/p/1?msg=project-merged");
    assert!(get(&fake, "/p/1").text().contains("Buy milk"));
}

// ---- the other names -----------------------------

fn aliases_of(fake: &FakeBackend, id: u32) -> Vec<String> {
    let card = fake.project(nota_core::agenda::model::ProjectId::new(id).expect("id"));
    card.expect("project").aliases
}

#[test]
fn the_edit_card_lists_the_other_names_with_a_remove_button_each_and_a_field_to_add() {
    let fake = fake();
    fake.add_project_alias(2, "Flat");
    fake.add_project_alias(2, "<b>Home</b>");
    let html = get(&fake, "/p/2").text();
    let changed = stamp(&fake, 2);
    assert!(html.contains("<h2>Other names</h2>"), "{html}");
    assert!(
        html.contains(&format!(
            "<li><form method=\"post\" action=\"/p/2/alias/remove\"><input type=\"hidden\" name=\"changed\" value=\"{changed}\"><span class=\"word\">Flat</span> <input type=\"hidden\" name=\"alias\" value=\"Flat\"><button type=\"submit\" aria-label=\"Remove Flat\">Remove</button></form></li>"
        )),
        "{html}"
    );
    assert!(html.contains("&lt;b&gt;Home&lt;/b&gt;") && !html.contains("<b>Home"));
    assert!(html.contains("action=\"/p/2/alias\""));
    assert!(html.contains("<input type=\"text\" name=\"alias\" value=\"\">"));
    let none = get(&fake, "/p/3").text();
    assert!(none.contains(strings::ALIASES_EMPTY));
    assert!(
        !get(&fake, "/p/1").text().contains("Other names"),
        "Inbox keeps its name only"
    );
    let over = get(&fake, "/projects?edit=2").text();
    assert!(card_of(&over).contains("action=\"/p/2/alias\""));
}

#[test]
fn a_name_is_added_trimmed_and_the_card_shows_it_with_a_notice() {
    let fake = fake();
    let before = stamp(&fake, 2);
    let answer = same(&fake, "/p/2/alias", 2, &[("alias", "  Our Flat ")]);
    assert_redirect(&answer, "/p/2?msg=alias-added");
    assert_eq!(aliases_of(&fake, 2), ["Our Flat"]);
    assert_ne!(stamp(&fake, 2), before, "the stamp rises");
    let html = get(&fake, "/p/2?msg=alias-added").text();
    assert!(html.contains(strings::NOTICE_ALIAS_ADDED));
    assert!(html.contains("<span class=\"word\">Our Flat</span>"));
    let answer = same(&fake, "/p/2/alias", 2, &[("alias", "second")]);
    assert_redirect(&answer, "/p/2?msg=alias-added");
    assert_eq!(aliases_of(&fake, 2), ["Our Flat", "second"]);
}

/// second half: the page refuses a name another project answers to and says which.
#[test]
fn a_name_another_project_answers_to_is_refused_naming_it_and_never_reaches_the_device() {
    let fake = fake();
    fake.add_project(4, "microNOTA", false);
    fake.add_project_alias(4, "Nota project");
    let writes = fake.project_writes();
    for (typed, holder, as_alias) in [
        ("kitchen", "Kitchen", false),
        ("INBOX", "Inbox", false),
        ("micronota", "microNOTA", false),
        ("nota PROJECT", "microNOTA", true),
        ("Nöta Project", "microNOTA", true),
    ] {
        let answer = same(&fake, "/p/2/alias", 2, &[("alias", typed)]);
        assert_eq!(answer.code, 400, "{typed}");
        let html = answer.text();
        assert!(
            html.contains(&strings::project_name_held(holder, as_alias, false)),
            "{typed}: {html}"
        );
        assert!(
            html.contains(&format!("name=\"alias\" value=\"{typed}\"")),
            "{typed} is kept as typed"
        );
    }
    assert_eq!(fake.project_writes(), writes);
    assert!(aliases_of(&fake, 2).is_empty());
}

#[test]
fn an_empty_own_or_sixth_name_is_refused_with_its_reason() {
    let fake = fake();
    fake.add_project_alias(2, "Flat");
    let writes = fake.project_writes();
    for (typed, text) in [
        (
            "   ",
            strings::not_saved(&nota_core::settings::Invalid::TitleEmpty),
        ),
        ("flat", strings::ALIAS_OWN.to_string()),
        ("HOUSEHOLD", strings::ALIAS_OWN.to_string()),
    ] {
        let answer = same(&fake, "/p/2/alias", 2, &[("alias", typed)]);
        assert_eq!(answer.code, 400, "{typed:?}");
        assert!(answer.text().contains(&text), "{typed:?}");
    }
    for more in ["b", "c", "d", "e"] {
        assert_eq!(
            same(&fake, "/p/2/alias", 2, &[("alias", more)]).code,
            303,
            "{more}"
        );
    }
    let answer = same(&fake, "/p/2/alias", 2, &[("alias", "f")]);
    assert_eq!(answer.code, 400);
    assert!(answer.text().contains(&strings::alias_full()));
    assert_eq!(aliases_of(&fake, 2).len(), 5);
    assert_eq!(fake.project_writes(), writes + 4);
}

#[test]
fn a_new_or_renamed_project_cannot_take_an_alias_and_the_refusal_names_the_holder() {
    let fake = fake();
    fake.add_project_alias(2, "Flat");
    let writes = fake.project_writes();
    let created = post(&fake, "/projects", SAME, &form(&[("title", "FLAT")]));
    assert_eq!(created.code, 400);
    assert!(created
        .text()
        .contains(&strings::project_name_held("Household", true, false)));
    let answer = same(
        &fake,
        "/p/3/rename",
        3,
        &[("title", "flat"), ("description", "")],
    );
    assert_eq!(answer.code, 400);
    assert!(answer
        .text()
        .contains(&strings::project_name_held("Household", true, true)));
    assert_eq!(fake.project_writes(), writes);
    // its own alias is a fine new name: the alias goes
    let answer = same(
        &fake,
        "/p/2/rename",
        2,
        &[("title", "flat"), ("description", "")],
    );
    assert_redirect(&answer, "/p/2?msg=project-saved");
    assert!(aliases_of(&fake, 2).is_empty());
}

#[test]
fn a_name_is_removed_by_its_key_and_one_that_is_not_there_is_no_error() {
    let fake = fake();
    fake.add_project_alias(2, "Flat");
    fake.add_project_alias(2, "Home");
    let answer = same(&fake, "/p/2/alias/remove", 2, &[("alias", "FLAT")]);
    assert_redirect(&answer, "/p/2?msg=alias-removed");
    assert_eq!(aliases_of(&fake, 2), ["Home"]);
    let answer = same(&fake, "/p/2/alias/remove", 2, &[("alias", "Flat")]);
    assert_redirect(&answer, "/p/2?msg=alias-removed");
    assert_eq!(aliases_of(&fake, 2), ["Home"]);
    assert!(get(&fake, "/p/2?msg=alias-removed")
        .text()
        .contains(strings::NOTICE_ALIAS_REMOVED));
}

#[test]
fn inbox_takes_no_other_name_and_a_project_that_is_gone_is_a_notice() {
    let fake = fake();
    let writes = fake.project_writes();
    for path in ["/p/1/alias", "/p/1/alias/remove"] {
        let answer = same(&fake, path, 1, &[("alias", "Unsorted")]);
        assert_eq!(answer.code, 400, "{path}");
        assert!(answer.text().contains(strings::PROJECT_INBOX_FIXED));
    }
    let answer = post(&fake, "/p/9/alias", SAME, "changed=1&alias=x");
    assert_redirect(&answer, "/projects?msg=project-gone");
    assert_eq!(fake.project_writes(), writes);
}

/// The picker offers to keep the merged name, checked; the post carries the choice.
#[test]
fn a_merge_offers_to_keep_the_name_as_an_alias_checked_and_keeps_it_when_asked() {
    let fake = fake();
    fake.add_project(4, "Garden", false);
    fake.add_project_alias(2, "Flat");
    let html = get(&fake, "/p/2/merge").text();
    assert!(
        html.contains(&format!(
            "<label class=\"chk\"><input type=\"checkbox\" name=\"alias\" value=\"1\" checked><span>{}</span></label>",
            strings::alias_keep_label("Household")
        )),
        "{html}"
    );
    assert!(html.contains("/a/more.css"), "the checkbox's style sheet");
    let answer = same(&fake, "/p/2/merge", 2, &[("into", "4"), ("alias", "1")]);
    assert_redirect(&answer, "/p/4?msg=project-merged");
    assert_eq!(aliases_of(&fake, 4), ["Household", "Flat"]);
    let page = get(&fake, "/p/4").text();
    assert!(page.contains("<span class=\"word\">Household</span>"));
}

#[test]
fn a_merge_without_the_offer_drops_the_name_and_a_full_target_keeps_what_it_has() {
    let fake = fake();
    fake.add_project(4, "Garden", false);
    let answer = same(&fake, "/p/2/merge", 2, &[("into", "4")]);
    assert_redirect(&answer, "/p/4?msg=project-merged");
    assert!(aliases_of(&fake, 4).is_empty(), "unchecked: nothing kept");
    fake.add_project(5, "Cellar", false);
    for alias in ["a", "b", "c", "d", "e"] {
        fake.add_project_alias(4, alias);
    }
    let answer = same(&fake, "/p/5/merge", 5, &[("into", "4"), ("alias", "1")]);
    assert_redirect(&answer, "/p/4?msg=project-merged");
    assert_eq!(aliases_of(&fake, 4), ["a", "b", "c", "d", "e"], "no room");
}

// ---- delete ----------------------------------------------------------------------------------

#[test]
fn a_delete_asks_first_and_moves_the_tasks_to_inbox() {
    let fake = fake();
    let confirm = get(&fake, "/p/2/delete").text();
    assert!(confirm.contains("<h1>Delete project</h1>"));
    assert!(confirm.contains("<p class=\"when\">Household</p>"));
    assert!(confirm.contains("Its 3 tasks move to Inbox."), "{confirm}");
    assert!(confirm.contains("href=\"/p/2\">Cancel</a>"));
    assert_eq!(fake.project_names().len(), 3, "a GET deletes nothing");
    let answer = same(&fake, "/p/2/delete", 2, &[]);
    assert_redirect(&answer, "/projects?msg=project-deleted");
    assert_eq!(get(&fake, "/p/2").code, 404);
    let inbox = get(&fake, "/p/1").text();
    for task in ["Buy milk", "Fix the tap", "Old news", "In the inbox"] {
        assert!(inbox.contains(task), "{task}");
    }
    // The memo no longer names a project that is not there.
    assert!(fake
        .memo_result(memo(1))
        .expect("memo")
        .result
        .expect("result")
        .projects
        .is_empty());
    assert!(get(&fake, "/projects?msg=project-deleted")
        .text()
        .contains("its tasks are in Inbox"));
}

#[test]
fn a_post_for_a_project_that_is_gone_is_a_notice_not_an_error() {
    let fake = fake();
    let answer = post(&fake, "/p/9/delete", SAME, "changed=1");
    assert_redirect(&answer, "/projects?msg=project-gone");
    let html = get(&fake, "/projects?msg=project-gone").text();
    assert!(html.contains("That project is gone."));
}

// ---- Changed since ---------------------------------------------------------------------------

#[test]
fn a_stale_stamp_saves_nothing_and_shows_the_current_values() {
    let fake = fake();
    let old = stamp(&fake, 2);
    fake.touch_project(2);
    let current = stamp(&fake, 2);
    assert_ne!(old, current);
    let writes = fake.project_writes();
    let body = |extra: &[(&str, &str)]| {
        let mut pairs = vec![("changed", old.as_str())];
        pairs.extend_from_slice(extra);
        form(&pairs)
    };
    for (path, extra) in [
        ("/p/2/rename", vec![("title", "Else"), ("description", "")]),
        ("/p/2/archive", vec![("archive", "1")]),
        ("/p/2/merge", vec![("into", "1")]),
        ("/p/2/alias", vec![("alias", "Else")]),
        ("/p/2/alias/remove", vec![("alias", "Else")]),
        ("/p/2/delete", vec![]),
    ] {
        let answer = post(&fake, path, SAME, &body(&extra));
        assert_eq!(answer.code, 200, "{path}");
        let html = answer.text();
        assert!(html.contains("<h2>Changed since</h2>"), "{path}");
        assert!(html.contains(strings::PROJECT_CHANGED_SINCE_TEXT), "{path}");
        assert!(html.contains("<h2 class=\"big\">Household</h2>"), "{path}");
        assert!(
            html.contains(&format!("name=\"changed\" value=\"{current}\"")),
            "{path} carries the current stamp"
        );
        assert!(!html.contains("Else"), "{path}");
    }
    assert_eq!(fake.project_names()[1], "Household");
    assert!(!fake.project_names().is_empty() && get(&fake, "/p/2").code == 200);
    assert_eq!(
        fake.project_writes(),
        writes + 6,
        "all six reached the device and none wrote"
    );
    // With the current stamp the same edit goes through.
    let answer = same(
        &fake,
        "/p/2/rename",
        2,
        &[("title", "Else"), ("description", "")],
    );
    assert_eq!(answer.code, 303);
}

// ---- the guard, the methods, the failures ----------------------------------------------------

#[test]
fn every_post_is_behind_the_cross_site_rule() {
    let fake = fake();
    let writes = fake.project_writes();
    let changed = stamp(&fake, 2);
    for (path, pairs) in [
        ("/projects", vec![("title", "Garden")]),
        (
            "/p/2/rename",
            vec![("title", "Else"), ("changed", changed.as_str())],
        ),
        (
            "/p/2/archive",
            vec![("archive", "1"), ("changed", changed.as_str())],
        ),
        (
            "/p/2/merge",
            vec![("into", "1"), ("changed", changed.as_str())],
        ),
        (
            "/p/2/alias",
            vec![("alias", "Home"), ("changed", changed.as_str())],
        ),
        (
            "/p/2/alias/remove",
            vec![("alias", "Home"), ("changed", changed.as_str())],
        ),
        (
            "/p/2/parent",
            vec![("parent", "4"), ("changed", changed.as_str())],
        ),
        ("/p/2/delete", vec![("changed", changed.as_str())]),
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
    assert_eq!(fake.project_names().len(), 3);
}

#[test]
fn a_post_without_a_stamp_or_with_a_broken_one_is_a_bad_request() {
    let fake = fake();
    for path in [
        "/p/2/rename",
        "/p/2/archive",
        "/p/2/merge",
        "/p/2/alias",
        "/p/2/alias/remove",
        "/p/2/parent",
        "/p/2/delete",
    ] {
        for body in [
            "title=x&archive=1&into=1&alias=x",
            "changed=&title=x",
            "changed=abc&title=x",
            "changed=1234567890123&title=x",
            "changed=-1&title=x",
        ] {
            let answer = post(&fake, path, SAME, body);
            assert_eq!(answer.code, 400, "{path} {body}");
        }
    }
    assert_eq!(fake.project_names().len(), 3);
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
    assert_eq!(
        allow("PUT", "/projects"),
        (405, Some("GET, HEAD, POST".to_string()))
    );
    assert_eq!(allow("POST", "/p/2"), (405, Some("GET, HEAD".to_string())));
    assert_eq!(allow("GET", "/p/2/rename"), (405, Some("POST".to_string())));
    assert_eq!(
        allow("GET", "/p/2/archive"),
        (405, Some("POST".to_string()))
    );
    assert_eq!(
        allow("PUT", "/p/2/merge"),
        (405, Some("GET, HEAD, POST".to_string()))
    );
    assert_eq!(
        allow("PUT", "/p/2/delete"),
        (405, Some("GET, HEAD, POST".to_string()))
    );
    for path in ["/p/2/alias", "/p/2/alias/remove", "/p/2/parent"] {
        assert_eq!(
            allow("GET", path),
            (405, Some("POST".to_string())),
            "{path}"
        );
    }
    assert_eq!(allow("HEAD", "/projects").0, 200);
}

#[test]
fn a_device_that_takes_nothing_answers_not_taken_and_keeps_what_was_typed() {
    let fake = fake();
    fake.set_project_edits_fail(true);
    let answer = same(
        &fake,
        "/p/2/rename",
        2,
        &[("title", "Else"), ("description", "text")],
    );
    assert_eq!(answer.code, 503);
    let html = answer.text();
    assert!(html.contains(strings::NOT_TAKEN));
    assert!(html.contains("value=\"Else\"") && html.contains("text</textarea>"));
    let created = post(&fake, "/projects", SAME, &form(&[("title", "Garden")]));
    assert_eq!(created.code, 503);
    assert!(created.text().contains("value=\"Garden\""));
    for (path, pairs) in [
        ("/p/2/archive", vec![("archive", "1")]),
        ("/p/2/merge", vec![("into", "1")]),
        ("/p/2/alias", vec![("alias", "Home")]),
        ("/p/2/delete", vec![]),
    ] {
        assert_eq!(same(&fake, path, 2, &pairs).code, 503, "{path}");
    }
    let kept = same(&fake, "/p/2/alias", 2, &[("alias", "Home")]);
    assert!(kept.text().contains("value=\"Home\""), "typed name kept");
    assert_eq!(fake.project_names().len(), 3);
}

// ---- escaping --------------------------------------------------------------------------------

#[test]
fn text_of_a_project_is_escaped_on_every_page() {
    let fake = fake();
    fake.add_project(4, HOSTILE, false);
    fake.set_project_description(4, HOSTILE);
    fake.add_task(TaskForm {
        project: 4,
        ..blank_task(HOSTILE)
    });
    fake.set_result(
        memo(2),
        MemoResult {
            projects: vec![HOSTILE.to_string()],
            ..MemoResult::titled(HOSTILE)
        },
    );
    let mut pages = vec![
        ("list", get(&fake, "/projects").text()),
        ("detail", get(&fake, "/p/4").text()),
        ("merge picker", get(&fake, "/p/2/merge").text()),
        ("merge of it", get(&fake, "/p/4/merge").text()),
        ("delete", get(&fake, "/p/4/delete").text()),
        ("task list", get(&fake, "/tasks").text()),
    ];
    let refused = same(
        &fake,
        "/p/2/rename",
        2,
        &[("title", HOSTILE), ("description", HOSTILE)],
    );
    assert_eq!(refused.code, 400);
    pages.push(("rename refused", refused.text()));
    let taken = post(&fake, "/projects", SAME, &form(&[("title", HOSTILE)]));
    assert_eq!(taken.code, 400);
    pages.push(("created again", taken.text()));
    let stale = {
        let old = stamp(&fake, 4);
        fake.touch_project(4);
        post(
            &fake,
            "/p/4/rename",
            SAME,
            &form(&[("changed", &old), ("title", "x")]),
        )
    };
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
fn a_project_opens_in_a_card_over_the_cards() {
    let fake = fake();
    let answer = get(&fake, "/projects?edit=2");
    assert_eq!(answer.code, 200);
    let html = answer.text();
    let grid = html.find("<div class=\"grid\">").expect("the cards");
    let card = html.find("<div class=\"cardwrap\"").expect("the card");
    assert!(grid < card && card < html.find("</main>").expect("main"));
    let card = card_of(&html);
    assert!(card.contains("<dialog class=\"editcard\" open aria-label=\"Edit entry\">"));
    assert!(card.contains("<h2 class=\"big\">Household</h2>"));
    // The rename form with its stamp, and the tasks of the project as card links.
    assert!(card.contains("action=\"/p/2/rename\""));
    assert!(card.contains("<a class=\"row\" href=\"/tasks?edit=1\">"));
    assert!(card.contains("data-close=\"/projects\""));
    assert!(card.contains("<a class=\"backdrop\" href=\"/projects\""));
    assert!(card.contains("href=\"/projects\" data-close-card>Close</a>"));
    assert!(!card.contains("<script"));
    assert!(!get(&fake, "/projects").text().contains("<dialog"));
}

#[test]
fn a_project_card_that_is_gone_is_a_notice_and_a_bad_number_is_refused() {
    let fake = fake();
    let html = get(&fake, "/projects?edit=99");
    assert_eq!(html.code, 200);
    let html = html.text();
    assert!(html.contains("That project is gone."));
    assert!(!html.contains("<dialog"));
    for bad in ["abc", "0", "01", "-1", "1x", "", "99999999999"] {
        assert_eq!(
            get(&fake, &format!("/projects?edit={bad}")).code,
            400,
            "{bad:?}"
        );
    }
}

#[test]
fn the_project_card_escapes_what_the_project_holds() {
    let fake = fake();
    fake.add_project(4, HOSTILE, false);
    fake.set_project_description(4, HOSTILE);
    let html = get(&fake, "/projects?edit=4").text();
    assert!(!html.contains(HOSTILE), "{html}");
    assert!(card_of(&html).contains(ESCAPED));
}

// ---- sub-projects ---------------------------------------------

/// Household (2) with the sub-projects Kitchen-less `Garden` (4) and `Cellar` (5), and a lone
/// `Office` (6); Garden has a task and Cellar two (one done).
fn tree_fake() -> FakeBackend {
    let fake = fake();
    for (id, title) in [(4, "Garden"), (5, "Cellar"), (6, "Office")] {
        fake.add_project(id, title, false);
    }
    fake.add_sub_project(4, 2);
    fake.add_sub_project(5, 2);
    for (project, title) in [(4, "Mow"), (5, "Sort"), (5, "Shelf")] {
        fake.add_task(TaskForm {
            project,
            ..blank_task(title)
        });
    }
    let done = *fake.task_ids().last().expect("task");
    fake.set_task_done(done, true, fake.now());
    fake
}

fn parent_of(fake: &FakeBackend, id: u32) -> Option<u32> {
    let card = fake.project(nota_core::agenda::model::ProjectId::new(id).expect("id"));
    card.expect("project").parent.map(|p| p.get())
}

#[test]
fn the_list_is_the_devices_tree_a_parent_counts_its_sub_projects_and_they_stand_below_it() {
    let fake = tree_fake();
    let html = get(&fake, "/projects").text();
    let at = |needle: &str| {
        html.find(needle)
            .unwrap_or_else(|| panic!("no {needle}: {html}"))
    };
    let (household, garden, cellar, office) = (
        at("<a class=\"row tile\" href=\"/projects?edit=2\">"),
        at("<a class=\"row tile sub\" href=\"/projects?edit=4\">"),
        at("<a class=\"row tile sub\" href=\"/projects?edit=5\">"),
        at("<a class=\"row tile\" href=\"/projects?edit=6\">"),
    );
    assert!(
        household < garden && garden < cellar && cellar < office,
        "{html}"
    );
    let start = at("<div class=\"fam\">");
    let family = &html[start..start + html[start..].find("</div>").expect("end")];
    assert!(family.contains("Household") && family.contains("Garden") && family.contains("Cellar"));
    assert!(!family.contains("Office"), "{family}");
    // Household's own 2 open tasks, Garden's 1 and Cellar's 1 open: 4 open in the family.
    assert!(
        html.contains("<span class=\"t\">Household</span><span class=\"segs\" aria-hidden=\"true\"><i class=\"on\"></i><i class=\"on\"></i><i class=\"on\"></i><i></i>"),
        "1 of 3 own plus 1 of 3 of the sub-projects: 2 of 6 done is 3 tenths"
    );
    assert!(
        html.contains("<span>1 MEMOS</span><span>4 OPEN</span>"),
        "{html}"
    );
    assert!(
        html.contains("<span>0 MEMOS</span><span>1 OPEN</span></span></a>"),
        "Garden's own: {html}"
    );
    assert!(html.contains("/a/more.css"), "the family's style");
}

#[test]
fn a_sub_project_of_an_archived_parent_stands_alone_and_an_archived_one_is_listed_last() {
    let fake = tree_fake();
    fake.add_project(7, "Old", true);
    fake.add_sub_project(7, 2);
    let html = get(&fake, "/projects").text();
    assert!(!html.contains("projects?edit=7\"><span class=\"t\">Old</span><span class=\"segs\" aria-hidden=\"true\"><i></i><i></i><i></i><i></i><i></i><i></i><i></i><i></i><i></i><i></i></span><span class=\"meta lbl\"><span>0 MEMOS</span><span>0 OPEN</span></span></a></div><p class=\"lbl\">ARCHIVED"));
    assert!(
        html.find("<p class=\"lbl\">ARCHIVED").expect("heading")
            < html.find("projects?edit=7").expect("Old")
    );
    assert!(
        html.contains("<span>1 MEMOS</span><span>4 OPEN</span>"),
        "an archived child is not counted: {html}"
    );
    let alone = tree_fake();
    alone.add_project(8, "Orphan", false);
    alone.add_project(9, "Gone", true);
    alone.add_sub_project(8, 9);
    let html = get(&alone, "/projects").text();
    assert!(
        html.contains("<a class=\"row tile\" href=\"/projects?edit=8\">"),
        "{html}"
    );
}

#[test]
fn the_detail_names_the_parent_and_lists_the_sub_projects_with_what_happens_to_them() {
    let fake = tree_fake();
    let parent = get(&fake, "/p/2").text();
    assert!(parent.contains("<span>SUB-PROJECTS</span>"), "{parent}");
    assert!(parent.contains("<li><a class=\"row\" href=\"/projects?edit=4\"><span class=\"t\">Garden</span><span class=\"r\">1 OPEN</span></a></li>"));
    assert!(parent.contains(strings::SUB_PROJECTS_NOTE));
    assert!(
        !parent.contains(strings::SUB_PROJECT_OF),
        "a parent is no sub-project"
    );
    let child = get(&fake, "/p/4").text();
    assert!(
        child.contains(
            "<p class=\"meta\">Sub-project of <a href=\"/projects?edit=2\">Household</a></p>"
        ),
        "{child}"
    );
    assert!(!child.contains("<span>SUB-PROJECTS</span>"));
}

#[test]
fn the_edit_card_offers_the_top_level_projects_and_marks_the_current_parent() {
    let fake = tree_fake();
    let changed = stamp(&fake, 4);
    let child = get(&fake, "/p/4").text();
    assert!(child.contains("<h2>Sub-project of</h2>"), "{child}");
    assert!(child.contains(&format!(
        "<form method=\"post\" action=\"/p/4/parent\"><input type=\"hidden\" name=\"changed\" value=\"{changed}\">"
    )));
    assert!(child.contains("<option value=\"\">No parent: a project of its own</option>"));
    assert!(child.contains("<option value=\"2\" selected>Household</option>"));
    assert!(child.contains("<option value=\"6\">Office</option>"));
    for not_offered in ["value=\"1\"", "value=\"3\"", "value=\"4\">", "value=\"5\">"] {
        let select = &child[child.find("name=\"parent\"").expect("select")..];
        let select = &select[..select.find("</select>").expect("end")];
        assert!(!select.contains(not_offered), "{not_offered}: {select}");
    }
    let lone = get(&fake, "/p/6").text();
    assert!(lone.contains("<option value=\"\" selected>"), "{lone}");
    assert!(
        !get(&fake, "/p/1").text().contains("Sub-project of"),
        "Inbox has no card"
    );
    let over = get(&fake, "/projects?edit=6").text();
    assert!(card_of(&over).contains("action=\"/p/6/parent\""));
}

#[test]
fn a_project_with_sub_projects_has_no_select_and_says_why() {
    let fake = tree_fake();
    let html = get(&fake, "/p/2").text();
    assert!(!html.contains("action=\"/p/2/parent\""), "{html}");
    assert!(html.contains(&strings::parent_has_children("Household")));
}

#[test]
fn a_project_is_put_under_a_parent_and_taken_out_again() {
    let fake = tree_fake();
    let before = stamp(&fake, 6);
    let answer = same(&fake, "/p/6/parent", 6, &[("parent", "2")]);
    assert_redirect(&answer, "/p/6?msg=parent-saved");
    assert_eq!(parent_of(&fake, 6), Some(2));
    assert_ne!(stamp(&fake, 6), before, "the stamp rises");
    let html = get(&fake, "/p/6?msg=parent-saved").text();
    assert!(html.contains(strings::NOTICE_PARENT_SAVED));
    assert!(html.contains("Sub-project of <a href=\"/projects?edit=2\">Household</a>"));
    let answer = same(&fake, "/p/4/parent", 4, &[("parent", "")]);
    assert_redirect(&answer, "/p/4?msg=parent-saved");
    assert_eq!(parent_of(&fake, 4), None);
    let list = get(&fake, "/projects").text();
    assert!(
        list.contains("<a class=\"row tile\" href=\"/projects?edit=4\">"),
        "{list}"
    );
    assert!(list.contains("<a class=\"row tile sub\" href=\"/projects?edit=6\">"));
    let same_again = same(&fake, "/p/6/parent", 6, &[("parent", "2")]);
    assert_redirect(&same_again, "/p/6?msg=parent-saved");
}

#[test]
fn a_parent_the_rules_refuse_is_named_and_never_reaches_the_device() {
    let fake = tree_fake();
    fake.add_project(8, "Attic", true);
    let writes = fake.project_writes();
    for (id, parent, text) in [
        (6, "6", strings::PARENT_SELF.to_string()),
        (6, "1", strings::PARENT_INBOX.to_string()),
        (6, "4", strings::parent_is_sub("Garden")),
        (6, "8", strings::parent_archived("Attic")),
        (2, "6", strings::parent_has_children("Household")),
        (6, "99", strings::PARENT_PICK.to_string()),
    ] {
        let answer = same(&fake, &format!("/p/{id}/parent"), id, &[("parent", parent)]);
        assert_eq!(answer.code, 400, "{id} under {parent}: {}", answer.head);
        assert!(answer.text().contains(&text), "{text}: {}", answer.text());
    }
    assert_eq!(
        fake.project_writes(),
        writes,
        "nothing was asked of the device"
    );
    assert_eq!(parent_of(&fake, 6), None);
    let answer = same(&fake, "/p/6/parent", 6, &[("parent", "abc")]);
    assert_eq!(answer.code, 400);
    let inbox = same(&fake, "/p/1/parent", 1, &[("parent", "2")]);
    assert_eq!(inbox.code, 400);
    assert!(inbox.text().contains(strings::PROJECT_INBOX_FIXED));
}

#[test]
fn archiving_a_parent_archives_its_sub_projects_and_a_stale_child_stamp_is_refused() {
    let fake = tree_fake();
    let seen = stamp(&fake, 4);
    let answer = same(&fake, "/p/2/archive", 2, &[("archive", "1")]);
    assert_redirect(&answer, "/p/2?msg=project-archived");
    let child = |id: u32| fake.project(nota_core::agenda::model::ProjectId::new(id).expect("id"));
    assert!(child(4).expect("Garden").archived && child(5).expect("Cellar").archived);
    let late = post(
        &fake,
        "/p/4/parent",
        SAME,
        &form(&[("changed", seen.as_str()), ("parent", "")]),
    );
    assert!(
        late.text().contains(strings::PROJECT_CHANGED_SINCE_TEXT),
        "{}",
        late.text()
    );
    assert_eq!(parent_of(&fake, 4), Some(2), "nothing saved");
    let back = same(&fake, "/p/2/archive", 2, &[("archive", "0")]);
    assert_redirect(&back, "/p/2?msg=project-restored");
    assert!(
        child(4).expect("Garden").archived,
        "a restore cascades nowhere"
    );
}

#[test]
fn deleting_or_merging_a_parent_says_so_and_lifts_its_sub_projects() {
    let fake = tree_fake();
    let confirm = get(&fake, "/p/2/delete").text();
    assert!(
        confirm.contains(&strings::sub_projects_lifted(2)),
        "{confirm}"
    );
    let picker = get(&fake, "/p/2/merge").text();
    assert!(picker.contains(&strings::sub_projects_lifted(2)));
    assert!(
        !get(&fake, "/p/4/delete").text().contains("sub-project"),
        "a sub-project has none to lift"
    );
    let answer = same(&fake, "/p/2/delete", 2, &[]);
    assert_redirect(&answer, "/projects?msg=project-deleted");
    assert_eq!(parent_of(&fake, 4), None);
    assert_eq!(parent_of(&fake, 5), None);
    let fake = tree_fake();
    let answer = same(&fake, "/p/2/merge", 2, &[("into", "6")]);
    assert_redirect(&answer, "/p/6?msg=project-merged");
    assert_eq!(
        parent_of(&fake, 4),
        None,
        "lifted, not moved under the target"
    );
}

#[test]
fn the_names_of_sub_projects_are_escaped() {
    let fake = tree_fake();
    fake.add_project(9, HOSTILE, false);
    fake.add_sub_project(9, 6);
    let list = get(&fake, "/projects").text();
    assert!(list.contains(ESCAPED) && !list.contains(HOSTILE));
    let detail = get(&fake, "/p/6").text();
    assert!(detail.contains(ESCAPED) && !detail.contains(HOSTILE));
    let child = get(&fake, "/p/9").text();
    assert!(child.contains(ESCAPED) && !child.contains(HOSTILE));
}
