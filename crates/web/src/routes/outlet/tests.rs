// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

use nota_core::format::fmt_date_time;
use nota_core::outlet::answer::{Class, Problem};
use nota_core::outlet::derive::Switches;
use nota_core::outlet::sendtest::{SendTest, TestDone};
use nota_core::outlet::settings::{OutletForm, OutletUrl};
use nota_core::outlet::state::Note;
use nota_core::outlet::wire::EventKind;
use nota_core::settings::{Secret, SettingsChange};
use nota_core::time::UnixSecs;
use nota_core::web::{ApInfo, WebReply};

use crate::backend::WebBackend;
use crate::fake::{FakeBackend, OutletOp};
use crate::http::percent_encode;
use crate::pages::strings;
use crate::routes::test_http::{get, post, request, Answer};
use core::net::Ipv4Addr;

const SAME: &str = "Sec-Fetch-Site: same-origin\r\n";
const CROSS: &str = "Sec-Fetch-Site: cross-site\r\n";
const URL: &str = "https://n8n.example.com/webhook/abc123";
const OTHER: &str = "https://n8n.example.net/webhook/zzz";
/// A token the sweep looks for.
const TOKEN: &str = "tok-SECRET-9f3a7c";

fn device() -> FakeBackend {
    FakeBackend::new(10)
}

fn url(text: &str) -> OutletUrl {
    OutletUrl::parse(text).expect("a valid URL")
}

fn form_of(address: Option<&str>, on: bool) -> OutletForm {
    OutletForm {
        on,
        url: address.map(url),
        ..OutletForm::DEFAULT
    }
}

/// The body of a form that ticks everything the defaults tick.
fn body(address: &str, on: bool) -> String {
    let mut fields = vec![format!("url={}", percent_encode(address))];
    if on {
        fields.push("on=1".to_string());
    }
    for kind in EventKind::ALL {
        fields.push(format!("{}=1", strings::out_kind_field(kind)));
    }
    fields.extend(["transcripts=1".to_string(), "pull=1".to_string()]);
    fields.join("&")
}

/// The device holds `address` as its outlet's URL with `waiting` lines in the outbox.
fn with_outlet(address: &str, on: bool, waiting: u32) -> FakeBackend {
    let fake = device();
    assert_eq!(
        fake.change(SettingsChange::Outlet(form_of(Some(address), on))),
        WebReply::Saved
    );
    fake.set_outbox(waiting, Note::None);
    fake
}

fn assert_redirect(answer: &Answer, location: &str) {
    assert_eq!(answer.code, 303, "{}", answer.head);
    assert_eq!(answer.header("location"), Some(location));
}

/// The `<section id="outlet">` of the settings page.
fn group(fake: &FakeBackend) -> String {
    group_of(&get(fake, "/settings/connections").text())
}

fn group_of(html: &str) -> String {
    let start = html
        .find("<section class=\"card\" id=\"outlet\">")
        .expect("the outlet group");
    let end = start + html[start..].find("</section>").expect("end of group");
    html[start..end].to_string()
}

#[test]
fn the_group_shows_the_defaults_of_a_device_that_never_had_the_outlet() {
    let fake = device();
    let page = get(&fake, "/settings/connections").text();
    let group = group_of(&page);
    assert!(group.contains("<h2>Outlet</h2>"));
    assert!(group.contains("<strong>Off</strong>"));
    assert!(
        group.contains("<input type=\"checkbox\" name=\"on\" value=\"1\"><span>OUTLET on</span>")
    );
    assert!(group.contains("name=\"url\" type=\"text\" inputmode=\"url\" maxlength=\"512\""));
    assert!(group.contains("value=\"\"><p class=\"hint\""));
    for kind in EventKind::ALL {
        let field = strings::out_kind_field(kind);
        assert!(
            group.contains(&format!("name=\"{field}\" value=\"1\" checked>")),
            "{field}"
        );
    }
    assert!(group.contains("name=\"transcripts\" value=\"1\" checked>"));
    assert!(group.contains("name=\"audio\" value=\"1\" data-outlet-audio>"));
    assert!(group.contains("name=\"pull\" value=\"1\" checked>"));
    assert!(group.contains(&strings::OUT_AUDIO_WARNING.replace('\'', "&#39;")));
    assert!(group.contains(strings::OUT_TOKEN_NOT_SET));
    assert!(group.contains(strings::OUT_TOKEN_SAVE));
    assert!(!group.contains("/settings/outlet/token/remove"));
    assert!(!group.contains("/settings/outlet/clear"));
    assert!(page.contains("href=\"/a/more.css?v="));
    assert!(page.contains("src=\"/a/more.js?v="));
    assert!(group.contains("method=\"post\" action=\"/settings/outlet\""));
}

