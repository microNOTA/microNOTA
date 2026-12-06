// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The edit card: an entry's form in a `<dialog open>` over
//! the section it was opened from, with a dimmed backdrop that is a link back to the section, so
//! the card closes without a script. The script (`app.js`) upgrades it to a modal dialog: Escape,
//! a click on the dimmed page and the close button ask first when a field differs from the saved.
//!
//! The contract the other page scripts rely on: the wrapper `div[data-card]` carries
//! `data-close` (the section's link without `edit`) and `data-unsaved` (the question); inside are
//! `a.backdrop`, then `dialog.editcard` holding `div.editbody` (the entry's own form, as its page
//! shows it) and the buttons of `p.closer`: `a[data-cancel][hidden]` (shown by the
//! script while a field differs) and the close button `a[data-close-card]`.
//!
//! `card::over(page, body, close)` puts the card before the page's `</main>` through `Html::push_before_last`; the entry's page body comes from `pages::{event::form_body, tasks::form_body, projects::detail_body, tags::detail_body, questions::detail_body}`.

use super::strings;
use crate::html::Html;

/// `page` with the card of `body` over it, closing to `close`.
pub fn over(mut page: Html, body: &Html, close: &str) -> Html {
    page.push_before_last("</main>", &card(body, close));
    page
}

fn card(body: &Html, close: &str) -> Html {
    let mut html = Html::new();
    html.raw("<div class=\"cardwrap\" data-card data-close=\"")
        .text(close)
        .raw("\" data-unsaved=\"")
        .text(strings::CARD_UNSAVED)
        .raw("\"><a class=\"backdrop\" href=\"")
        .text(close)
        .raw("\" aria-hidden=\"true\" tabindex=\"-1\"></a>")
        .raw("<dialog class=\"editcard\" open aria-label=\"")
        .text(strings::CARD_LABEL)
        .raw("\"><div class=\"editbody\">")
        .push(body)
        .raw("</div><p class=\"actions closer\"><a class=\"button\" href=\"")
        .text(close)
        .raw("\" data-cancel hidden>")
        .text(strings::CANCEL)
        .raw("</a><a class=\"button\" href=\"")
        .text(close)
        .raw("\" data-close-card>")
        .text(strings::CARD_CLOSE)
        .raw("</a></p></dialog></div>");
    html
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page() -> Html {
        let mut html = Html::new();
        html.raw("<main><p>")
            .text("under")
            .raw("</p></main></body>");
        html
    }

    #[test]
    fn the_card_sits_inside_main_after_the_section() {
        let mut body = Html::new();
        body.raw("<h1>").text("Dentist").raw("</h1>");
        let html = over(page(), &body, "/calendar?week=2026-W44").into_string();
        let card = html.find("<div class=\"cardwrap\"").expect("card");
        assert!(html.find("<p>under</p>").expect("section") < card);
        assert!(card < html.find("</main>").expect("end of main"));
        assert!(html.ends_with("</main></body>"));
        assert!(html.contains("<dialog class=\"editcard\" open aria-label=\"Edit entry\">"));
        assert!(html.contains("<div class=\"editbody\"><h1>Dentist</h1></div>"));
    }

    #[test]
    fn the_close_link_is_the_backdrop_the_button_and_the_script_s_target() {
        let html = over(page(), &Html::new(), "/tasks?page=1&show=open").into_string();
        let close = "/tasks?page=1&amp;show=open";
        assert!(html.contains(&format!("data-close=\"{close}\"")));
        assert!(html.contains(&format!("<a class=\"backdrop\" href=\"{close}\"")));
        assert!(html.contains(&format!(
            "<a class=\"button\" href=\"{close}\" data-close-card>Close</a>"
        )));
        assert!(html.contains("data-unsaved=\"Discard what you typed?\""));
    }

    #[test]
    fn cancel_waits_hidden_before_close_for_the_script() {
        let html = over(page(), &Html::new(), "/tasks").into_string();
        let cancel = html.find("<a class=\"button\" href=\"/tasks\" data-cancel hidden>Cancel</a>");
        let close = html.find("data-close-card>Close</a>");
        assert!(cancel.expect("cancel") < close.expect("close"));
    }

    #[test]
    fn a_close_link_cannot_leave_its_attribute() {
        let html = over(page(), &Html::new(), "/x\"><script>alert(1)</script>").into_string();
        assert!(!html.contains("<script>"));
        assert!(html.contains("/x&quot;&gt;&lt;script&gt;"));
    }

    #[test]
    fn the_body_is_markup_of_the_pages_not_text() {
        let mut body = Html::new();
        body.raw("<p>").text("<b>typed</b>").raw("</p>");
        let html = over(page(), &body, "/tags").into_string();
        assert!(html.contains("<p>&lt;b&gt;typed&lt;/b&gt;</p>"));
        assert!(!html.contains("<b>"));
    }
}
