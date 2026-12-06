// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The undo of a drop: the old values a move
//! leaves in the redirect's query and the bar that posts them back with the new stamp. The server
//! keeps nothing: the page it shows next carries everything the undo needs, and the query is
//! read as strictly as a form (digits, dates and times of a fixed shape), so a hand-made link
//! cannot put anything else into the bar.
//!
//! `Undo::{query, of_query}` write and read the query, `form.undobar` is the bar (put in with `Html::push_after_first`).

use super::strings;
use crate::html::Html;
use crate::http::{percent_encode, Form};

/// Digits of the widest stamp the page reads back (as the forms do).
const STAMP_DIGITS: usize = 18;
/// Digits of the widest length in minutes.
const MINUTE_DIGITS: usize = 7;

/// What a move changed and how to put it back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Undo {
    /// The event's old start and end (`end` or `length`, or neither for a point), and the stamp
    /// the move left it with.
    Event {
        id: u32,
        start: String,
        end: String,
        length: String,
        seen: i64,
    },
    /// The task's old due date and the stamp the move left it with.
    Task { id: u32, date: String, seen: i64 },
}

/// `YYYY-MM-DD`, or `YYYY-MM-DDTHH:MM`: the shape only, the device judges the date.
fn when_shape(text: &str) -> bool {
    let b = text.as_bytes();
    let digits = |range: std::ops::Range<usize>| b[range].iter().all(u8::is_ascii_digit);
    match b.len() {
        10 => digits(0..4) && b[4] == b'-' && digits(5..7) && b[7] == b'-' && digits(8..10),
        16 => {
            when_shape(&text[..10])
                && b[10] == b'T'
                && digits(11..13)
                && b[13] == b':'
                && digits(14..16)
        }
        _ => false,
    }
}

fn number(text: &str, digits: usize) -> bool {
    !text.is_empty() && text.len() <= digits && text.bytes().all(|b| b.is_ascii_digit())
}

impl Undo {
    /// The path the bar posts to.
    fn action(&self) -> String {
        match self {
            Undo::Event { id, .. } => strings::move_event_path(*id),
            Undo::Task { id, .. } => strings::move_task_path(*id),
        }
    }

    /// The form fields of the undo: the move endpoint's own, naming the old values.
    fn fields(&self) -> Vec<(&'static str, String)> {
        match self {
            Undo::Event {
                start,
                end,
                length,
                seen,
                ..
            } => vec![
                (strings::F_START, start.clone()),
                (strings::F_END, end.clone()),
                (strings::F_LENGTH, length.clone()),
                (strings::F_SEEN, seen.to_string()),
            ],
            Undo::Task { date, seen, .. } => vec![
                (strings::F_DATE, date.clone()),
                (strings::F_SEEN, seen.to_string()),
            ],
        }
    }

    /// The query pairs that carry this undo through the redirect (no leading `&`).
    pub fn query(&self) -> String {
        let pairs: Vec<(&str, String)> = match self {
            Undo::Event {
                id,
                start,
                end,
                length,
                seen,
            } => vec![
                (strings::Q_UNDO, strings::UNDO_EVENT.to_string()),
                (strings::Q_UNDO_ID, id.to_string()),
                (strings::Q_UNDO_START, start.clone()),
                (strings::Q_UNDO_END, end.clone()),
                (strings::Q_UNDO_LENGTH, length.clone()),
                (strings::Q_UNDO_SEEN, seen.to_string()),
            ],
            Undo::Task { id, date, seen } => vec![
                (strings::Q_UNDO, strings::UNDO_TASK.to_string()),
                (strings::Q_UNDO_ID, id.to_string()),
                (strings::Q_UNDO_DATE, date.clone()),
                (strings::Q_UNDO_SEEN, seen.to_string()),
            ],
        };
        pairs
            .iter()
            .map(|(name, value)| [name, "=", &percent_encode(value)].concat())
            .collect::<Vec<_>>()
            .join("&")
    }