#[test]
fn a_save_changes_the_settings_and_the_group_shows_them() {
    let fake = device();
    let mut fields = body(URL, true)
        .replace("&k_task_changed=1", "")
        .replace("&pull=1", "");
    fields.push_str("&audio=1");
    let answer = post(&fake, "/settings/outlet", SAME, &fields);
    assert_redirect(&answer, "/settings/connections?msg=outlet-saved");
    let saved = fake.outlet_settings().form;
    assert!(saved.on && saved.audio && saved.transcripts && !saved.pull);
    assert_eq!(saved.url, Some(url(URL)));
    assert!(!saved.switches.allows(EventKind::TaskChanged));
    assert!(saved.switches.allows(EventKind::MemoRecorded));

    let page = get(&fake, "/settings/connections?msg=outlet-saved").text();
    assert!(page.contains(strings::NOTICE_OUTLET_SAVED));
    let group = group_of(&page);
    assert!(group.contains(&format!("value=\"{URL}\"")));
    assert!(group.contains("name=\"on\" value=\"1\" checked>"));
    assert!(group.contains("name=\"audio\" value=\"1\" checked data-outlet-audio>"));
    assert!(!group.contains("name=\"k_task_changed\" value=\"1\" checked"));
    assert!(!group.contains("name=\"pull\" value=\"1\" checked"));
    assert!(group.contains("<strong>On, nothing waiting</strong>"));
}

#[test]
fn off_with_no_url_is_a_valid_save_and_clears_the_address() {
    let fake = with_outlet(URL, true, 0);
    let answer = post(&fake, "/settings/outlet", SAME, "transcripts=1");
    assert_redirect(&answer, "/settings/connections?msg=outlet-saved");
    let saved = fake.outlet_settings().form;
    assert!(!saved.on && saved.url.is_none() && saved.switches == Switches::NONE);
}

#[test]
fn the_url_is_escaped_wherever_it_is_written() {
    let hostile = "https://n8n.example.com/a\"b<i>c</i>&d='x'";
    let fake = device();
    let answer = post(&fake, "/settings/outlet", SAME, &body(hostile, true));
    assert_redirect(&answer, "/settings/connections?msg=outlet-saved");
    let page = get(&fake, "/settings/connections").text();
    let group = group_of(&page);
    let escaped = "https://n8n.example.com/a&quot;b&lt;i&gt;c&lt;/i&gt;&amp;d=&#39;x&#39;";
    assert!(group.contains(&format!("value=\"{escaped}\"")), "{group}");
    assert!(!page.contains("<i>c</i>"));
    // the question of a changed address writes it into hidden fields
    fake.set_outbox(2, Note::None);
    let question = post(&fake, "/settings/outlet", SAME, &body(OTHER, true));
    let html = question.text();
    assert_eq!(question.code, 200);
    assert!(html.contains(&format!("name=\"url\" value=\"{OTHER}\"")));
    let hostile_again = "https://n8n.example.com/q\"><script>x</script>";
    let question = post(&fake, "/settings/outlet", SAME, &body(hostile_again, true));
    let html = question.text();
    assert!(html
        .contains("value=\"https://n8n.example.com/q&quot;&gt;&lt;script&gt;x&lt;/script&gt;\""));
    assert!(!html.contains("<script>x"));
    // a refused address is shown again, escaped
    let refused = post(
        &fake,
        "/settings/outlet",
        SAME,
        &body("http://a\"<b>", true),
    );
    assert_eq!(refused.code, 400);
    let html = refused.text();
    assert!(html.contains("value=\"http://a&quot;&lt;b&gt;\""));
    assert!(!html.contains("a\"<b>"));
}

