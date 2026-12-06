// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The statistics' read of the agenda, a pure
//! function of a [`Read`] like the page's: when each task was made and done. The firmware runs it
//! on the `app` thread, the fake in a test; the months are made from the dates elsewhere
//! (`backend::Statistics::build`).
//!
//! Only numbers leave the agenda here; no title or name is read.

use super::Read;
use crate::backend::{Done, TaskDate};

/// One entry for every task on the device, in the order of their numbers. A task that is done
/// but has no instant (it was done while the clock was not set) is [`Done::Undated`].
pub fn task_dates(r: &Read) -> Vec<TaskDate> {
    r.agenda
        .tasks()
        .map(|task| TaskDate {
            created: task.created,
            done: match (task.done, task.done_at) {
                (false, _) => Done::Open,
                (true, Some(at)) => Done::At(at),
                (true, None) => Done::Undated,
            },
        })
        .collect()
}
