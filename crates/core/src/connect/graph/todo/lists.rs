// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The To Do lists the account offers, for the choose step and the renames: `GET todo/lists/delta` asked without a token (so
//! it lists every list), pages followed to the `deltaLink`, the default list first, the list of flagged mail left out (its
//! tasks are mail flags, not tasks to sync).

use std::fmt;

use serde::de::IgnoredAny;
use serde::Deserialize;

use super::super::wire::{Api, Page, Text};
use super::io::Inbox;
use crate::connect::conv::{
    Answer, Class, Conversation, Ctx, Failure, Flow, Head, NoHook, Op, Request, Step,
};
use crate::connect::lists::RemoteList;
use crate::connect::run::{Fault, Listing};
use crate::connect::{Kind, Problem};

/// Pages of lists followed at most (an account has a handful of lists).
const PAGES_MAX: usize = 10;

/// To Do's name for the list its default tasks go to, and for the list of flagged mail.
const DEFAULT: &str = "defaultList";
const FLAGGED: &str = "flaggedEmails";

#[derive(Deserialize)]
struct RawList<'a> {
    #[serde(borrow, default)]
    id: Option<Text<'a>>,
    #[serde(rename = "displayName", borrow, default)]
    name: Option<Text<'a>>,
    #[serde(rename = "wellknownListName", borrow, default)]
    wellknown: Option<Text<'a>>,
    #[serde(rename = "@removed", default)]
    removed: Option<IgnoredAny>,
}

enum Run {
    Send(Request),
    Waiting,
    Retry(Class),
    Over,
}

/// The lists of the account.
pub struct Lists {
    api: Api,
    pages: usize,
    found: Vec<(bool, RemoteList)>,
    run: Run,
    failed: Option<Class>,
    reported: bool,
    current: Option<Request>,
    inbox: Inbox,
}

impl fmt::Debug for Lists {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Lists({} found)", self.found.len())
    }
}

impl Lists {
    pub fn new(api: Api) -> Option<Lists> {
        let first = api.get("/todo/lists/delta").ok()?;
        Some(Lists {
            api,
            pages: 0,
            found: Vec::new(),
            run: Run::Send(first),
            failed: None,
            reported: false,
            current: None,
            inbox: Inbox::new(),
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
        for raw in &page.value {
            let (Some(id), Some(name)) = (&raw.id, &raw.name) else {
                continue;
            };
            let kind = raw.wellknown.as_ref().map_or("", Text::as_str);
            if raw.removed.is_some() || id.as_str().is_empty() || kind == FLAGGED {
                continue;
            }
            self.found.push((
                kind == DEFAULT,
                RemoteList {
                    id: id.as_str().to_owned(),
                    name: name.as_str().to_owned(),
                    changed: None,
                },
            ));
        }
        self.pages += 1;
        match page.next {
            Some(next) if self.pages < PAGES_MAX => match self.api.link(next.as_str()) {
                Ok(request) => self.run = Run::Send(request),
                Err(_) => self.fail(Class::Problem(Problem::Server)),
            },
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
            kind: Kind::Microsoft,
            op: Op::Read,
        };
        match self.inbox.class(ctx, &NoHook) {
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
        // the default list first, the rest as the account lists them
        let (first, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.found)
            .into_iter()
            .partition(|(default, _)| *default);
        Ok(first
            .into_iter()
            .chain(rest)
            .map(|(_, list)| list)
            .collect())
    }
}