#[test]
fn each_refusal_of_the_url_has_its_own_message_and_saves_nothing() {
    let long = format!("https://n8n.example.com/{}", "a".repeat(600));
    let cases = [
        ("", true, "Not saved: the URL is empty."),
        ("http://n8n.example.com/x", true, "Not saved: the URL must start with https://."),
        ("n8n.example.com/x", true, "Not saved: the URL must start with https://."),
        (
            "https://user:pw@n8n.example.com/x",
            true,
            "Not saved: the URL must not contain a user name or password.",
        ),
        (
            long.as_str(),
            true,
            &format!(
                "Not saved: the URL is {} bytes long; at most 512 are allowed.",
                long.len()
            ),
        ),
        (
            "https://n8n.example.com/a b",
            true,
            "Not saved: the URL needs a host and may contain only printable ASCII characters, no spaces.",
        ),
        (
            "https:///x",
            true,
            "Not saved: the URL needs a host and may contain only printable ASCII characters, no spaces.",
        ),
        ("http://n8n.example.com/x", false, "Not saved: the URL must start with https://."),
    ];
    for (address, on, message) in cases {
        let fake = device();
        let answer = post(&fake, "/settings/outlet", SAME, &body(address, on));
        assert_eq!(answer.code, 400, "{address}");
        let html = answer.text();
        let message_html = message.replace('\'', "&#39;");
        assert!(
            html.contains(&format!(
                "<p class=\"error\" role=\"alert\">{message_html}</p>"
            )),
            "{address}: {message}"
        );
        assert!(html.contains("<title>settings"), "the settings page again");
        assert!(fake.outlet_ops().is_empty(), "{address}");
        assert!(fake.outlet_settings().form.url.is_none());
    }
}

#[test]
fn a_refused_form_is_shown_again_as_typed() {
    let fake = device();
    let fields = body("http://n8n.example.com/x", true)
        .replace("&k_memo_deleted=1", "")
        .replace("&transcripts=1", "")
        + "&audio=1";
    let html = post(&fake, "/settings/outlet", SAME, &fields).text();
    let group = group_of(&html);
    assert!(group.contains("value=\"http://n8n.example.com/x\""));
    assert!(group.contains("name=\"on\" value=\"1\" checked>"));
    assert!(group.contains("name=\"audio\" value=\"1\" checked data-outlet-audio>"));
    assert!(group.contains("name=\"k_memo_recorded\" value=\"1\" checked>"));
    assert!(!group.contains("name=\"k_memo_deleted\" value=\"1\" checked"));
    assert!(!group.contains("name=\"transcripts\" value=\"1\" checked"));
}

#[test]
fn each_refusal_of_the_token_has_its_own_message_and_the_token_is_never_echoed() {
    let long = "a".repeat(257);
    let cases = [
        ("", "Not saved: the token is empty."),
        (
            "has space",
            "Not saved: the token may contain only printable ASCII characters, no spaces.",
        ),
        (
            "tok\u{e9}n-ZEBRA",
            "Not saved: the token may contain only printable ASCII characters, no spaces.",
        ),
        (
            long.as_str(),
            "Not saved: the token has 257 characters; at most 256 are allowed.",
        ),
    ];
    for (token, message) in cases {
        let fake = device();
        let answer = post(
            &fake,
            "/settings/outlet/token",
            SAME,
            &format!("token={}", percent_encode(token)),
        );
        assert_eq!(answer.code, 400, "{token}");
        let html = answer.text();
        assert!(
            html.contains(&format!("<p class=\"error\" role=\"alert\">{message}</p>")),
            "{message}"
        );
        if !token.is_empty() {
            assert!(
                !html.contains(token),
                "the refused token is not written back"
            );
        }
        assert!(fake.outlet_ops().is_empty());
        assert!(!fake.outlet_settings().token_set);
    }
}

