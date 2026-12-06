// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The task lists the account offers, for the choose step: `users/@me/lists`, in the order the account gives them, pages
//! followed by their token. A list the user may not write to does not exist in Tasks (every list is the user's own).

use std::fmt;

use serde::Deserialize;

use super::super::wire::{escape, Api, Inbox, Page, Special, Text, TASKS};
use crate::connect::conv::{
    Answer, Class, Conversation, Ctx, Failure, Flow, Head, Op, Request, Step,
};
use crate::connect::lists::RemoteList;
use crate::connect::run::{Fault, Listing};
use crate::connect::{Kind, Problem};
use crate::time::UnixSecs;

use super::super::wire::Wall;

/// Pages of lists followed at most (an account has a handful of lists).
const PAGES_MAX: usize = 10;

const QUERY: &str = "maxResults=100&fields=nextPageToken,items(id,title,updated)";

#[derive(Deserialize)]
struct RawList<'a> {
    #[serde(borrow, default)]
    id: Option<Text<'a>>,
    #[serde(borrow, default)]
    title: Option<Text<'a>>,
    #[serde(borrow, default)]
    updated: Option<Text<'a>>,
}

enum Run {
    Send(Request),
    Waiting,
    Retry(Class),
    Over,
}

/// The task lists of the account.
pub struct Lists {
    api: Api,
    pages: usize,
    found: Vec<RemoteList>,
    run: Run,
    failed: Option<Class>,
    reported: bool,
    current: Option<Request>,
    inbox: Inbox,
    hook: Special,
}

impl fmt::Debug for Lists {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Lists({} found)", self.found.len())
    }
}

fn path(token: Option<&str>) -> String {
    match token {
        Some(token) => format!(
            "{TASKS}/users/@me/lists?{QUERY}&pageToken={}",
            escape(token)
        ),
        None => format!("{TASKS}/users/@me/lists?{QUERY}"),
    }
}

impl Lists {
    pub fn new(api: Api) -> Option<Lists> {
        let first = api.get(&path(None)).ok()?;
        Some(Lists {
            api,
            pages: 0,
            found: Vec::new(),
            run: Run::Send(first),
            failed: None,
            reported: false,
            current: None,
            inbox: Inbox::new(),
            hook: Special::default(),
        })
    }

    fn fail(&mut self, class: Class) {
        self.failed = Some(class);
        self.run = Run::Over;
    }

    fn page(&mut self) {
        let body = self.inbox.take();
        let Ok(page) = serde_json::from_slice::<Page<'_, RawList<'_>>>(&body) else {
            return self.fail(Class::Problem(Problem::Server));
        };
        for raw in &page.items {
            let (Some(id), Some(title)) = (&raw.id, &raw.title) else {
                continue;
            };
            if id.as_str().is_empty() {
                continue;
            }
            self.found.push(RemoteList {
                id: id.as_str().to_owned(),
                name: title.as_str().to_owned(),
                changed: raw
                    .updated
                    .as_ref()
                    .and_then(|u| Wall::parse(u.as_str()))
                    .map(|w| UnixSecs::new(w.secs - w.offset.unwrap_or(0))),
            });
        }
        self.pages += 1;
        match page.next {
            Some(next) if self.pages < PAGES_MAX => {
                match self.api.get(&path(Some(next.as_str()))) {
                    Ok(request) => self.run = Run::Send(request),
                    Err(_) => self.fail(Class::Problem(Problem::Server)),
                }
            }
            _ => self.run = Run::Over,
        }
    }
}

impl Answer for Lists {
    fn head(&mut self, head: &Head) -> Flow {
        self.inbox.head(head)
    }

    fn piece(&mut self, bytes: &[u8]) -> Flow {
        self.inbox.piece(bytes)
    }
}

impl Conversation for Lists {
    fn step(&mut self) -> Step {
        match std::mem::replace(&mut self.run, Run::Waiting) {
            Run::Send(request) => {
                self.current = Some(request.clone());
                self.inbox.reset();
                Step::Send(request)
            }
            Run::Retry(class) => {
                self.run = self.current.clone().map_or(Run::Over, Run::Send);
                Step::Failed(class)
            }
            Run::Waiting | Run::Over => {
                self.run = Run::Over;
                match (self.failed, self.reported) {
                    (Some(class), false) => {
                        self.reported = true;
                        Step::Failed(class)
                    }
                    _ => Step::Done,
                }
            }
        }
    }

    fn end(&mut self) {
        let Some(status) = self.inbox.status() else {
            return self.failed(Failure::Malformed);
        };
        if self.inbox.exceeded() {
            return self.fail(Class::Problem(Problem::Server));
        }
        let ctx = Ctx {
            kind: Kind::Google,
            op: Op::Read,
        };
        match self.inbox.class(ctx, &self.hook) {
            Class::Ok if (200..300).contains(&status) => self.page(),
            class @ Class::TryAgain { .. } => self.run = Run::Retry(class),
            Class::Problem(problem) => self.fail(Class::Problem(problem)),
            Class::Ok | Class::ItemRefused(_) => self.fail(Class::Problem(Problem::Server)),
        }
    }

    fn failed(&mut self, failure: Failure) {
        match failure.class(Op::Read) {
            Class::TryAgain { .. } if matches!(failure, Failure::TooLarge | Failure::Malformed) => {
                self.fail(Class::Problem(Problem::Server));
            }
            class @ Class::TryAgain { .. } => self.run = Run::Retry(class),
            class => self.fail(class),
        }
    }
}

impl Listing for Lists {
    fn lists(&mut self) -> Result<Vec<RemoteList>, Fault> {
        if let Some(class) = self.failed {
            return Err(Fault {
                class,
                status: self.inbox.status(),
            });
        }
        Ok(std::mem::take(&mut self.found))
    }
}
