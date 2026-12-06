// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The field log's content switch (feature
//! `fieldlog-content` only, so none of this is in any other build): a memo's title as `ttl="…"`
//! (cut at [`TITLE_CHARS`]) on the attempt lines, and the service's `error.message` as `err="…"`
//! (cut at [`ERR_CHARS`], key-shaped words removed) on the wire lines. Never a transcript, a
//! summary, a key, a token, a password or a network name. Both values are one line of plain
//! characters: no CR, LF, comma or quote.

use crate::transcribe::answer::{extract_json_object, extract_json_string};

/// The longest title the log keeps.
pub const TITLE_CHARS: usize = 40;

/// The longest service message the log keeps.
pub const ERR_CHARS: usize = 120;

/// The memos whose title the collector remembers for the lines of their later rounds.
pub const TITLES_KEPT: usize = 16;

/// What an API key starts with: a word that holds it is the key (or a masked copy of it, as the
/// service's 401 message prints), and is replaced.
const KEY_SHAPE: &str = "sk-";

const KEY_WORD: &str = "<key>";

/// A value of the log: the first `max` characters, separators of the log and control characters
/// replaced, words that look like a key replaced (a title is checked as well: it is the speaker's
/// words).
fn clean(text: &str, max: usize) -> String {
    let words: Vec<&str> = text
        .split(' ')
        .map(|w| if w.contains(KEY_SHAPE) { KEY_WORD } else { w })
        .collect();
    words
        .join(" ")
        .chars()
        .take(max)
        .map(|c| match c {
            c if c.is_control() || c == ',' => ';',
            '"' => '\'',
            c => c,
        })
        .collect()
}

/// The title's field: `,ttl="…"`.
pub fn ttl_field(title: &str) -> String {
    format!(",ttl=\"{}\"", clean(title, TITLE_CHARS))
}

/// The service's message of a failed request: `error.message` of the answer's JSON body, cleaned
/// and cut. `None` for an answer that says nothing the log may keep (a success, a body that is no
/// JSON or has no message).
pub fn error_text(status: u16, body: &[u8]) -> Option<String> {
    if status < 400 {
        return None;
    }
    let json = std::str::from_utf8(body).ok()?;
    let error = extract_json_object(json, "error")?;
    let text = extract_json_string(error, "message")?;
    let text = clean(&text, ERR_CHARS);
    (!text.is_empty()).then_some(text)
}

/// The message's field: `,err="…"`; the value is already cleaned by [`error_text`].
pub fn err_field(text: &str) -> String {
    format!(",err=\"{text}\"")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_is_cut_and_one_plain_line() {
        let long = "a,b\"c\r\nd".repeat(20);
        let field = ttl_field(&long);
        let value = field
            .strip_prefix(",ttl=\"")
            .unwrap()
            .strip_suffix('"')
            .unwrap();
        assert_eq!(value.chars().count(), 40);
        assert!(!value.contains(['\r', '\n', ',', '"']), "{value}");
        assert_eq!(ttl_field("Dentist"), ",ttl=\"Dentist\"");
    }

    #[test]
    fn a_message_is_cut_at_120_and_loses_its_line_breaks() {
        let body = format!(
            r#"{{"error":{{"message":"{}\r\nsecond, line","type":"x"}}}}"#,
            "w".repeat(200)
        );
        let text = error_text(503, body.as_bytes()).unwrap();
        assert_eq!(text.chars().count(), 120);
        let short = r#"{"error":{"message":"Rate limit.\r\nTry later, please"}}"#;
        assert_eq!(
            error_text(429, short.as_bytes()).as_deref(),
            Some("Rate limit.;;Try later; please")
        );
    }

    #[test]
    fn a_key_in_the_message_is_not_kept() {
        let body =
            br#"{"error":{"message":"Incorrect API key provided: sk-proj-****abcd. Find it."}}"#;
        let text = error_text(401, body).unwrap();
        assert_eq!(text, "Incorrect API key provided: <key> Find it.");
        assert!(!text.contains("sk-"));
    }

    #[test]
    fn a_success_a_missing_message_and_a_body_that_is_no_json_say_nothing() {
        assert_eq!(error_text(200, br#"{"error":{"message":"x"}}"#), None);
        assert_eq!(error_text(500, br#"{"error":{"type":"x"}}"#), None);
        assert_eq!(error_text(500, b"<html>"), None);
        assert_eq!(error_text(500, &[0xff, 0xfe]), None);
        assert_eq!(error_text(500, br#"{"error":{"message":""}}"#), None);
    }
}