#[test]
fn a_token_is_saved_replaced_and_removed_and_never_shown() {
    let fake = device();
    let answer = post(
        &fake,
        "/settings/outlet/token",
        SAME,
        &format!("token={TOKEN}"),
    );
    assert_redirect(&answer, "/settings/connections?msg=outlet-token-saved");
    assert_eq!(fake.outlet_token_text().as_deref(), Some(TOKEN));
    assert!(fake.outlet_settings().token_set);

    let page = get(&fake, "/settings/connections?msg=outlet-token-saved");
    assert!(page.text().contains(strings::NOTICE_OUTLET_TOKEN_SAVED));
    let shown = group_of(&page.text());
    assert!(shown.contains(strings::OUT_TOKEN_IS_SET));
    assert!(shown.contains(strings::OUT_TOKEN_REPLACE));
    assert!(shown.contains("action=\"/settings/outlet/token/remove\""));
    assert!(shown.contains("type=\"password\""));
    assert!(!shown.contains(strings::OUT_TOKEN_NOT_SET));

    // the sweep: no answer of the device holds the token, head or body
    let after_save = [
        get(&fake, "/"),
        get(&fake, "/settings/connections"),
        get(&fake, "/settings/connections?msg=outlet-token-saved"),
        get(&fake, "/settings/outlet/clear"),
        get(&fake, "/status"),
        get(&fake, "/r/3"),
        get(&fake, "/questions"),
        post(&fake, "/settings/outlet", SAME, &body(URL, true)),
        post(&fake, "/settings/outlet", SAME, &body("http://x", true)),
        post(&fake, "/settings/outlet/clear", SAME, ""),
        post(&fake, "/settings/outlet/token", SAME, "token=bad%20token"),
        post(
            &fake,
            "/settings/outlet/token",
            SAME,
            &format!("token={TOKEN}2"),
        ),
    ];
    for answer in &after_save {
        assert!(!answer.head.contains("SECRET"), "{}", answer.head);
        assert!(!answer.text().contains("SECRET"));
    }
    // the second save replaced the first
    assert_eq!(
        fake.outlet_token_text().as_deref(),
        Some(format!("{TOKEN}2").as_str())
    );

    let removed = post(&fake, "/settings/outlet/token/remove", SAME, "");
    assert_redirect(&removed, "/settings/connections?msg=outlet-token-removed");
    assert_eq!(fake.outlet_token_text(), None);
    let group = group(&fake);
    assert!(group.contains(strings::OUT_TOKEN_NOT_SET));
    assert!(!group.contains("/settings/outlet/token/remove"));
    // nothing to remove: no change, no message
    let ops = fake.outlet_ops().len();
    assert_redirect(
        &post(&fake, "/settings/outlet/token/remove", SAME, ""),
        "/settings/connections",
    );
    assert_eq!(fake.outlet_ops().len(), ops);
}

#[test]
fn the_status_is_worded_from_the_two_lines_of_the_state() {
    let at = UnixSecs::new(1_792_000_000);
    let local = fmt_date_time(
        &device()
            .settings()
            .tz()
            .local_from_utc(at)
            .expect("a local time"),
    );
    let cases: [(u32, Note, &str, &str); 7] = [
        (0, Note::None, "<strong>On, nothing waiting</strong>", ""),
        (1, Note::None, "<strong>On, 1 item waiting</strong>", ""),
        (3, Note::None, "<strong>On, 3 items waiting</strong>", ""),
        (
            0,
            Note::Last { at, class: Class::Delivered },
            "On, nothing waiting",
            &format!("<p class=\"note\">Last delivery {local}: delivered.</p>"),
        ),
        (
            2,
            Note::Last { at, class: Class::TryAgain },
            "On, 2 items waiting",
            &format!("Last delivery {local}: not delivered, will try again."),
        ),
        (
            0,
            Note::Problem(Problem::Token),
            "On, nothing waiting",
            "<p class=\"error\" role=\"alert\">The receiver refused the token. Deliveries are stopped until the URL or the token changes, or a test passes.</p>",
        ),
        (
            0,
            Note::Gap(Some(4)),
            "On, nothing waiting",
            "<p class=\"note\">4 events were dropped because the outbox was full.</p>",
        ),
    ];
    for (waiting, note, line, text) in cases {
        let fake = with_outlet(URL, true, 0);
        fake.set_outbox(waiting, note);
        let group = group(&fake);
        assert!(group.contains(line), "{line}");
        assert!(group.contains(text), "{text}");
    }
    // each problem has its own sentence; a gap of unknown size says "some"
    let words = [
        (Problem::NotFound, "does not know this address"),
        (Problem::Certificate, "certificate does not verify"),
        (Problem::TooLarge, "reverse proxy often limits it to 1 MiB"),
        (Problem::Unreadable, "cannot read"),
    ];
    for (problem, word) in words {
        let fake = with_outlet(URL, true, 0);
        fake.set_outbox(0, Note::Problem(problem));
        let group = group(&fake);
        assert!(group.contains(word), "{problem:?}");
        assert!(group.contains("role=\"alert\""));
    }
    let fake = with_outlet(URL, true, 0);
    fake.set_outbox(0, Note::Gap(None));
    assert!(group(&fake).contains("Some events were dropped"));
    // off shows no second line, and a waiting outbox is still cleared from the page
    let fake = with_outlet(URL, false, 4);
    fake.set_outbox(4, Note::Problem(Problem::Token));
    let group = group(&fake);
    assert!(group.contains("<strong>Off</strong>"));
    assert!(!group.contains("refused the token"));
    assert!(group.contains("Clear the outbox (4)"));
}

