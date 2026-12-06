// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Graph's To Do side of the fake: `me/todo/lists` (list, create, rename, delete, delta) and `…/lists/{id}/tasks` (create with
//! `linkedResources`, read, `PATCH`, `DELETE`, delta with `$expand=linkedResources`, and `…/linkedResources` on its own).
//! The default list and the flagged-mail list cannot be deleted.

use nota_core::connect::conv::Verb;
use serde_json::{json, Value};

use super::api::{not_found, Call};
use super::delta::expands;
use super::json::{
    apply_task, linked_of, linked_value, list_json, list_name, removed_json, task_json, View,
};
use super::store::{Slot, Task};
use super::{gerr, FakeGraph, Out, Route, GRAPH_HOST};

fn bad(text: &str) -> Out {
    gerr(400, "BadRequest", text)
}

fn not_allowed() -> Out {
    gerr(405, "ErrorInvalidMethod", "The method is not allowed.")
}

impl FakeGraph {
    pub(super) fn todo(&mut self, call: &Call<'_>, route: Route, s: &[&str]) -> Out {
        match (route, call.verb, s) {
            (Route::Lists, Verb::Get, _) => self.lists_all(),
            (Route::Lists, Verb::Post, _) => self.create_list(call),
            (Route::ListsDelta, Verb::Get, _) => {
                self.delta_out(&self.lists, "ls", call, None, |id, slot, _, _| {
                    Some(if slot.gone {
                        removed_json(id, "deleted")
                    } else {
                        list_json(id, slot)
                    })
                })
            }
            (Route::List, _, [_, _, list]) => self.list_op(call, list),
            (Route::Tasks, Verb::Get, [_, _, list, _]) => self.tasks_all(call, list),
            (Route::Tasks, Verb::Post, [_, _, list, _]) => self.create_task(call, list),
            (Route::TasksDelta, Verb::Get, [_, _, list, _, _]) => self.tasks_delta(call, list),
            (Route::Task, _, [_, _, list, _, id]) => self.task_op(call, list, id),
            (Route::Linked, _, [_, _, list, _, id, _]) => self.linked_op(call, list, id),
            _ => not_allowed(),
        }
    }

    fn list_slot(&self, list: &str) -> Result<Slot<super::store::ListMeta>, Out> {
        self.lists
            .slots
            .get(list)
            .filter(|s| !s.gone)
            .cloned()
            .ok_or_else(not_found)
    }

    fn task_slot(&self, list: &str, id: &str) -> Result<Slot<Task>, Out> {
        self.list_slot(list)?;
        self.tasks
            .get(list)
            .and_then(|c| c.slots.get(id))
            .filter(|s| !s.gone)
            .cloned()
            .ok_or_else(not_found)
    }

    fn lists_all(&self) -> Out {
        let value: Vec<Value> = self
            .lists
            .slots
            .iter()
            .filter(|(_, s)| !s.gone)
            .map(|(id, s)| list_json(id, s))
            .collect();
        Out::json(
            200,
            &json!({"@odata.context": format!("https://{GRAPH_HOST}/v1.0/$metadata#me/todo/lists"), "value": value}),
        )
    }

    fn list_answer(&self, status: u16, id: &str, slot: &Slot<super::store::ListMeta>) -> Out {
        let mut out = Out::json(status, &list_json(id, slot));
        out.etag = Some(FakeGraph::etag_of(slot.seq));
        out
    }

    fn create_list(&mut self, call: &Call<'_>) -> Out {
        let body = match self.json_body(call) {
            Ok(b) => b,
            Err(out) => return out,
        };
        let name = match list_name(&body, self.title_max) {
            Ok(Some(n)) => n,
            Ok(None) => return bad("The displayName of a list is required."),
            Err(out) => return out,
        };
        let id = self.add_list(&name);
        match self.list_slot(&id) {
            Ok(slot) => self.list_answer(201, &id, &slot),
            Err(out) => out,
        }
    }

    fn list_op(&mut self, call: &Call<'_>, list: &str) -> Out {
        let slot = match self.list_slot(list) {
            Ok(s) => s,
            Err(out) => return out,
        };
        if call.verb == Verb::Get {
            return self.list_answer(200, list, &slot);
        }
        if let Some(out) = FakeGraph::precondition(call, slot.seq) {
            return out;
        }
        match call.verb {
            Verb::Delete => {
                if slot.value.wellknown != "none" {
                    return gerr(
                        403,
                        "ErrorAccessDenied",
                        "Access is denied. Check credentials and try again.",
                    );
                }
                self.remove_list(list);
                Out::status(204)
            }
            Verb::Patch => {
                let body = match self.json_body(call) {
                    Ok(b) => b,
                    Err(out) => return out,
                };
                match list_name(&body, self.title_max) {
                    Ok(Some(name)) => {
                        self.rename_list(list, &name);
                    }
                    Ok(None) => {}
                    Err(out) => return out,
                }
                match self.list_slot(list) {
                    Ok(now) => self.list_answer(200, list, &now),
                    Err(out) => out,
                }
            }
            _ => not_allowed(),
        }
    }

