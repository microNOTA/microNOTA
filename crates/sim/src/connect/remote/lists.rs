// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The task lists of a [`FakeRemote`]: the other user makes, renames and
//! deletes lists and moves a task between them; the device reads the listing (`Order::Lists`), makes a list
//! (`Put::MakeList`) and renames one (`Put::RenameList`). A list has an id (`l<n>`), a name and, when the remote is `timed`,
//! the time of its last change. A deleted list takes its items with it (each becomes a deletion in the feed). An item
//! moved by `move_item` gets a new id, as Microsoft To Do and Google Tasks do.

use std::collections::BTreeMap;

use nota_core::connect::conv::{Pushed, Refusal, RemoteItem, RemoteRef};
use nota_core::connect::{Reason, RemoteList};
use nota_core::UnixSecs;

use super::{FakeRemote, Put};

#[derive(Debug, Clone)]
struct HeldList {
    name: String,
    changed: Option<UnixSecs>,
}

#[derive(Debug, Clone, Default)]
pub(super) struct ListTable {
    lists: BTreeMap<u64, HeldList>,
    next: u64,
}

fn id_text(n: u64) -> String {
    format!("l{n}")
}

fn parse_id(id: &str) -> Option<u64> {
    id.strip_prefix('l')?.parse().ok()
}

impl ListTable {
    fn get(&mut self, id: &str) -> Option<&mut HeldList> {
        self.lists.get_mut(&parse_id(id)?)
    }
}

impl FakeRemote {
    /// The other user makes a list; its id.
    pub fn add_list(&mut self, name: &str) -> String {
        let changed = self.stamp(false);
        self.lists.next += 1;
        let n = self.lists.next;
        self.lists.lists.insert(
            n,
            HeldList {
                name: name.to_owned(),
                changed,
            },
        );
        id_text(n)
    }

    /// The other user renames a list. `false`: no such list.
    pub fn rename_list(&mut self, id: &str, name: &str) -> bool {
        let changed = self.stamp(false);
        let Some(list) = self.lists.get(id) else {
            return false;
        };
        list.name = name.to_owned();
        list.changed = changed;
        true
    }

    /// The other user deletes a list and, with it, every item in it. `false`: no such list.
    pub fn remove_list(&mut self, id: &str) -> bool {
        let Some(n) = parse_id(id) else {
            return false;
        };
        if self.lists.lists.remove(&n).is_none() {
            return false;
        }
        let inside: Vec<String> = self
            .items
            .iter()
            .filter(|(_, h)| !h.deleted && h.fields.list.as_deref() == Some(id))
            .map(|(item, _)| item.clone())
            .collect();
        for item in inside {
            self.tombstone(&item);
        }
        true
    }

    /// The other user moves an item to another list: the old one is deleted and a new one (with a new id) appears, as To
    /// Do and Google Tasks do. `None`: no such live item or list.
    pub fn move_item(&mut self, id: &str, list: &str) -> Option<RemoteRef> {
        parse_id(list).filter(|n| self.lists.lists.contains_key(n))?;
        let mut fields = self.fields(id)?.clone();
        fields.list = Some(list.to_owned());
        self.tombstone(id);
        Some(self.insert(None, fields))
    }

    /// The live lists in the order they were made, as the page's request would list them.
    pub fn lists(&self) -> Vec<RemoteList> {
        self.lists
            .lists
            .iter()
            .map(|(n, l)| RemoteList {
                id: id_text(*n),
                name: l.name.clone(),
                changed: l.changed,
            })
            .collect()
    }

    /// The items of a list, for a test that checks where a task ended up.
    pub fn items_in(&self, list: &str) -> Vec<RemoteItem> {
        self.ids()
            .into_iter()
            .filter(|id| {
                self.fields(id)
                    .is_some_and(|f| f.list.as_deref() == Some(list))
            })
            .filter_map(|id| self.item(id))
            .collect()
    }

    /// One list put: `Ok((pushed, changed))` as for an item.
    pub(super) fn apply_list(&mut self, put: &Put) -> Result<(Pushed, bool), Refusal> {
        let refuse = |id: &str, reason| {
            Err(Refusal {
                id: id.to_owned(),
                reason,
            })
        };
        match put {
            Put::MakeList { key, name } => {
                let id = self.add_list(name);
                Ok((self.list_pushed(key, &id), true))
            }
            Put::RenameList { id, name } => {
                if !self.rename_list(id, name) {
                    return refuse(id, Reason::Conflict);
                }
                Ok((self.list_pushed(id, id), true))
            }
            _ => unreachable!("an item put"),
        }
    }

    fn list_pushed(&self, key: &str, id: &str) -> Pushed {
        Pushed {
            key: key.to_owned(),
            remote: Some(RemoteRef::new(id, &format!("v{}", self.counter))),
            occ: None,
        }
    }
}