#[test]
fn clear_asks_with_the_count_and_empties_the_outbox() {
    let fake = with_outlet(URL, true, 3);
    let group = group(&fake);
    assert!(group
        .contains("<a class=\"button\" href=\"/settings/outlet/clear\">Clear the outbox (3)</a>"));

    let question = get(&fake, "/settings/outlet/clear");
    assert_eq!(question.code, 200);
    let html = question.text();
    assert!(html.contains("3 items wait in the outbox. They will never be sent."));
    assert!(html.contains("<form method=\"post\" action=\"/settings/outlet/clear\">"));
    assert!(html.contains("href=\"/settings/connections#outlet\">Cancel</a>"));
    assert!(fake.outlet_ops().len() == 1, "asking changes nothing");

    let done = post(&fake, "/settings/outlet/clear", SAME, "");
    assert_redirect(&done, "/settings/connections?msg=outlet-cleared");
    assert_eq!(
        fake.outlet_ops().last(),
        Some(&OutletOp::Cleared),
        "{:?}",
        fake.outlet_ops()
    );
    let page = get(&fake, "/settings/connections?msg=outlet-cleared").text();
    assert!(page.contains(strings::NOTICE_OUTLET_CLEARED));
    assert!(!group_of(&page).contains("/settings/outlet/clear"));
    // an empty outbox has nothing to clear
    assert_redirect(
        &get(&fake, "/settings/outlet/clear"),
        "/settings/connections",
    );
    // a device that cannot take it says so
    let fake = with_outlet(URL, true, 3);
    fake.set_outlet_clear_reply(Some(WebReply::Failed));
    assert_redirect(
        &post(&fake, "/settings/outlet/clear", SAME, ""),
        "/settings/connections?msg=not-saved",
    );
}

#[test]
fn a_changed_url_asks_to_empty_the_outbox_and_no_saves_nothing() {
    let fake = with_outlet(URL, true, 5);
    let before = fake.outlet_ops();
    let question = post(&fake, "/settings/outlet", SAME, &body(OTHER, true));
    assert_eq!(question.code, 200);
    let html = question.text();
    assert!(html.contains("5 items wait for the old address."));
    assert!(html.contains(strings::OUT_URL_YES));
    assert!(html.contains("<input type=\"hidden\" name=\"empty\" value=\"1\">"));
    assert!(html.contains(&format!(
        "<input type=\"hidden\" name=\"url\" value=\"{OTHER}\">"
    )));
    for field in [
        "on",
        "transcripts",
        "pull",
        "k_memo_recorded",
        "k_question_settled",
    ] {
        assert!(
            html.contains(&format!("name=\"{field}\" value=\"1\"")),
            "{field}"
        );
    }
    assert!(!html.contains("name=\"audio\""));
    assert!(html.contains("href=\"/settings/connections#outlet\">Cancel</a>"));
    // "no" is the link: nothing was cleared, nothing saved
    assert_eq!(fake.outlet_ops(), before);
    assert_eq!(fake.outlet_settings().form.url, Some(url(URL)));
}

