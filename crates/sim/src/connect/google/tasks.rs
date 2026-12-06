// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Tasks API of the fake: `tasklists` (list, insert, get, patch, delete), `tasks.list` (`updatedMin`, `showCompleted`,
//! `showDeleted`, `showHidden`, pages), `tasks.insert` (no client id: the same body twice is two tasks), `get`, `patch` and
//! `delete` (a deleted task stays listed with `deleted: true`).

use nota_core::connect::conv::Verb;
use serde_json::{json, Value};

use super::json::{apply_task, etag, list_json, task_json};
use super::page::{fingerprint, page};
use super::store::{Slot, Task, TaskList};
use super::wire::pair;
use super::{flag, gerr, instant, invalid, not_found, required, Call, FakeGoogle, Out};

impl FakeGoogle {
    // ---- task lists

    pub(super) fn lists_op(&mut self, call: &Call<'_>) -> Out {
        match call.verb {
            Verb::Get => self.lists_list(call),
            Verb::Post => self.list_insert(call),
            _ => FakeGoogle::method_not_allowed(),
        }
    }

    fn lists_list(&self, call: &Call<'_>) -> Out {
        match self.try_lists_list(call) {
            Ok(out) | Err(out) => out,
        }
    }

    fn try_lists_list(&self, call: &Call<'_>) -> Result<Out, Out> {
        FakeGoogle::only(call, &["maxResults", "pageToken"])?;
        let size = self.page_size(call, 20, 100)?;
        let items: Vec<(String, Value)> = self
            .lists
            .iter()
            .enumerate()
            .map(|(i, l)| (format!("{i:08}"), list_json(l, 0)))
            .collect();
        let print = fingerprint(&call.segs.join("/"), &call.query);
        let (items, next) = page(items, pair(&call.query, "pageToken"), print, size, 0)?;
        let mut body = json!({
            "kind": "tasks#taskLists",
            "etag": "\"MTY4ODA5ODY5Mg\"",
            "items": items,
        });
        if let Some(next) = next {
            body["nextPageToken"] = Value::String(next);
        }
        Ok(Out::json(200, &body))
    }

    /// The title a list body carries, checked against the limit.
    fn body_title(&self, call: &Call<'_>, needed: bool) -> Result<Option<String>, Out> {
        let body = self.json_body(call)?;
        let Value::Object(map) = &body else {
            return Err(invalid("Invalid JSON payload received."));
        };
        let mut title = None;
        for (name, value) in map {
            match name.as_str() {
                "title" => {
                    let text = value
                        .as_str()
                        .ok_or_else(|| invalid("Invalid value for: title"))?;
                    if text.chars().count() > self.title_max {
                        return Err(invalid("Invalid value for: title is too long."));
                    }
                    title = Some(text.to_owned());
                }
                "kind" | "id" | "etag" | "updated" | "selfLink" => {}
                other => {
                    return Err(invalid(&format!(
                    "Invalid JSON payload received. Unknown name \"{other}\": Cannot find field."
                )))
                }
            }
        }
        if needed && title.is_none() {
            return Err(required("Required: title."));
        }
        Ok(title)
    }

    fn list_insert(&mut self, call: &Call<'_>) -> Out {
        if let Err(out) = FakeGoogle::only(call, &[]) {
            return out;
        }
        let title = match self.body_title(call, true) {
            Ok(t) => t.unwrap_or_default(),
            Err(out) => return out,
        };
        let id = self.add_list(&title);
        self.lists
            .iter()
            .find(|l| l.id == id)
            .map_or_else(not_found, |l| Out::json(200, &list_json(l, 0)))
    }

    pub(super) fn list_op(&mut self, call: &Call<'_>, id: &str) -> Out {
        if let Err(out) = FakeGoogle::only(call, &[]) {
            return out;
        }
        let Some(list) = self.lists.iter().find(|l| l.id == id).cloned() else {
            return not_found();
        };
        match call.verb {
            Verb::Get => Out::json(200, &list_json(&list, 0)),
            Verb::Delete => {
                self.remove_list(id);
                Out::status(204)
            }
            Verb::Patch => {
                let title = match self.body_title(call, false) {
                    Ok(t) => t,
                    Err(out) => return out,
                };
                if let Some(title) = title {
                    self.rename_list(id, &title);
                }
                self.lists
                    .iter()
                    .find(|l| l.id == id)
                    .map_or_else(not_found, |l: &TaskList| Out::json(200, &list_json(l, 0)))
            }
            _ => FakeGoogle::method_not_allowed(),
        }
    }

    // ---- tasks

