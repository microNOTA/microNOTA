// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The memo's open copy, `R0000123.ORG`.

use serde_json::Value;

use super::fixture::rich;
use crate::agenda::journal::result_json;
use crate::agenda::model::TaskId;
use crate::recording::RecordingId;

fn rid(n: u32) -> RecordingId {
    RecordingId::new(n).unwrap()
}

fn parsed(text: &str) -> Value {
    serde_json::from_str(text).expect("the file is JSON")
}

#[test]
fn the_open_copy_names_what_the_memo_made() {
    let (a, _) = rich();
    let text = result_json(&a, rid(7)).expect("memo 7 is in the agenda");
    assert!(text.ends_with("}\n"), "one final newline");
    assert!(text.contains("\n  \"title\""), "pretty, two-space indent");
    let v = parsed(&text);
    assert_eq!(v["memo"], 7);
    assert_eq!(v["title"], "Memo 7");
    assert_eq!(v["summary"][1], "Second point");
    assert_eq!(v["people"][0], "Ana");
    assert_eq!(v["tags"], serde_json::json!(["calls"]));
    assert_eq!(v["projects"], serde_json::json!(["Home & Garden"]));
    assert_eq!(v["tasks"][0]["title"], "Call the plumber");
    assert_eq!(v["tasks"][0]["id"], 3);
    assert_eq!(v["events"][0]["title"], "Plumber visit");
    assert_eq!(v["events"][0]["start_date"], "2026-10-27");
    assert_eq!(v["changes"][0]["kind"], "done");
    assert_eq!(v["questions"][0]["text"], "Which one?");
    assert_eq!(v["notes"][0], "Cut one task: too many");
    assert_eq!(v["model"], "test-model");
    assert_eq!(v["schema"], 2);
    assert_eq!(v["at"], 200);
}

#[test]
fn an_unknown_memo_has_no_open_copy() {
    let (a, _) = rich();
    assert_eq!(result_json(&a, rid(8)), None);
}

#[test]
fn an_item_deleted_since_is_left_out() {
    let (mut a, _) = rich();
    a.remove_task(TaskId::new(3).unwrap());
    let v = parsed(&result_json(&a, rid(7)).unwrap());
    assert_eq!(v["tasks"], serde_json::json!([]));
    assert_eq!(v["events"].as_array().map(Vec::len), Some(1));
}

#[test]
fn the_same_agenda_gives_the_same_text() {
    let (a, _) = rich();
    assert_eq!(result_json(&a, rid(7)), result_json(&a, rid(7)));
}