#[test]
fn yes_empties_the_outbox_before_the_new_address_is_saved() {
    let fake = with_outlet(URL, true, 5);
    let yes = format!("empty=1&{}", body(OTHER, true));
    let answer = post(&fake, "/settings/outlet", SAME, &yes);
    assert_redirect(&answer, "/settings/connections?msg=outlet-saved");
    let ops = fake.outlet_ops();
    let n = ops.len();
    assert_eq!(ops[n - 2], OutletOp::Cleared, "{ops:?}");
    assert!(matches!(&ops[n - 1], OutletOp::Saved(form) if form.url == Some(url(OTHER))));
    assert_eq!(fake.outlet_settings().form.url, Some(url(OTHER)));
    assert!(!group(&fake).contains("/settings/outlet/clear"));
}

#[test]
fn a_clear_that_fails_saves_nothing() {
    let fake = with_outlet(URL, true, 5);
    fake.set_outlet_clear_reply(Some(WebReply::Failed));
    let before = fake.outlet_ops();
    let yes = format!("empty=1&{}", body(OTHER, true));
    let answer = post(&fake, "/settings/outlet", SAME, &yes);
    assert_redirect(&answer, "/settings/connections?msg=not-saved");
    assert_eq!(fake.outlet_ops(), before);
    assert_eq!(fake.outlet_settings().form.url, Some(url(URL)));
}

#[test]
fn only_a_changed_address_with_events_waiting_asks() {
    // the same address with the switch turned off and on keeps the outbox
    let fake = with_outlet(URL, true, 5);
    for on in [false, true] {
        let answer = post(&fake, "/settings/outlet", SAME, &body(URL, on));
        assert_redirect(&answer, "/settings/connections?msg=outlet-saved");
    }
    assert!(!fake.outlet_ops().contains(&OutletOp::Cleared));
    // an empty outbox needs no question, whatever the address
    let fake = with_outlet(URL, true, 0);
    let answer = post(&fake, "/settings/outlet", SAME, &body(OTHER, true));
    assert_redirect(&answer, "/settings/connections?msg=outlet-saved");
    assert!(!fake.outlet_ops().contains(&OutletOp::Cleared));
    // `empty=1` after the outbox emptied itself clears nothing and saves
    let fake = with_outlet(URL, true, 0);
    let yes = format!("empty=1&{}", body(OTHER, true));
    assert_redirect(
        &post(&fake, "/settings/outlet", SAME, &yes),
        "/settings/connections?msg=outlet-saved",
    );
    assert!(!fake.outlet_ops().contains(&OutletOp::Cleared));
    // taking the address away, or giving one where there was none, asks too
    let fake = with_outlet(URL, true, 2);
    assert_eq!(
        post(&fake, "/settings/outlet", SAME, "transcripts=1").code,
        200
    );
    let fake = device();
    fake.set_outbox(2, Note::None);
    assert_eq!(
        post(&fake, "/settings/outlet", SAME, &body(URL, true)).code,
        200
    );
}

/// Every state-changing request of the group passes `may_change`.
#[test]
fn every_post_of_the_group_takes_the_cross_site_rule_first() {
    let posts: [(&str, String); 4] = [
        ("/settings/outlet", body(URL, true)),
        ("/settings/outlet/token", format!("token={TOKEN}")),
        ("/settings/outlet/token/remove", String::new()),
        ("/settings/outlet/clear", String::new()),
    ];
    for (target, fields) in &posts {
        for header in [
            CROSS,
            "Sec-Fetch-Site: same-site\r\n",
            "Origin: http://evil.example\r\n",
            "Referer: http://evil.example/page\r\n",
        ] {
            let fake = with_outlet(OTHER, true, 3);
            fake.change(SettingsChange::SetOutletToken(
                nota_core::outlet::settings::validate_token("old-token").expect("token"),
            ));
            let ops = fake.outlet_ops();
            let answer = post(&fake, target, header, fields);
            assert_eq!(answer.code, 403, "{target} {header}");
            assert_eq!(
                fake.outlet_ops(),
                ops,
                "{target} {header} changed something"
            );
            assert_eq!(fake.outlet_settings().form.url, Some(url(OTHER)));
            assert_eq!(fake.outlet_token_text().as_deref(), Some("old-token"));
        }
        // the same request from the page itself is taken
        let fake = with_outlet(OTHER, true, 3);
        fake.change(SettingsChange::SetOutletToken(
            nota_core::outlet::settings::validate_token("old-token").expect("token"),
        ));
        let answer = post(&fake, target, SAME, fields);
        assert!(
            answer.code == 303 || answer.code == 200,
            "{target} {}",
            answer.code
        );
    }
}

