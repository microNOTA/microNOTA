// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The calendars the account offers, for the choose step: `GET calendars`, the ones the user may write to (`canEdit`), the
//! default calendar first, pages followed.

use std::fmt;

use serde::Deserialize;

use super::super::wire::{Api, Page, Text};
use crate::connect::conv::{
    Answer, Class, Conversation, Ctx, Failure, Flow, Head, NoHook, Op, Probe, Request, Step,
};
use crate::connect::lists::RemoteList;
use crate::connect::run::{Fault, Listing};
use crate::connect::{Kind, Problem};
use crate::pause;

/// Pages of calendars followed at most (an account has a handful of calendars).
const PAGES_MAX: usize = 10;

#[derive(Deserialize)]
struct RawCalendar<'a> {
    #[serde(borrow, default)]
    id: Option<Text<'a>>,
    #[serde(borrow, default)]
    name: Option<Text<'a>>,
    #[serde(rename = "canEdit", default)]
    can_edit: Option<bool>,
    #[serde(rename = "isDefaultCalendar", default)]
    default: Option<bool>,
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
    probe: Probe,
    head: Option<Head>,
    body: Vec<u8>,
}

impl fmt::Debug for Calendars {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Calendars({} found)", self.found.len())
    }
}

impl Calendars {
    pub fn new(api: Api) -> Option<Calendars> {
        let first = api.get("/calendars").ok()?;
        Some(Calendars {
            api,
            pages: 0,
            found: Vec::new(),
            run: Run::Send(first),
            failed: None,
            reported: false,
            current: None,
            probe: Probe::new(),
            head: None,
            body: Vec::new(),
        })
    }

    fn fail(&mut self, class: Class) {
        self.failed = Some(class);
        self.run = Run::Over;
    }

    fn page(&mut self) {
        let body = std::mem::take(&mut self.body);
        let Ok(page) = serde_json::from_slice::<Page<'_, RawCalendar<'_>>>(&body) else {
            return self.fail(Class::Problem(Problem::Server));
        };
        for raw in &page.value {
            let (Some(id), Some(name)) = (&raw.id, &raw.name) else {
                continue;
            };
            if raw.can_edit == Some(false) || id.as_str().is_empty() {
                continue;
            }
            self.found.push((
                raw.default == Some(true),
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

impl Answer for Calendars {
    fn head(&mut self, head: &Head) -> Flow {
        self.head = Some(head.clone());
        self.probe.head(head)
    }

    fn piece(&mut self, bytes: &[u8]) -> Flow {
        pause::point();
        let flow = self.probe.piece(bytes);
        let ok = self
            .head
            .as_ref()
            .is_some_and(|h| (200..300).contains(&h.status));
        if ok && flow == Flow::Read {
            self.body.extend_from_slice(bytes);
        }
        flow
    }
}

impl Conversation for Calendars {
    fn step(&mut self) -> Step {
        match std::mem::replace(&mut self.run, Run::Waiting) {
            Run::Send(request) => {
                self.current = Some(request.clone());
                self.probe = Probe::new();
                self.head = None;
                self.body.clear();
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
        let Some(head) = self.head.clone() else {
            return self.failed(Failure::Malformed);
        };
        if self.probe.exceeded() {
            return self.fail(Class::Problem(Problem::Server));
        }
        let ctx = Ctx {
            kind: Kind::Microsoft,
            op: Op::Read,
        };
        match self.probe.class(ctx, &NoHook) {
            Class::Ok if (200..300).contains(&head.status) => self.page(),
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
                status: self.head.as_ref().map(|h| h.status),
            });
        }
        // the default calendar first, the rest as the account lists them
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