    /// The undo a query carries; `None` when any part is missing or not of the expected shape.
    pub fn of_query(query: &Form) -> Option<Undo> {
        let get = |name: &str| query.get(name);
        let id = crate::guard::parse_number(get(strings::Q_UNDO_ID)?)?;
        let seen_text = get(strings::Q_UNDO_SEEN)?;
        if !number(seen_text, STAMP_DIGITS) {
            return None;
        }
        let seen = seen_text.parse().ok()?;
        match get(strings::Q_UNDO)? {
            strings::UNDO_EVENT => {
                let start = get(strings::Q_UNDO_START)?;
                let end = get(strings::Q_UNDO_END).unwrap_or_default();
                let length = get(strings::Q_UNDO_LENGTH).unwrap_or_default();
                let ok = when_shape(start)
                    && (end.is_empty() || when_shape(end))
                    && (length.is_empty() || number(length, MINUTE_DIGITS))
                    && (end.is_empty() || length.is_empty());
                ok.then(|| Undo::Event {
                    id,
                    start: start.to_string(),
                    end: end.to_string(),
                    length: length.to_string(),
                    seen,
                })
            }
            strings::UNDO_TASK => {
                let date = get(strings::Q_UNDO_DATE)?;
                (date.len() == 10 && when_shape(date)).then(|| Undo::Task {
                    id,
                    date: date.to_string(),
                    seen,
                })
            }
            _ => None,
        }
    }

    /// The bar: a form that posts the old values back, marked as an undo so its answer offers no
    /// undo of its own.
    fn bar(&self) -> Html {
        let mut html = Html::new();
        html.raw("<form class=\"undobar\" method=\"post\" action=\"")
            .text(&self.action())
            .raw("\">");
        for (name, value) in self.fields() {
            html.raw("<input type=\"hidden\" name=\"")
                .text(name)
                .raw("\" value=\"")
                .text(&value)
                .raw("\">");
        }
        html.raw("<input type=\"hidden\" name=\"")
            .text(strings::Q_UNDO)
            .raw("\" value=\"1\"><button type=\"submit\">")
            .text(strings::UNDO_MOVE)
            .raw("</button></form>");
        html
    }
}

/// `page` with the undo bar at the top of its `main`, under the toast's place.
pub fn show(mut page: Html, undo: &Undo) -> Html {
    page.push_after_first("<main class=\"main\">", &undo.bar());
    page
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event() -> Undo {
        Undo::Event {
            id: 7,
            start: "2026-10-21T10:00".to_string(),
            end: String::new(),
            length: "45".to_string(),
            seen: 1_792_000_000,
        }
    }

    fn query_of(text: &str) -> Form {
        let request = format!("GET /calendar?{text} HTTP/1.1\r\nHost: nota.local\r\n\r\n");
        crate::http::parse(request.as_bytes())
            .expect("request")
            .query()
            .clone()
    }

    #[test]
    fn an_undo_survives_the_query() {
        for undo in [
            event(),
            Undo::Task {
                id: 3,
                date: "2026-10-22".to_string(),
                seen: 5,
            },
        ] {
            assert_eq!(Undo::of_query(&query_of(&undo.query())), Some(undo));
        }
    }

    #[test]
    fn a_query_that_is_not_ours_makes_no_bar() {
        let good = event().query();
        assert!(Undo::of_query(&query_of(&good)).is_some());
        for bad in [
            good.replace("ustart=2026-10-21T10%3A00", "ustart=%22%3E%3Cscript%3E"),
            good.replace("uid=7", "uid=0"),
            good.replace("undo=e", "undo=x"),
            good.replace("useen=1792000000", "useen=-1"),
            good.replace("ulen=45", "ulen=4x"),
            good.replace("uend=", "uend=2026-10-21"),
        ] {
            let query = query_of(&bad);
            assert_eq!(Undo::of_query(&query), None, "{bad}");
        }
        assert_eq!(Undo::of_query(&query_of("")), None);
    }

    #[test]
    fn the_bar_posts_the_old_values_to_the_move_endpoint_as_an_undo() {
        let html = show(
            {
                let mut page = Html::new();
                page.raw("<body><main class=\"main\"><p>under</p></main></body>");
                page
            },
            &event(),
        )
        .into_string();
        let bar = html.find("<form class=\"undobar\"").expect("bar");
        assert!(html.find("<main class=\"main\">").expect("main") < bar);
        assert!(bar < html.find("<p>under</p>").expect("page"));
        assert!(html.contains("action=\"/calendar/e/7/move\""));
        assert!(html.contains("name=\"start\" value=\"2026-10-21T10:00\""));
        assert!(html.contains("name=\"length\" value=\"45\""));
        assert!(html.contains("name=\"seen\" value=\"1792000000\""));
        assert!(html.contains("name=\"undo\" value=\"1\""));
        assert!(html.contains(">Undo move</button>"));
    }
}
