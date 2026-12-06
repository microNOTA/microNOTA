// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What discovery takes from a `multistatus`: the principal, the calendar homes and the calendar collections, read from
//! `text::xml` events.
//!
//! A property's value arrives before the `status` that says whether it holds, so a `propstat` is kept aside and merged into its
//! response only when its status is a success (a `404` propstat names the properties the server does not have). Memory is
//! bounded here, not in the scanner: at most [`ROWS_MAX`] collections and [`HOMES_MAX`] homes are kept, the rest of an answer
//! is read and dropped.

use crate::connect::ID_MAX;
use crate::connect::NAME_MAX;
use crate::text::pct;
use crate::text::xml::{Component, Event, Privilege, Prop, Reject, ResourceType};

/// Collections kept from one answer.
pub(super) const ROWS_MAX: usize = 64;
/// Calendar homes kept from one answer.
pub(super) const HOMES_MAX: usize = 4;
/// Components and privileges kept per collection (the lists are short; the rest says nothing new).
const LIST_MAX: usize = 16;

/// A calendar collection as one response described it.
#[derive(Debug, Default, Clone)]
pub(super) struct Row {
    pub href: String,
    pub name: Option<String>,
    pub token: Option<String>,
    pub comps: Vec<Component>,
    pub privs: Vec<Privilege>,
}

impl Row {
    /// Whether the server may be asked to write there. A listing without privileges says nothing: the collection is
    /// offered, and a refused write later shows as a permission problem.
    pub fn writable(&self) -> bool {
        self.privs.is_empty()
            || self.privs.iter().any(|p| {
                matches!(
                    p,
                    Privilege::All | Privilege::Write | Privilege::WriteContent | Privilege::Bind
                )
            })
    }

    /// `supported-calendar-component-set` is optional and means every component when it is absent.
    pub fn events(&self) -> bool {
        self.comps.is_empty() || self.comps.contains(&Component::VEvent)
    }

    pub fn tasks(&self) -> bool {
        self.comps.is_empty() || self.comps.contains(&Component::VTodo)
    }

    /// The name the page shows: the display name, else the last part of the address, else a word.
    pub fn title(&self) -> String {
        let named = self.name.as_deref().map(str::trim).unwrap_or_default();
        if !named.is_empty() {
            return clip(named);
        }
        let last = self
            .href
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .unwrap_or_default();
        match pct::decode(last, NAME_MAX) {
            Ok(text) if !text.trim().is_empty() => clip(text.trim()),
            _ => "Calendar".to_owned(),
        }
    }

    /// The address with its closing `/`; `None` when it does not fit the state's id (`ID_MAX`).
    pub fn id(&self) -> Option<String> {
        let mut id = self.href.clone();
        if !id.ends_with('/') {
            id.push('/');
        }
        (id.len() <= ID_MAX).then_some(id)
    }
}

fn clip(text: &str) -> String {
    let mut end = text.len().min(NAME_MAX);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}

/// The properties of one `propstat`.
#[derive(Debug, Default)]
struct Props {
    principal: Option<String>,
    homes: Vec<String>,
    name: Option<String>,
    token: Option<String>,
    resource: Option<ResourceType>,
    comps: Vec<Component>,
    privs: Vec<Privilege>,
}

/// One response as far as it is read.
#[derive(Debug, Default)]
struct Current {
    href: String,
    resource: ResourceType,
    row: Row,
}

/// Everything an answer held that discovery uses.
#[derive(Debug, Default)]
pub(super) struct Scan {
    /// `current-user-principal`, from any response.
    pub principal: Option<String>,
    pub homes: Vec<String>,
    /// Each response that is a calendar, in order.
    pub rows: Vec<Row>,
    /// The first response is a collection that is not a calendar (a home someone typed in).
    pub plain: bool,
    responses: usize,
    pending: Props,
    now: Current,
}

impl Scan {
    pub fn event(&mut self, event: Event<'_>) -> Result<(), Reject> {
        match event {
            Event::ResponseStart => self.now = Current::default(),
            Event::Href(href) => self.now.href = href.to_owned(),
            Event::PropstatStart => self.pending = Props::default(),
            Event::Text(prop, text) => self.text(prop, text),
            Event::ResourceType(kind) => self.pending.resource = Some(kind),
            Event::Component(c) if self.pending.comps.len() < LIST_MAX => {
                self.pending.comps.push(c);
            }
            Event::Privilege(p) if self.pending.privs.len() < LIST_MAX => {
                self.pending.privs.push(p);
            }
            Event::PropstatStatus(code) if (200..300).contains(&code) => self.merge(),
            Event::ResponseEnd => self.close(),
            _ => {}
        }
        Ok(())
    }

    fn text(&mut self, prop: Prop, text: &str) {
        if text.is_empty() {
            return;
        }
        let pending = &mut self.pending;
        match prop {
            Prop::CurrentUserPrincipal => {
                pending.principal.get_or_insert_with(|| text.to_owned());
            }
            Prop::CalendarHomeSet if pending.homes.len() < HOMES_MAX => {
                pending.homes.push(text.to_owned());
            }
            Prop::DisplayName => {
                pending.name.get_or_insert_with(|| text.to_owned());
            }
            Prop::SyncToken => {
                pending.token.get_or_insert_with(|| text.to_owned());
            }
            Prop::CalendarHomeSet | Prop::Etag => {}
        }
    }

    fn merge(&mut self) {
        let got = std::mem::take(&mut self.pending);
        if self.principal.is_none() {
            self.principal = got.principal;
        }
        for home in got.homes {
            if self.homes.len() < HOMES_MAX {
                self.homes.push(home);
            }
        }
        let now = &mut self.now;
        if let Some(kind) = got.resource {
            now.resource = kind;
        }
        let row = &mut now.row;
        row.name = row.name.take().or(got.name);
        row.token = row.token.take().or(got.token);
        row.comps.extend(got.comps);
        row.privs.extend(got.privs);
    }

    fn close(&mut self) {
        let now = std::mem::take(&mut self.now);
        self.responses += 1;
        if self.responses == 1 && now.resource.collection && !now.resource.calendar {
            self.plain = true;
        }
        if now.resource.calendar && self.rows.len() < ROWS_MAX {
            let mut row = now.row;
            row.href = now.href;
            self.rows.push(row);
        }
    }
}