#[test]
fn the_posts_of_the_group_take_no_get_and_the_clear_question_takes_one() {
    let fake = device();
    for target in [
        "/settings/outlet",
        "/settings/outlet/token",
        "/settings/outlet/token/remove",
    ] {
        let answer = get(&fake, target);
        assert_eq!(answer.code, 405, "{target}");
        assert_eq!(answer.header("allow"), Some("POST"));
    }
    let answer = request(
        &fake,
        "DELETE /settings/outlet/clear HTTP/1.1\r\nHost: nota.local\r\n\r\n",
    );
    assert_ne!(answer.code, 200);
    assert!(fake.outlet_ops().is_empty());
}

// --- Send test --------------------------------------------------------

/// A device on the home network with a URL and a token.
fn testable() -> FakeBackend {
    let fake = with_outlet(URL, true, 0);
    fake.change(SettingsChange::SetOutletToken(
        nota_core::outlet::settings::validate_token(TOKEN).expect("token"),
    ));
    fake
}

fn on_hotspot(fake: &FakeBackend) {
    fake.set_hotspot(
        ApInfo {
            ssid: "NOTA-3F2A".to_string(),
            pass: Secret::new("hotspot-pass".to_string()),
            addr: Ipv4Addr::new(192, 168, 4, 1),
        },
        false,
    );
}

#[test]
fn the_group_offers_the_test_on_the_home_network_with_a_url_and_a_token() {
    let fake = testable();
    let shown = group(&fake);
    assert!(shown.contains("action=\"/settings/outlet/test\""));
    assert!(shown.contains(strings::OUT_TEST_BUTTON));
    assert!(!shown.contains(strings::OUT_TEST_NEEDS_HOME));

    // no token (or no URL): the page says what is missing, not a button that cannot work
    let fake = with_outlet(URL, true, 0);
    let shown = group(&fake);
    assert!(shown.contains(strings::OUT_TEST_NEEDS_SETUP));
    assert!(!shown.contains("action=\"/settings/outlet/test\""));
}

#[test]
fn on_the_hotspot_the_page_says_the_test_needs_the_home_network_and_sends_nothing() {
    let fake = testable();
    on_hotspot(&fake);
    let shown = group(&fake);
    assert!(shown.contains(strings::OUT_TEST_NEEDS_HOME));
    assert!(!shown.contains("action=\"/settings/outlet/test\""));
    // a stale page that posts anyway reaches nothing
    let answer = post(&fake, "/settings/outlet/test", SAME, "");
    assert_redirect(&answer, "/settings/connections");
    assert!(!fake.outlet_ops().contains(&OutletOp::Tested));
    assert_eq!(fake.outlet().test, SendTest::Idle);
}

