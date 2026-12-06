// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A tiny HTML builder. Every value is escaped on the way in;
//! markup comes only from `&'static str`, so text from a user (a network name) can never become
//! markup or script. Attribute values are always written in double quotes by the pages; the one
//! escaping covers text and quoted attributes.
//!
//! ```compile_fail
//! // Markup built at run time is refused at compile time:
//! let name = String::from("<b>bold</b>");
//! nota_web::html::Html::new().raw(&name);
//! ```

use std::fmt::{self, Write};

/// Markup that is safe by construction.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Html(String);

impl Html {
    pub fn new() -> Html {
        Html(String::new())
    }

    /// Markup written in the program.
    pub fn raw(&mut self, markup: &'static str) -> &mut Html {
        self.0.push_str(markup);
        self
    }

    /// Text, or the value of a quoted attribute: `&`, `<`, `>`, `"` and `'` are escaped.
    pub fn text(&mut self, value: &str) -> &mut Html {
        Escape(&mut self.0).push(value);
        self
    }

    /// A value formatted, then escaped (numbers, `Display` types).
    pub fn display(&mut self, value: impl fmt::Display) -> &mut Html {
        // Writing into a `String` cannot fail.
        let _ = write!(Escape(&mut self.0), "{value}");
        self
    }

    /// ` name="value"` inside an open tag: the name is the program's, the value is escaped.
    pub fn attr(&mut self, name: &'static str, value: impl fmt::Display) -> &mut Html {
        self.0.push(' ');
        self.0.push_str(name);
        self.0.push_str("=\"");
        // Writing into a `String` cannot fail.
        let _ = write!(Escape(&mut self.0), "{value}");
        self.0.push('"');
        self
    }

    /// Markup built by another `Html`.
    pub fn push(&mut self, other: &Html) -> &mut Html {
        self.0.push_str(&other.0);
        self
    }

    /// Markup built by another `Html`, placed before the last `marker` (a closing tag the page
    /// itself wrote); at the end when there is none. Text can never hold a `<`, so the marker is
    /// always the page's own.
    pub fn push_before_last(&mut self, marker: &'static str, other: &Html) -> &mut Html {
        let at = self.0.rfind(marker).unwrap_or(self.0.len());
        self.0.insert_str(at, &other.0);
        self
    }

    /// Markup built by another `Html`, placed right after the first `marker` (an opening tag the
    /// page itself wrote); at the start when there is none.
    pub fn push_after_first(&mut self, marker: &'static str, other: &Html) -> &mut Html {
        let at = self.0.find(marker).map_or(0, |at| at + marker.len());
        self.0.insert_str(at, &other.0);
        self
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_string(self) -> String {
        self.0
    }
}

/// Escapes everything written through it.
struct Escape<'a>(&'a mut String);

impl Escape<'_> {
    fn push(&mut self, text: &str) {
        for c in text.chars() {
            match c {
                '&' => self.0.push_str("&amp;"),
                '<' => self.0.push_str("&lt;"),
                '>' => self.0.push_str("&gt;"),
                '"' => self.0.push_str("&quot;"),
                '\'' => self.0.push_str("&#39;"),
                c => self.0.push(c),
            }
        }
    }
}

impl Write for Escape<'_> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.push(s);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    /// The inverse of the escaping, to show nothing is lost.
    fn unescape(text: &str) -> String {
        text.replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&#39;", "'")
            .replace("&amp;", "&")
    }

    fn escaped(value: &str) -> String {
        Html::new().text(value).as_str().to_string()
    }

    /// Escaped text holds no markup character and only the five entities.
    fn assert_inert(text: &str) {
        assert!(!text.contains(['<', '>', '"', '\'']), "{text}");
        for (at, _) in text.match_indices('&') {
            let rest = &text[at..];
            assert!(
                ["&amp;", "&lt;", "&gt;", "&quot;", "&#39;"]
                    .iter()
                    .any(|e| rest.starts_with(e)),
                "{text}"
            );
        }
    }

    #[test]
    fn raw_markup_and_escaped_text() {
        let mut page = Html::new();
        page.raw("<p class=\"name\">")
            .text("Tom & Jerry's <Wi-Fi>")
            .raw("</p>");
        assert_eq!(
            page.as_str(),
            "<p class=\"name\">Tom &amp; Jerry&#39;s &lt;Wi-Fi&gt;</p>"
        );
    }

    #[test]
    fn display_values_are_escaped() {
        struct Sly;
        impl fmt::Display for Sly {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("<i>")
            }
        }
        let mut html = Html::new();
        html.display(42).display(Sly);
        assert_eq!(html.into_string(), "42&lt;i&gt;");
    }

    #[test]
    fn push_appends_built_markup() {
        let mut row = Html::new();
        row.raw("<li>").text("a<b").raw("</li>");
        let mut list = Html::new();
        list.raw("<ul>").push(&row).push(&row).raw("</ul>");
        assert_eq!(list.as_str(), "<ul><li>a&lt;b</li><li>a&lt;b</li></ul>");
    }

    #[test]
    fn hostile_network_names_render_inert() {
        let names = [
            "<script>alert(1)</script>",
            "\"><img src=x onerror=alert(1)>",
            "' onmouseover='alert(1)",
            "&lt;already&gt; &amp;",
            "AT&T <5G>",
            "Café ☕ 日本語 ネット<&>", // 32 bytes of UTF-8
        ];
        assert_eq!(names[5].len(), 32);
        for name in names {
            let mut page = Html::new();
            page.raw("<p>")
                .text(name)
                .raw("</p><input name=\"ssid\" value=\"");
            page.text(name).raw("\">");
            let html = page.into_string();
            assert!(!html.contains("<script"), "{html}");
            assert!(!html.contains("<img"), "{html}");
            assert_eq!(
                html.matches('"').count(),
                4,
                "only the program's quotes: {html}"
            );
            let shown = escaped(name);
            assert_inert(&shown);
            assert_eq!(unescape(&shown), name);
        }
    }

    #[test]
    fn utf8_text_is_kept_whole() {
        assert_eq!(escaped("Café ☕ 日本語"), "Café ☕ 日本語");
    }

    proptest! {
        #[test]
        fn any_text_is_inert_and_kept(value in "\\PC{0,40}") {
            let shown = escaped(&value);
            assert_inert(&shown);
            prop_assert_eq!(unescape(&shown), value);
        }
    }
}