    pub(super) fn tasks_op(&mut self, call: &Call<'_>, list: &str) -> Out {
        if !self.tasks.contains_key(list) {
            return not_found();
        }
        match call.verb {
            Verb::Get => self.tasks_list(call, list),
            Verb::Post => self.task_insert(call, list),
            _ => FakeGoogle::method_not_allowed(),
        }
    }

    fn tasks_list(&self, call: &Call<'_>, list: &str) -> Out {
        match self.try_tasks_list(call, list) {
            Ok(out) | Err(out) => out,
        }
    }

    fn try_tasks_list(&self, call: &Call<'_>, list: &str) -> Result<Out, Out> {
        const NAMES: [&str; 6] = [
            "maxResults",
            "pageToken",
            "showCompleted",
            "showDeleted",
            "showHidden",
            "updatedMin",
        ];
        FakeGoogle::only(call, &NAMES)?;
        let completed = flag(call, "showCompleted", true)?;
        let deleted = flag(call, "showDeleted", false)?;
        let hidden = flag(call, "showHidden", false)?;
        let updated_min = instant(call, "updatedMin")?;
        let size = self.page_size(call, 20, 100)?;
        let set = self.tasks.get(list).ok_or_else(not_found)?;
        let items: Vec<(String, Value)> = set
            .values()
            .filter(|s| deleted || !s.gone)
            .filter(|s| hidden || !s.value.hidden)
            .filter(|s| completed || s.value.status != "completed")
            .filter(|s| updated_min.is_none_or(|min| s.value.updated >= min * 1_000))
            .map(|s| {
                (
                    format!("{}|{}", s.value.position, s.value.id),
                    task_json(s, list),
                )
            })
            .collect();
        let print = fingerprint(&call.segs.join("/"), &call.query);
        let (items, next) = page(
            items,
            pair(&call.query, "pageToken"),
            print,
            size,
            self.empty_pages,
        )?;
        let mut body = json!({
            "kind": "tasks#tasks",
            "etag": format!("\"{}\"", self.now),
            "items": items,
        });
        if let Some(next) = next {
            body["nextPageToken"] = Value::String(next);
        }
        Ok(Out::json(200, &body))
    }

    fn task_out(slot: &Slot<Task>, list: &str) -> Out {
        let mut out = Out::json(200, &task_json(slot, list));
        out.etag = Some(etag(slot.seq, slot.value.updated));
        out
    }

    fn task_insert(&mut self, call: &Call<'_>, list: &str) -> Out {
        if let Err(out) = FakeGoogle::only(call, &["parent", "previous"]) {
            return out;
        }
        let parent = pair(&call.query, "parent").map(str::to_owned);
        if let Some(parent) = &parent {
            if self.task(list, parent).is_none() {
                return invalid("Invalid value for: parent");
            }
        }
        let body = match self.json_body(call) {
            Ok(b) => b,
            Err(out) => return out,
        };
        let mut task = Task::new("");
        if let Err(out) = apply_task(&mut task, &body, self.now, self.title_max, self.notes_max) {
            return out;
        }
        task.parent = parent;
        let id = self.add_task(list, task);
        match self.tasks.get(list).and_then(|s| s.get(&id)) {
            Some(slot) => FakeGoogle::task_out(slot, list),
            None => not_found(),
        }
    }

    pub(super) fn task_op(&mut self, call: &Call<'_>, list: &str, id: &str) -> Out {
        if let Err(out) = FakeGoogle::only(call, &[]) {
            return out;
        }
        let Some(slot) = self.tasks.get(list).and_then(|s| s.get(id)).cloned() else {
            return not_found();
        };
        match call.verb {
            Verb::Get => FakeGoogle::task_out(&slot, list),
            Verb::Patch | Verb::Delete => {
                if slot.gone {
                    return not_found();
                }
                let current = etag(slot.seq, slot.value.updated);
                if let Some(out) = FakeGoogle::precondition(call, &current) {
                    return out;
                }
                if call.verb == Verb::Delete {
                    self.remove_task(list, id);
                    return Out::status(204);
                }
                self.task_patch(call, list, &slot, id)
            }
            _ => FakeGoogle::method_not_allowed(),
        }
    }

    fn task_patch(&mut self, call: &Call<'_>, list: &str, slot: &Slot<Task>, id: &str) -> Out {
        let body = match self.json_body(call) {
            Ok(b) => b,
            Err(out) => return out,
        };
        let mut task = slot.value.clone();
        if let Err(out) = apply_task(&mut task, &body, self.now, self.title_max, self.notes_max) {
            return out;
        }
        self.edit_task(list, id, |t| *t = task);
        match self.tasks.get(list).and_then(|s| s.get(id)) {
            Some(now) => FakeGoogle::task_out(now, list),
            None => gerr(500, "backendError", "Internal Error"),
        }
    }
}