    fn tasks_all(&self, call: &Call<'_>, list: &str) -> Out {
        if let Err(out) = self.list_slot(list) {
            return out;
        }
        let view = match self.view(call) {
            Ok(v) => v,
            Err(out) => return out,
        };
        let value: Vec<Value> = self
            .tasks
            .get(list)
            .map(|c| {
                c.slots
                    .values()
                    .filter(|s| !s.gone)
                    .map(|s| task_json(s, &view))
                    .collect()
            })
            .unwrap_or_default();
        Out::json(200, &json!({"value": value}))
    }

    fn tasks_delta(&self, call: &Call<'_>, list: &str) -> Out {
        if let Err(out) = self.list_slot(list) {
            return out;
        }
        let Some(coll) = self.tasks.get(list) else {
            return not_found();
        };
        let view = match self.view(call) {
            Ok(v) => View {
                linked: v.linked || expands(call),
                ..v
            },
            Err(out) => return out,
        };
        self.delta_out(coll, &format!("tk/{list}"), call, None, |id, slot, _, _| {
            Some(if slot.gone {
                removed_json(id, "deleted")
            } else {
                task_json(slot, &view)
            })
        })
    }

    fn task_answer(&self, status: u16, slot: &Slot<Task>, view: &View) -> Out {
        let mut out = Out::json(status, &task_json(slot, view));
        out.etag = Some(FakeGraph::etag_of(slot.seq));
        out
    }

    fn create_task(&mut self, call: &Call<'_>, list: &str) -> Out {
        if let Err(out) = self.list_slot(list) {
            return out;
        }
        let body = match self.json_body(call) {
            Ok(b) => b,
            Err(out) => return out,
        };
        if body.get("title").is_none() {
            return bad("The title of a task is required.");
        }
        let mut task = Task::new("");
        if let Err(out) = apply_task(
            &mut task,
            &body,
            self.title_max,
            self.now,
            self.inline_linked,
        ) {
            return out;
        }
        let id = self.add_task(list, task);
        let view = View {
            linked: true,
            ..View::default()
        };
        match self.task_slot(list, &id) {
            Ok(slot) => self.task_answer(201, &slot, &view),
            Err(out) => out,
        }
    }

    fn task_op(&mut self, call: &Call<'_>, list: &str, id: &str) -> Out {
        let view = match self.view(call) {
            Ok(v) => v,
            Err(out) => return out,
        };
        let slot = match self.task_slot(list, id) {
            Ok(s) => s,
            Err(out) => return out,
        };
        if call.verb == Verb::Get {
            return self.task_answer(200, &slot, &view);
        }
        if let Some(out) = FakeGraph::precondition(call, slot.seq) {
            return out;
        }
        match call.verb {
            Verb::Delete => {
                self.remove_task(list, id);
                Out::status(204)
            }
            Verb::Patch => {
                let body = match self.json_body(call) {
                    Ok(b) => b,
                    Err(out) => return out,
                };
                let mut task = slot.value.clone();
                if let Err(out) = apply_task(&mut task, &body, self.title_max, self.now, false) {
                    return out;
                }
                self.edit_task(list, id, |t| *t = task);
                match self.task_slot(list, id) {
                    Ok(now) => self.task_answer(200, &now, &view),
                    Err(out) => out,
                }
            }
            _ => not_allowed(),
        }
    }

    fn linked_op(&mut self, call: &Call<'_>, list: &str, id: &str) -> Out {
        let slot = match self.task_slot(list, id) {
            Ok(s) => s,
            Err(out) => return out,
        };
        if call.verb == Verb::Get {
            let value: Vec<Value> = slot.value.linked.iter().map(linked_value).collect();
            return Out::json(200, &json!({"value": value}));
        }
        if call.verb != Verb::Post {
            return not_allowed();
        }
        let body = match self.json_body(call) {
            Ok(b) => b,
            Err(out) => return out,
        };
        let mut linked = match linked_of(&body) {
            Ok(l) => l,
            Err(out) => return out,
        };
        self.ids += 1;
        linked.id = format!("link-{}", self.ids);
        let reply = linked_value(&linked);
        self.edit_task(list, id, |t| t.linked.push(linked));
        Out::json(201, &reply)
    }
}
