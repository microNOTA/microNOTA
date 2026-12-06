// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The calendars the account offers, for the choose step: `users/me/calendarList`, the ones the user may write to (`owner` or
//! `writer`), the primary calendar first, pages followed by their token.

use std::fmt;

use serde::Deserialize;

use super::super::wire::{escape, Api, Inbox, Page, Special, Text, CALENDAR};
use crate::connect::conv::{
    Answer, Class, Conversation, Ctx, Failure, Flow, Head, Op, Request, Step,
};
use crate::connect::lists::RemoteList;
use crate::connect::run::{Fault, Listing};
use crate::connect::{Kind, Problem};

/// Pages of calendars followed at most (an account has a handful of calendars).
const PAGES_MAX: usize = 10;

/// What the list is asked for: the calendars of this module's rules and nothing else of them.
const QUERY: &str = "minAccessRole=writer&maxResults=250&fields=nextPageToken,items(id,summary,summaryOverride,accessRole,primary,deleted)";

#[derive(Deserialize)]
struct RawCalendar<'a> {
    #[serde(borrow, default)]
    id: Option<Text<'a>>,
    #[serde(borrow, default)]
    summary: Option<Text<'a>>,
    #[serde(rename = "summaryOverride", borrow, default)]
    name: Option<Text<'a>>,
    #[serde(rename = "accessRole", borrow, default)]
    role: Option<Text<'a>>,
    #[serde(default)]
    primary: Option<bool>,
    #[serde(default)]
    deleted: Option<bool>,
}

enum Run {
    Send(Request),
    Waiting,
    Retry(Class),
    Over,
}

/// The calendars of the account.
pub struct Calendars {
    api: Api,
    pages: usize,
    found: Vec<(bool, RemoteList)>,
    run: Run,
    failed: Option<Class>,
    reported: bool,
    current: Option<Request>,
    inbox: Inbox,
    hook: Special,
}

impl fmt::Debug for Calendars {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Calendars({} found)", self.found.len())
    }
}

fn path(token: Option<&str>) -> String {
    match token {
        Some(token) => format!(
            "{CALENDAR}/users/me/calendarList?{QUERY}&pageToken={}",
            escape(token)
        ),
        None => format!("{CALENDAR}/users/me/calendarList?{QUERY}"),
    }
}

impl Calendars {
    pub fn new(api: Api) -> Option<Calendars> {
        let first = api.get(&path(None)).ok()?;
        Some(Calendars {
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
        let Ok(page) = serde_json::from_slice::<Page<'_, RawCalendar<'_>>>(&body) else {
            return self.fail(Class::Problem(Problem::Server));
        };
        for raw in &page.items {
            let (Some(id), Some(name)) = (&raw.id, raw.name.as_ref().or(raw.summary.as_ref()))
            else {
                continue;
            };
            let may_write = raw
                .role
                .as_ref()
                .is_some_and(|r| matches!(r.as_str(), "owner" | "writer"));
            if !may_write || raw.deleted == Some(true) || id.as_str().is_empty() {
                continue;
            }
            self.found.push((
                raw.primary == Some(true),
                RemoteList {
                    id: id.as_str().to_owned(),
                    name: name.as_str().to_owned(),
                    changed: None,
                },
            ));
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

impl Answer for Calendars {
    fn head(&mut self, head: &Head) -> Flow {
        self.inbox.head(head)
    }

    fn piece(&mut self, bytes: &[u8]) -> Flow {
        self.inbox.piece(bytes)
    }
}

impl Conversation for Calendars {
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

impl Listing for Calendars {
    fn lists(&mut self) -> Result<Vec<RemoteList>, Fault> {
        if let Some(class) = self.failed {
            return Err(Fault {
                class,
                status: self.inbox.status(),
            });
        }
        // the primary calendar first, the rest as the account lists them
        let (first, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.found)
            .into_iter()
            .partition(|(primary, _)| *primary);
        Ok(first
            .into_iter()
            .chain(rest)
            .map(|(_, list)| list)
            .collect())
    }
}