#[test]
fn a_test_is_asked_once_and_the_page_shows_progress_then_the_result() {
    let fake = testable();
    let answer = post(&fake, "/settings/outlet/test", SAME, "");
    assert_redirect(&answer, "/settings/outlet/test");
    assert_eq!(
        fake.outlet_ops()
            .iter()
            .filter(|op| **op == OutletOp::Tested)
            .count(),
        1
    );

    // it runs: a progress page that reloads itself, and the polling script
    let page = get(&fake, "/settings/outlet/test");
    assert_eq!(page.code, 200);
    let html = page.text();
    assert!(html.contains("<meta http-equiv=\"refresh\" content=\"2\">"));
    assert!(html.contains("data-test-wait"));
    assert!(html.contains("src=\"/a/more.js?v="));
    assert!(html.contains(strings::OUT_TEST_SENDING));

    // the settings page links to it instead of offering a second test
    let shown = group(&fake);
    assert!(shown.contains("href=\"/settings/outlet/test\""));
    assert!(!shown.contains("action=\"/settings/outlet/test\""));

    // it ended
    fake.set_outlet_test(SendTest::Done(TestDone::Answered {
        class: Class::Delivered,
        status: Some(200),
    }));
    let html = get(&fake, "/settings/outlet/test").text();
    assert!(html.contains("The receiver accepted the test (HTTP 200)."));
    assert!(!html.contains("data-test-wait"));
    assert!(!html.contains("http-equiv=\"refresh\""));
    assert!(html.contains("href=\"/settings/connections#outlet\""));
    // and the group keeps the last result, with the button back
    let shown = group(&fake);
    assert!(shown.contains("Last test: The receiver accepted the test (HTTP 200)."));
    assert!(shown.contains("action=\"/settings/outlet/test\""));
}

#[test]
fn each_result_of_a_test_has_its_own_words_and_the_status() {
    let cases = [
        (
            TestDone::Answered {
                class: Class::Problem(Problem::Token),
                status: Some(401),
            },
            "The receiver refused the token (HTTP 401).",
            true,
        ),
        (
            TestDone::Answered {
                class: Class::Problem(Problem::NotFound),
                status: Some(404),
            },
            "The receiver does not know this address (HTTP 404).",
            true,
        ),
        (
            TestDone::Answered {
                class: Class::TryAgain,
                status: Some(503),
            },
            "The receiver did not accept the test (HTTP 503). Try again later.",
            false,
        ),
        (
            TestDone::Answered {
                class: Class::TryAgain,
                status: None,
            },
            "The test did not reach the receiver",
            false,
        ),
        (TestDone::NotSent, "The test was not sent", false),
    ];
    for (done, words, alarming) in cases {
        let fake = testable();
        fake.set_outlet_test(SendTest::Done(done));
        let html = get(&fake, "/settings/outlet/test").text();
        assert!(html.contains(words), "{words}");
        assert_eq!(html.contains("role=\"alert\""), alarming, "{words}");
    }
}

#[test]
fn with_no_test_the_result_page_goes_back_to_the_settings() {
    let fake = testable();
    assert_redirect(
        &get(&fake, "/settings/outlet/test"),
        "/settings/connections",
    );
}

#[test]
fn a_test_the_device_cannot_ask_for_is_a_notice_and_a_second_press_is_refused() {
    let fake = testable();
    fake.set_outlet_test_reply(Some(WebReply::Failed));
    let answer = post(&fake, "/settings/outlet/test", SAME, "");
    assert_redirect(&answer, "/settings/connections?msg=not-saved");
    assert!(!fake.outlet_ops().contains(&OutletOp::Tested));
}

#[test]
fn the_test_takes_the_cross_site_rule_first_and_no_other_method() {
    let fake = testable();
    for header in [CROSS, "Origin: http://evil.example\r\n"] {
        let answer = post(&fake, "/settings/outlet/test", header, "");
        assert_eq!(answer.code, 403, "{header}");
    }
    assert!(!fake.outlet_ops().contains(&OutletOp::Tested));
    let answer = request(
        &fake,
        "DELETE /settings/outlet/test HTTP/1.1\r\nHost: nota.local\r\n\r\n",
    );
    assert_ne!(answer.code, 200);
}

#[test]
fn the_token_is_in_no_answer_of_the_test() {
    let fake = testable();
    let answers = [
        post(&fake, "/settings/outlet/test", SAME, ""),
        get(&fake, "/settings/outlet/test"),
        get(&fake, "/settings/connections"),
    ];
    fake.set_outlet_test(SendTest::Done(TestDone::NotSent));
    for answer in answers.iter().chain(&[get(&fake, "/settings/outlet/test")]) {
        assert!(!answer.text().contains(TOKEN));
        assert!(!answer.head.contains(TOKEN));
    }
}
