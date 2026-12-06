// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

use nota_core::params::{K_WEB_MORE_CSS, K_WEB_MORE_JS, P_WEB_ASSETS, P_WEB_NARROW};

use super::*;
use crate::backend::WebBackend;
use crate::fake::FakeBackend;
use crate::pages::settings::SettingsSection;
use crate::pages::strings;
use crate::routes::test_http::{get, get_with, post, request};

/// The SVG namespace names a vocabulary; nothing is fetched from it.
const SVG_NAMESPACE: &str = "http://www.w3.org/2000/svg";

/// Every page of the fake device, in the states that change the shell (the remove confirmation
/// is asked with a saved name, so it is a page and not a redirect).
fn every_page() -> Vec<(&'static str, String)> {
    let fake = FakeBackend::new(60);
    fake.set_clock_state(None);
    fake.set_zone(None);
    let mut pages = Vec::new();
    for target in [
        "/",
        "/?page=2",
        "/r/3",
        "/r/3/delete",
        "/settings",
        "/settings/device",
        "/settings/wifi",
        "/settings/transcription",
        "/settings/connections",
        "/settings/access",
        "/settings/data",
        "/settings/advanced",
        "/settings/network/remove?ssid=HomeNet",
        "/status",
        "/setup/join",
        "/nothing",
        "/settings?msg=setting-saved",
        "/questions",
        "/data",
    ] {
        pages.push((target, get(&fake, target).text()));
    }
    pages.push((
        "/settings/zone",
        post(&fake, "/settings/zone", "", "zone=Mars").text(),
    ));
    for target in ["/projects?show=0", "/tasks", "/calendar", "/tags"] {
        pages.push((target, get(&fake, target).text()));
    }
    pages
}

/// The pages of [`every_page`] (the rail's real sections included, both builds).
const PAGES: usize = 24;

#[test]
fn the_files_stay_within_the_budget() {
    let total: usize = ALL.iter().map(|asset| asset.body.len()).sum();
    let fonts = LABEL_FONT.body.len() + CONTENT_FONT.body.len();
    let more: usize = MORE.iter().map(|asset| asset.body.len()).sum();
    // P_WEB_ASSETS (100 KiB) counts every file, the fonts and the second set too.
    println!(
        "assets {total} B, of which fonts {fonts} B, second set {more} B (P_WEB_ASSETS {} B)",
        P_WEB_ASSETS.get()
    );
    assert!(total as u64 <= P_WEB_ASSETS.get(), "{total} B");
    // The text files were held to 30 KiB and the script to 8 KiB; the drag and drop of the week
    // raised them to 40 KiB and 16 KiB. The second set has its own budgets and is not part of those
    // 40 KiB.
    assert!(
        total - fonts - more <= 40 * 1024,
        "{} B without the fonts and the second set",
        total - fonts - more
    );
    assert!(
        SCRIPT.body.len() < 16 * 1024,
        "app.js {} B",
        SCRIPT.body.len()
    );
    assert!(
        MORE_SCRIPT.body.len() as u64 <= K_WEB_MORE_JS.get(),
        "more.js {} B",
        MORE_SCRIPT.body.len()
    );
    assert!(
        MORE_STYLE.body.len() as u64 <= K_WEB_MORE_CSS.get(),
        "more.css {} B",
        MORE_STYLE.body.len()
    );
}

/// The second script and style sheet are linked by the settings page,
/// which holds the Outlet group, by the memo list (its state icons) and by the project
/// list (a parent's sub-projects below its tile), and by no other page of the set; the
/// main files are as before.
#[test]
fn the_second_files_are_loaded_only_by_the_pages_that_need_them() {
    let css = format!("<link rel=\"stylesheet\" href=\"/a/more.css?v={BuildId}\">");
    let js = format!("<script src=\"/a/more.js?v={BuildId}\" defer></script>");
    for (target, page) in every_page() {
        // the settings page and the refusals that show it again
        let wanted = matches!(
            target,
            "/" | "/?page=2"
                | "/settings"
                | "/settings/device"
                | "/settings/wifi"
                | "/settings/transcription"
                | "/settings/connections"
                | "/settings/access"
                | "/settings/data"
                | "/settings/advanced"
                | "/projects?show=0"
                | "/settings?msg=setting-saved"
                | "/settings/zone"
                | "/data"
        );
        assert_eq!(page.contains(&css), wanted, "{target}");
        assert_eq!(page.contains(&js), wanted, "{target}");
        // after the main files, never instead of them
        assert!(page.contains("href=\"/a/style.css?v="), "{target}");
        assert!(page.contains("src=\"/a/app.js?v="), "{target}");
    }
    let fake = FakeBackend::new(1);
    for target in ["/a/more.js", "/a/more.css"] {
        assert_eq!(get(&fake, target).code, 200, "{target}");
    }
}

/// The second script under node: the audio warning follows the box, and a page without the group
/// does nothing.
#[test]
fn the_second_script_shows_the_audio_warning_while_the_box_is_ticked() {
    let harness = r#"
const source = process.argv[1];
function page(box, warn) {
  const handlers = {};
  const audio = box && { checked: box.checked, addEventListener: (t, f) => { handlers[t] = f; } };
  const note = warn && { hidden: false };
  const document = { querySelector: (q) => ({ "[data-outlet-audio]": audio, "[data-outlet-warn]": note }[q] || null) };
  new Function("document", source)(document);
  return { audio, note, handlers };
}
const off = page({ checked: false }, true);
if (off.note.hidden !== true) throw new Error("hidden while unticked");
off.audio.checked = true; off.handlers.change();
if (off.note.hidden !== false) throw new Error("shown when ticked");
off.audio.checked = false; off.handlers.change();
if (off.note.hidden !== true) throw new Error("hidden again");
const on = page({ checked: true }, true);
if (on.note.hidden !== false) throw new Error("shown while ticked");
page(null, null);
console.log("ok");
"#;
    let Ok(out) = std::process::Command::new("node")
        .args(["-e", harness, "--", MORE_SCRIPT.text()])
        .output()
    else {
        eprintln!("node is not installed: the second script's logic was not run");
        return;
    };
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

/// The Data page's import form is shown by the script, which sends the chosen file as the request
/// body with the JSON media type and shows the answer's message (an accepted file goes on to the
/// preview the answer names); a failed or unreadable answer shows the page's own text. Under node,
/// with stand-ins for the page and `fetch`.
#[test]
fn the_second_script_sends_the_data_file_and_shows_the_answer() {
    let harness = r#"
const source = process.argv[1];
function page(answers, files) {
  const calls = []; const handlers = {};
  const input = { files };
  const form = { hidden: true, addEventListener: (t, f) => { handlers[t] = f; }, querySelector: (q) => (q === "input[type=file]" ? input : null) };
  const said = { hidden: true, textContent: "", getAttribute: (n) => ({ "data-wait": "Reading", "data-failed": "Not sent" })[n] };
  const fetch = (url, options) => { calls.push([url, options]); const a = answers.shift(); return a === "down" ? Promise.reject(new Error("x")) : Promise.resolve(a); };
  const document = { querySelector: (q) => ({ "[data-import]": form, "[data-import-result]": said })[q] || null };
  const location = { href: "" };
  new Function("document", "fetch", "location", source)(document, fetch, location);
  let prevented = 0;
  return { form, said, calls, location, submit: () => handlers.submit({ preventDefault: () => { prevented++; } }), prevented: () => prevented };
}
const tick = () => new Promise((r) => setTimeout(r, 0));
(async () => {
  const file = { name: "NOTA.json" };
  const good = page([{ json: () => Promise.resolve({ ok: true, message: "All good" }) }], [file]);
  if (good.form.hidden !== false) throw new Error("the form is shown");
  good.submit();
  if (good.prevented() !== 1) throw new Error("the form does not navigate");
  if (good.said.textContent !== "Reading" || good.said.hidden !== false) throw new Error("waiting text");
  await tick();
  const [url, options] = good.calls[0];
  if (url !== "/data/import" || options.method !== "POST" || options.body !== file) throw new Error("the file is the body");
  if (options.headers["Content-Type"] !== "application/json") throw new Error("JSON media type");
  if (good.said.textContent !== "All good") throw new Error("the message is shown");
  if (good.location.href !== "") throw new Error("no next, no navigation");
  const next = page([{ json: () => Promise.resolve({ ok: true, message: "Planned", next: "/data/import/preview" }) }], [file]);
  next.submit(); await tick();
  if (next.location.href !== "/data/import/preview") throw new Error("the accepted file goes to its preview");
  const refused = page([{ json: () => Promise.resolve({ ok: false, message: "No" }) }], [file]);
  refused.submit(); await tick();
  if (refused.location.href !== "" || refused.said.textContent !== "No") throw new Error("a refused file stays on the page");
  const html = page([{ json: () => Promise.reject(new Error("not JSON")) }], [file]);
  html.submit(); await tick();
  if (html.said.textContent !== "Not sent") throw new Error("an answer that is no JSON");
  const down = page(["down"], [file]);
  down.submit(); await tick();
  if (down.said.textContent !== "Not sent") throw new Error("a request that fails");
  const none = page([], []);
  none.submit();
  if (none.calls.length !== 0) throw new Error("no file, no request");
  const other = new Function("document", "fetch", source)({ querySelector: () => null }, undefined);
  console.log("ok");
})().catch((e) => { console.error(e.message); process.exit(1); });
"#;
    let Ok(out) = std::process::Command::new("node")
        .args(["-e", harness, "--", MORE_SCRIPT.text()])
        .output()
    else {
        eprintln!("node is not installed: the import script was not run");
        return;
    };
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

/// The progress page of **Send test** polls and reloads when the answer is another
/// page; any other page does nothing. Under node, with stand-ins for the request and the timer.
#[test]
fn the_second_script_polls_the_test_until_the_page_changes() {
    let harness = r#"
const source = process.argv[1];
function run(marker, answers) {
  const timers = []; const requests = []; let reloads = 0;
  class Request {
    open(method, path) { this.method = method; this.path = path; requests.push(this); }
    send() { const next = answers.shift(); if (next === "error") this.onerror(); else { this.responseText = next; this.onload(); } }
  }
  const document = { querySelector: (q) => (q === "[data-test-wait]" && marker ? {} : null) };
  const location = { pathname: "/settings/outlet/test", reload: () => { reloads++; } };
  new Function("document", "XMLHttpRequest", "setTimeout", "location", source)(
    document, Request, (f, ms) => timers.push([f, ms]), location);
  return { timers, requests, reloads: () => reloads };
}
const other = run(false, []);
if (other.timers.length !== 0) throw new Error("a page without the marker polls");
const t = run(true, ["<p data-test-wait>", "error", "<p data-test-wait>", "<h1>done</h1>"]);
if (t.timers.length !== 1 || t.timers[0][1] !== 1000) throw new Error("first ask after a second");
for (let i = 0; i < 3; i++) {
  const [f, ms] = t.timers.shift();
  if (ms !== 1000) throw new Error("one second between asks");
  f();
  if (t.reloads() !== 0) throw new Error("reloaded while it runs");
  if (t.timers.length !== 1) throw new Error("asks again while it runs, also after an error");
}
if (t.requests.some((r) => r.method !== "GET" || r.path !== "/settings/outlet/test")) throw new Error("GET the page itself");
t.timers.shift()[0]();
if (t.reloads() !== 1) throw new Error("reloads when the answer is not the progress page");
if (t.timers.length !== 0) throw new Error("stops asking");
console.log("ok");
"#;
    let Ok(out) = std::process::Command::new("node")
        .args(["-e", harness, "--", MORE_SCRIPT.text()])
        .output()
    else {
        eprintln!("node is not installed: the polling was not run");
        return;
    };
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

/// The second script under node: a new token's copy button shows only where the clipboard exists,
/// copies the token's text and then shows the page's own "done" word.
#[test]
fn the_second_script_copies_a_new_token() {
    let harness = r#"
const source = process.argv[1];
function page(clipboard) {
  const copied = [];
  const handlers = {};
  const button = { hidden: true, textContent: "Copy", getAttribute: (n) => ({ "data-copy": "new-token", "data-done": "Copied" })[n], addEventListener: (t, f) => { handlers[t] = f; } };
  const token = { textContent: "nota_ABC" };
  const document = {
    querySelector: (q) => (q === "[data-copy]" ? button : null),
    getElementById: (id) => (id === "new-token" ? token : null),
  };
  const navigator = clipboard ? { clipboard: { writeText: (t) => { copied.push(t); return Promise.resolve(); } } } : {};
  new Function("document", "navigator", source)(document, navigator);
  return { button, handlers, copied };
}
(async () => {
  const none = page(false);
  if (none.button.hidden !== true) throw new Error("no clipboard, no button");
  const some = page(true);
  if (some.button.hidden !== false) throw new Error("the button shows");
  some.handlers.click();
  await Promise.resolve(); await Promise.resolve();
  if (some.copied[0] !== "nota_ABC") throw new Error("copied the token");
  if (some.button.textContent !== "Copied") throw new Error("the page's word");
  console.log("ok");
})();
"#;
    let Ok(out) = std::process::Command::new("node")
        .args(["-e", harness, "--", MORE_SCRIPT.text()])
        .output()
    else {
        eprintln!("node is not installed: the copy button's logic was not run");
        return;
    };
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

/// The rail's legend lists the keyboard, and the script handles exactly those keys.
#[test]
fn the_legend_lists_the_keys_the_script_handles() {
    let script = SCRIPT.text();
    let legend = get(&FakeBackend::new(1), "/").text();
    let keys: [(&str, &[&str]); 7] = [
        (strings::KEY_NEXT, &["\"ArrowDown\"", "\"j\""]),
        (strings::KEY_PREV, &["\"ArrowUp\"", "\"k\""]),
        (strings::KEY_ACT, &["\"Enter\""]),
        (strings::KEY_BACK, &["\"Escape\"", "\"Backspace\""]),
        (strings::KEY_JUMP, &["/^[1-7]$/", "[data-n="]),
        (strings::KEY_PLAY, &["\" \"", "audio.paused"]),
        (strings::KEY_INVERT, &["\"i\"", "toggleTheme()"]),
    ];
    for (key, tokens) in keys {
        assert!(legend.contains(&format!("<kbd>{key}</kbd>")), "{key}");
        for token in tokens {
            assert!(script.contains(token), "{key}: {token} not in app.js");
        }
    }
    assert_eq!(legend.matches("<kbd>").count(), keys.len());
    assert_eq!(crate::pages::layout::LEGEND.len(), keys.len());
    assert!(legend.contains("<a class=\"lbl act hide-s\" href=\"/\" data-back"));
    assert!(script.contains("a[data-back]"));
}

#[test]
fn the_fonts_are_woff2() {
    for font in [LABEL_FONT, CONTENT_FONT] {
        assert_eq!(&font.body[..4], b"wOF2", "{}", font.path);
        assert_eq!(font.content_type, "font/woff2");
        assert_eq!(font.cache, "max-age=31536000, immutable");
        assert!(font.body.len() > 1024, "{}", font.path);
    }
}

#[test]
fn no_file_names_anything_outside_the_device() {
    for asset in TEXT.into_iter().chain(MORE) {
        let rest = asset.text().replace(SVG_NAMESPACE, "");
        for outside in [
            "http:",
            "https:",
            "//",
            "@import",
            "url(",
            "fetch(",
            "XMLHttpRequest",
        ] {
            // The second script asks the device's own pages (the send-test polling, the import):
            // same origin only, which the bans on an absolute URL below still enforce.
            if matches!(outside, "fetch(" | "XMLHttpRequest")
                && MORE.iter().any(|more| more.path == asset.path)
            {
                continue;
            }
            let found = match outside {
                // Comments in the script and the style start with `//` or `/*`; a URL would
                // follow a quote or a parenthesis.
                "//" => ["\"//", "'//", "(//"].iter().any(|u| rest.contains(u)),
                // The style loads the fonts from the device; the logo fills its
                // letters with a pattern of its own (`url(#…)`).
                "url(" => rest
                    .match_indices("url(")
                    .any(|(at, _)| !rest[at + 4..].starts_with(['/', '#'])),
                _ => rest.contains(outside),
            };
            assert!(!found, "{} holds {outside:?}", asset.path);
        }
    }
    for font in [LABEL_FONT, CONTENT_FONT] {
        assert!(STYLE.text().contains(&format!("url({})", font.path)));
    }
}

#[test]
fn every_page_loads_only_from_the_device() {
    let fake = FakeBackend::new(60);
    let status = fake.status();
    let device = [
        format!("http://{}/", status.addr),
        format!("http://{}.local/", status.host.unwrap_or_default()),
    ];
    for (_, page) in every_page() {
        for attribute in ["src=\"", "href=\"", "action=\""] {
            for value in page.split(attribute).skip(1) {
                let value = value.split('"').next().unwrap_or_default();
                let local = value.starts_with('/') && !value.starts_with("//");
                assert!(
                    local || value.starts_with('#') || device.iter().any(|d| d == value),
                    "{attribute}{value}"
                );
            }
        }
        // an address in `<code>` is shown to be copied (the guides' redirect and permissions), never loaded
        let shown = page
            .split("<code>")
            .enumerate()
            .map(|(n, part)| {
                if n == 0 {
                    part
                } else {
                    part.split_once("</code>").map_or("", |(_, rest)| rest)
                }
            })
            .collect::<String>();
        let rest = device.iter().fold(shown, |p, d| p.replace(d, ""));
        assert!(
            !rest.contains("http:") && !rest.contains("https:"),
            "{page}"
        );
    }
}

/// The header, the rail, the key legend and the device block on every
/// page, dark before any script runs.
#[test]
fn every_page_carries_the_shell_and_is_dark_by_default() {
    let pages = every_page();
    assert_eq!(pages.len(), PAGES);
    for (target, page) in &pages {
        assert!(
            page.starts_with("<!doctype html><html lang=\"en\" data-theme=\"dark\">"),
            "{target}: {page}"
        );
        for piece in [
            "<header class=\"hdr\">",
            "<aside class=\"rail\"><a class=\"logo\" href=\"/\" aria-label=\"microNOTA\"></a><nav aria-label=\"Sections\">",
            "<span class=\"n\" data-n=\"1\">01</span>memos",
            "<span class=\"n\" data-n=\"6\">06</span>clarify",
            "<span class=\"n\" data-n=\"7\">07</span>settings",
            "<div class=\"keys lbl\" aria-label=\"Keyboard\">",
            "<a class=\"dev lbl\" href=\"/status\"",
            "data-invert aria-pressed=\"false\"",
            "<main class=\"main\">",
        ] {
            assert!(page.contains(piece), "{target}: {piece} missing");
        }
        assert_eq!(page.matches("data-theme").count(), 1, "{target}");
    }
    // The pages answered with the device's status show it; the 404 shows dashes.
    let home = &pages[0].1;
    assert!(home.contains("WIFI HOME"));
    assert!(home.contains("<span class=\"c\">60</span>"));
    assert!(home.contains(">nota</a>"));
    let missing = pages
        .iter()
        .find(|(target, _)| *target == "/nothing")
        .map(|(_, page)| page)
        .expect("the 404");
    assert!(missing.contains(strings::NOT_FOUND));
    assert!(missing.contains("BAT --"));
    assert!(!missing.contains("WIFI HOME"));
}

/// The narrow rule is `P_WEB_NARROW`; the faces fall back to a stack.
#[test]
fn the_style_holds_the_narrow_rule_and_the_font_fallbacks() {
    let css = STYLE.text();
    assert!(css.contains(&format!("@media (max-width: {P_WEB_NARROW}px)")));
    assert!(css.contains("[data-theme=\"light\"]"));
    assert_eq!(css.matches("@font-face").count(), 2);
    assert_eq!(css.matches("font-display: swap").count(), 2);
    assert!(css.contains("\"Nota Label\", \"Courier New\", monospace"));
    assert!(css.contains("\"Nota Content\", system-ui, sans-serif"));
}

/// The settings menu is a column beside the section, and a list above it from
/// `P_WEB_NARROW` down; both are rules of the second sheet, which the page links.
#[test]
fn the_settings_menu_is_a_column_that_becomes_a_list_on_a_narrow_screen() {
    let css = MORE_STYLE.text();
    let wide = css.split("@media").next().expect("the sheet");
    assert!(wide.contains(".sset { display: grid; grid-template-columns: 14rem"));
    let narrow = css
        .split(&format!("@media (max-width: {P_WEB_NARROW}px)"))
        .nth(1)
        .expect("the narrow rule");
    assert!(narrow.contains(".sset { grid-template-columns: minmax(0, 1fr); }"));
    let page = crate::routes::test_http::get(&FakeBackend::new(3), "/settings").text();
    assert!(page.contains("/a/more.css?v="));
}

/// Every link the script turns into a dialog leads, without the script, to a page whose form
/// posts what the script would post.
#[test]
fn every_confirmation_works_without_the_script() {
    let fake = FakeBackend::new(5);
    let mut links = 0;
    let sections = SettingsSection::ALL.map(|section| format!("/settings/{}", section.key()));
    for target in ["/r/3"]
        .into_iter()
        .chain(sections.iter().map(String::as_str))
    {
        let page = get(&fake, target).text();
        for tag in page
            .split("<a ")
            .skip(1)
            .filter(|t| t.contains("data-confirm="))
        {
            let href = tag
                .split("href=\"")
                .nth(1)
                .and_then(|rest| rest.split('"').next())
                .expect("href");
            let path = href.split('?').next().unwrap_or_default();
            let confirm = get(&fake, href);
            assert_eq!(confirm.code, 200, "{href}");
            assert!(
                confirm
                    .text()
                    .contains(&format!("<form method=\"post\" action=\"{path}\">")),
                "{href}"
            );
            links += 1;
        }
    }
    assert_eq!(links, 2, "the memo's delete and the network's removal");
}

/// The script and the style sheet know the markup of the edit card (`pages/card.rs`).
#[test]
fn the_script_and_the_style_know_the_edit_card() {
    let backend = FakeBackend::new(1);
    let id = backend
        .add_event(nota_core::agenda::edit::EventForm {
            title: "Dentist".to_string(),
            start_date: Some("2026-10-21".to_string()),
            start_time: Some("10:00".to_string()),
            end: nota_core::agenda::journal::EndRow::Point,
            place: String::new(),
            people: Vec::new(),
            notes: String::new(),
            reminders: Vec::new(),
        })
        .expect("event");
    let page = get(&backend, &format!("/calendar?edit={}", id.get())).text();
    let script = SCRIPT.text();
    for (markup, token) in [
        ("<div class=\"cardwrap\" data-card ", "[data-card]"),
        (" data-close=\"", "\"data-close\""),
        (" data-unsaved=\"", "\"data-unsaved\""),
        ("<a class=\"backdrop\"", "a.backdrop"),
        ("data-close-card>", "[data-close-card]"),
        ("<dialog class=\"editcard\" open", "showModal"),
    ] {
        assert!(page.contains(markup), "{markup} not in the card");
        assert!(script.contains(token), "{token} not in app.js");
    }
    let style = STYLE.text();
    for rule in [".cardwrap .backdrop", "dialog.editcard", ".editbody"] {
        assert!(style.contains(rule), "{rule} not in style.css");
    }
    // The script keeps no words of its own: the question comes from the page.
    assert!(!script.contains("Discard"));
}

/// What the script's edit-card block does with a stand-in card, run by node (skipped on a machine
/// without it). Fields are `{ value, defaultValue }` and the like; the harness throws on the first
/// case that differs.
const CARD_HARNESS: &str = r#"
const block = process.argv[1];
function classes() { const set = new Set(); return { set, toggle: (c, on) => (on ? set.add(c) : set.delete(c)), add: (c) => set.add(c) }; }
function text(name, value) { return { name, type: "text", value, defaultValue: value, classList: classes() }; }
function check(on) { return { type: "checkbox", checked: on, defaultChecked: on, classList: classes() }; }
function select(defaults, multiple = false) {
  const options = defaults.map((d) => ({ defaultSelected: d, selected: d }));
  // A single select with no default shows its first option, as a browser does.
  if (!multiple && !defaults.includes(true)) options[0].selected = true;
  return { type: "select", options, multiple, classList: classes() };
}
function build({ fields, plain = false }) {
  const log = { confirms: [], href: null, moved: null, resets: 0, asked: true };
  const handlers = {};
  const on = (type, fn) => { handlers[type] = fn; };
  const save = { hidden: false, attrs: {}, setAttribute(k, v) { this.attrs[k] = v; } };
  const shutter = { hidden: false, parentNode: { insertBefore: (n, ref) => { log.moved = [n, ref]; } } };
  const cancel = { hidden: true };
  const form = { id: "", reset() { log.resets++; fields.forEach((f) => { if (f.options) f.options.forEach((o) => { o.selected = o.defaultSelected; }); else if ("checked" in f) f.checked = f.defaultChecked; else f.value = f.defaultValue; }); }, querySelector: () => save };
  fields.forEach((f) => { f.form = form; });
  const dialog = {
    classList: classes(),
    querySelector: () => (plain ? null : fields[0]),
    querySelectorAll: () => fields,
    addEventListener: on,
    removeAttribute() {},
    showModal() {},
  };
  const card = {
    querySelector: (sel) => ({ dialog, "[data-close-card]": shutter, "[data-cancel]": cancel }[sel] || null),
    getAttribute: (n) => ({ "data-unsaved": "Discard?", "data-close": "/back" }[n]),
    addEventListener: (type, fn) => { handlers["card-" + type] = fn; },
  };
  const env = {
    document: { querySelector: () => card },
    window: { confirm: (q) => { log.confirms.push(q); return log.asked; } },
    location: { set href(v) { log.href = v; }, get href() { return log.href; } },
  };
  // The block is the script's own text; the stand-in has no dialog "cancel" of its own to remove.
  new Function(...Object.keys(env), block)(...Object.values(env));
  const click = (el, extra = {}) => { const e = { target: { closest: () => el }, button: 0, preventDefault() {}, ...extra }; handlers["card-click"](e); };
  return { log, save, shutter, cancel, form, dialog, fields, handlers, click };
}
function is(name, got, want) {
  if (JSON.stringify(got) !== JSON.stringify(want)) throw new Error(name + ": " + JSON.stringify(got) + " != " + JSON.stringify(want));
}
const state = (c) => [c.shutter.hidden, c.save.hidden, c.cancel.hidden];

// As saved: Close only, Save moved down and bound to the form.
let title = text("title", "Dentist"), c = build({ fields: [title] });
is("as saved", state(c), [false, true, true]);
is("bound", [c.save.attrs.form, c.form.id, c.log.moved[0] === c.save, c.log.moved[1] === c.shutter], ["cardform", "cardform", true, true]);

// A changed field: Save and Cancel, the field marked; typed back, as saved again.
title.value = "Dentist!"; c.handlers.input();
is("changed", state(c), [true, false, false]);
is("marked", title.classList.set.has("changed"), true);
title.value = "Dentist"; c.handlers.input();
is("typed back", state(c), [false, true, true]);
is("unmarked", title.classList.set.has("changed"), false);

// Each kind of field counts: a checkbox, a select, a select that shows its first option, a multiple.
const box = check(false), pick = select([false, true, false]), first = select([false, false]), many = select([true, false], true);
c = build({ fields: [text("t", ""), box, pick, first, many] });
is("untouched kinds", state(c), [false, true, true]);
box.checked = true; c.handlers.input(); is("checkbox", state(c)[0], true);
box.checked = false; c.handlers.input();
pick.options[1].selected = false; pick.options[2].selected = true; c.handlers.input(); is("select", [state(c)[0], pick.classList.set.has("changed")], [true, true]);
pick.options[2].selected = false; pick.options[1].selected = true; c.handlers.input(); is("select back", state(c)[0], false);
first.options[0].selected = false; first.options[1].selected = true; c.handlers.input(); is("first option", state(c)[0], true);
first.options[1].selected = false; first.options[0].selected = true;
many.options[1].selected = true; c.handlers.input(); is("multiple", state(c)[0], true);

// Cancel while changed discards and closes without the question.
title = text("title", "Dentist"); c = build({ fields: [title] });
title.value = "x"; c.handlers.input();
c.click(c.cancel);
is("cancel", [c.log.href, c.log.confirms, c.log.resets, title.value], ["/back", [], 1, "Dentist"]);

// Escape and the dimmed page ask when changed, and stay when the answer is no.
c = build({ fields: [title = text("title", "a")] });
title.value = "b"; c.handlers.input(); c.log.asked = false;
c.handlers.cancel({ preventDefault() {} });
is("escape asks", [c.log.confirms, c.log.href], [["Discard?"], null]);
c.click(null, { target: c.dialog });
is("backdrop asks", [c.log.confirms.length, c.log.href], [2, null]);
c.log.asked = true; c.click(null, { target: c.dialog });
is("yes goes", c.log.href, "/back");
// ... and a click with a modifier key is the browser's own.
c = build({ fields: [title = text("title", "a")] });
c.click(c.shutter, { ctrlKey: true }); is("ctrl", c.log.href, null);

// Nothing changed: Escape, the backdrop and Close go without asking; a submit ends the question.
c = build({ fields: [title = text("title", "a")] });
c.handlers.cancel({ preventDefault() {} }); c.click(c.shutter);
is("nothing to ask", [c.log.confirms, c.log.href], [[], "/back"]);
c = build({ fields: [title = text("title", "a")] });
title.value = "b"; c.handlers.input(); c.handlers.submit(); c.click(c.shutter);
is("submitted", c.log.confirms, []);

// A card without fields (a question): no Save to move, Close stays.
c = build({ fields: [], plain: true });
is("plain", [c.log.moved, c.shutter.hidden, c.dialog.classList.set.size], [null, false, 0]);
c.click(c.shutter); is("plain closes", c.log.href, "/back");
console.log("ok");
"#;

/// The card shows Close while no field differs and Save and Cancel while one
/// does, marks the differing fields, and Cancel closes without the question. The markup half is
/// on the real cards, the logic half is the script's block under node.
#[test]
fn the_card_s_buttons_follow_its_state() {
    let backend = FakeBackend::new(1);
    let event = backend
        .add_event(nota_core::agenda::edit::EventForm {
            title: "Dentist".to_string(),
            start_date: Some("2026-10-21".to_string()),
            start_time: Some("10:00".to_string()),
            end: nota_core::agenda::journal::EndRow::Point,
            place: String::new(),
            people: Vec::new(),
            notes: String::new(),
            reminders: Vec::new(),
        })
        .expect("event");
    let task = backend.add_task(crate::fake::blank_task("Pay rent"));
    let pages = [
        get(&backend, &format!("/calendar?edit={}", event.get())).text(),
        get(&backend, &format!("/tasks?edit={}", task.get())).text(),
    ];
    for page in &pages {
        // The server's card: Cancel hidden before Close, in the closer; the form keeps its Save.
        let closer = page
            .split("<p class=\"actions closer\">")
            .nth(1)
            .expect("closer");
        let closer = closer.split("</p>").next().expect("end");
        let cancel = closer
            .find(" data-cancel hidden>Cancel</a>")
            .expect("cancel");
        assert!(cancel < closer.find(" data-close-card>Close</a>").expect("close"));
        let body = page.split("<div class=\"editbody\">").nth(1).expect("body");
        let form = body.split("<form").nth(1).expect("form");
        let form = form.split("</form>").next().expect("end");
        assert!(form.contains("<button type=\"submit\">Save</button>"));
        assert!(form.contains(">Cancel</a>"));
    }
    let script = SCRIPT.text();
    for token in [
        "[data-cancel]",
        "[data-close-card]",
        "button[type=submit]",
        "\"cardform\"",
        "\"changed\"",
        "defaultValue",
        "defaultChecked",
        "defaultSelected",
        "data-unsaved",
    ] {
        assert!(script.contains(token), "{token} not in app.js");
    }
    let style = STYLE.text();
    for rule in [
        "#cardform .actions a.button:not(.danger) { display: none; }",
        ".editcard .changed {",
        ".editcard .closer button",
    ] {
        assert!(style.contains(rule), "{rule} not in style.css");
    }
    let from = script.find("var card = ").expect("the card block");
    let to = script
        .find("// The keyboard is the two buttons")
        .expect("the keyboard block");
    let Ok(run) = std::process::Command::new("node")
        .args(["-e", CARD_HARNESS, "--", &script[from..to]])
        .output()
    else {
        eprintln!("node is not installed: the logic of the card's state was not run");
        return;
    };
    assert!(
        run.status.success() && run.stdout.starts_with(b"ok"),
        "{}{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
}

/// The script reads the attributes and classes the week page writes, and the style sheet
/// draws the band, the item in hand and the cell it would land in.
#[test]
fn the_script_and_the_style_know_the_week() {
    let backend = FakeBackend::new(1);
    let mut form = nota_core::agenda::edit::EventForm {
        title: "Dentist".to_string(),
        start_date: Some("2026-10-21".to_string()),
        start_time: Some("10:00".to_string()),
        end: nota_core::agenda::journal::EndRow::Length(60),
        place: String::new(),
        people: Vec::new(),
        notes: String::new(),
        reminders: Vec::new(),
    };
    backend.add_event(form.clone()).expect("event");
    form.start_time = None;
    form.end = nota_core::agenda::journal::EndRow::Point;
    backend.add_event(form).expect("all-day event");
    backend.add_task(nota_core::agenda::edit::TaskForm {
        due_date: Some("2026-10-22".to_string()),
        ..crate::fake::blank_task("Pay rent")
    });
    let page = get(&backend, "/calendar?week=2026-W43").text();
    let script = SCRIPT.text();
    for (name, attribute) in [
        ("monday", strings::A_MONDAY),
        ("step", strings::A_STEP),
        ("hour-px", strings::A_HOUR_PX),
        ("start-px", strings::A_START_PX),
        ("hold-ms", strings::A_HOLD_MS),
        ("move", strings::A_MOVE),
        ("seen", strings::A_SEEN),
        ("start", strings::A_START),
        ("end", strings::A_END),
        ("length", strings::A_LENGTH),
        ("resize", strings::A_RESIZE),
    ] {
        assert_eq!(attribute, format!("data-{name}"));
        assert!(script.contains(&format!("\"{name}\"")) || script.contains(attribute));
    }
    for markup in [
        " data-monday=\"",
        " data-move=\"",
        " data-resize=\"\"",
        "<div class=\"ad\" style=",
        "<div class=\"day\" style=",
        "<div class=\"due\" style=",
        "<div class=\"due k\">",
    ] {
        assert!(page.contains(markup), "{markup} not in the week");
    }
    for token in [
        ".cal[data-monday]",
        "[data-move]",
        "\"pointerdown\"",
        "\"pointerup\"",
        "\"pointercancel\"",
        "\"touchmove\"",
        "\"drag\"",
        "\"over\"",
        "\"k\"",
    ] {
        assert!(script.contains(token), "{token} not in app.js");
    }
    let style = STYLE.text();
    for rule in [
        ".cal.has-due .day",
        ".cal .due",
        ".tk",
        "[data-move]",
        ".rz",
        ".drag",
        ".cal .over",
    ] {
        assert!(style.contains(rule), "{rule} not in style.css");
    }
    // The script keeps no words of its own and talks to no one but the device.
    assert!(!script.contains("fetch("));
}

/// What the script's place-keeping block does with a stand-in page, run by node (the script is the
/// only JavaScript of the project; the test is skipped on a machine without node). Each case is
/// `[name, ...]` and the harness throws on the first one that differs.
const PLACE_HARNESS: &str = r#"
const block = process.argv[1];
function load({ store, scrollY = 0, top = 100, monday = "2026-10-19", now = 1000, grid = true, broken = false }) {
  const log = { scrolled: [], submit: null };
  const storage = broken
    ? { getItem() { throw new Error("no"); }, setItem() { throw new Error("no"); }, removeItem() { throw new Error("no"); } }
    : { getItem: (k) => (store.has(k) ? store.get(k) : null), setItem: (k, v) => store.set(k, String(v)), removeItem: (k) => store.delete(k) };
  const el = {
    getAttribute: () => monday,
    getBoundingClientRect: () => ({ top: top - log.y }),
  };
  log.y = scrollY;
  const document = {
    querySelector: () => (grid ? el : null),
    addEventListener: (type, fn) => { if (type === "submit") log.submit = fn; },
  };
  const env = { document, sessionStorage: storage, Date: { now: () => now }, scrollTo: (x, y) => log.scrolled.push(y) };
  env.scrollY = scrollY;
  const keep = new Function(...Object.keys(env), block + "; return keepPlace;")(...Object.values(env));
  return Object.assign(log, { keep });
}
function is(name, got, want) {
  if (JSON.stringify(got) !== JSON.stringify(want)) throw new Error(name + ": " + JSON.stringify(got) + " != " + JSON.stringify(want));
}
const undo = { target: { classList: { contains: (c) => c === "undobar" } } };
const other = { target: { classList: { contains: () => false } } };

// A drop saves the place counted from the grid; the next load of the week puts it back below an Undo bar.
let store = new Map();
load({ store, scrollY: 700, now: 5000 }).keep();
is("saved", store.get("place"), "2026-10-19 600 5000");
const back = load({ store, top: 160, now: 9000 });
is("restored", back.scrolled, [760]);
is("once", store.size, 0);
is("not twice", load({ store, top: 160, now: 9001 }).scrolled, []);

// The Undo bar saves, another form does not.
store = new Map();
const page = load({ store, scrollY: 300, now: 100 });
page.submit(other);
is("other form", store.size, 0);
page.submit(undo);
is("undo saved", store.get("place"), "2026-10-19 200 100");
is("undo restored", load({ store, now: 200 }).scrolled, [300]);

// Another week, an old value, a value from the future, rubbish: nothing moves and nothing is kept.
const cases = [
  ["foreign week", "2026-10-12 600 5000", {}],
  ["stale", "2026-10-19 600 5000", { now: 5000 + 30000 }],
  ["future", "2026-10-19 600 50000", { now: 5000 }],
  ["no stamp", "2026-10-19 600", {}],
  ["rubbish", "x", {}],
  ["empty", "", {}],
];
for (const [name, value, extra] of cases) {
  store = new Map([["place", value]]);
  is(name, load({ store, now: 6000, ...extra }).scrolled, []);
  is(name + " dropped", store.size, 0);
}

// Just inside the window it still counts; a page without a week leaves the store alone.
store = new Map([["place", "2026-10-19 50 5000"]]);
is("recent", load({ store, now: 5000 + 29999 }).scrolled, [150]);
store = new Map([["place", "2026-10-19 50 5000"]]);
is("no grid", load({ store, now: 6000, grid: false }).scrolled, []);
is("no grid keeps", store.size, 1);

// A browser that refuses storage breaks nothing.
const refused = load({ store: new Map(), broken: true });
refused.keep();
is("refused", refused.scrolled, []);
console.log("ok");
"#;

/// The week keeps its scroll position over the reload of a drop and of its
/// Undo: saved by both, put back once, only for the same week, only when recent.
#[test]
fn the_week_keeps_its_place_over_a_drop_and_its_undo() {
    let script = SCRIPT.text();
    // The drop saves just before its form goes out (it is `form.submit()`, which fires no event);
    // the Undo bar is a form the page draws, saved on its submit event.
    assert!(script.contains("keepPlace();\n    form.submit();"));
    assert!(script.contains("\"submit\""));
    assert!(script.contains("undobar"));
    let from = script.find("var weekGrid").expect("the grid");
    let to = script
        .find("// Drag and drop in the week")
        .expect("the drag block");
    let block = &script[from..to];
    let Ok(run) = std::process::Command::new("node")
        .args(["-e", PLACE_HARNESS, "--", block])
        .output()
    else {
        eprintln!("node is not installed: the logic of the saved place was not run");
        return;
    };
    assert!(
        run.status.success() && run.stdout.starts_with(b"ok"),
        "{}{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
}

/// The hooks the hover, drag and resize looks hang on are in the week page, and
/// the style sheet and the script use them; touch gets none of the hover rules.
#[test]
fn draggable_things_carry_the_hooks_of_their_looks() {
    let backend = FakeBackend::new(1);
    backend
        .add_event(nota_core::agenda::edit::EventForm {
            title: "Dentist".to_string(),
            start_date: Some("2026-10-21".to_string()),
            start_time: Some("10:00".to_string()),
            end: nota_core::agenda::journal::EndRow::Length(60),
            place: String::new(),
            people: Vec::new(),
            notes: String::new(),
            reminders: Vec::new(),
        })
        .expect("event");
    backend.add_task(nota_core::agenda::edit::TaskForm {
        due_date: Some("2026-10-22".to_string()),
        ..crate::fake::blank_task("Pay rent")
    });
    let page = get(&backend, "/calendar?week=2026-W43").text();
    let event = page.split("<a class=\"ev\"").nth(1).expect("event box");
    let event = event.split('>').next().expect("tag");
    assert!(event.contains(" data-move=\"") && event.contains(" data-resize=\""));
    let chip = page.split("<a class=\"tk\"").nth(1).expect("DUE chip");
    let chip = chip.split('>').next().expect("tag");
    assert!(chip.contains(" data-move=\"") && !chip.contains("data-resize"));

    let style = STYLE.text();
    let hover = style
        .split("@media (hover: hover)")
        .nth(1)
        .expect("hover block");
    let hover = hover.split("\n}").next().expect("block end");
    for rule in [
        ".ev[data-move]:hover",
        ".tk[data-move]:hover",
        "box-shadow",
        ".rz:hover",
        "dotted",
    ] {
        assert!(hover.contains(rule), "{rule} not in the hover block");
    }
    // The strip answers the pointer with the resize cursor, the item in hand has a stronger shadow.
    let strip = style.split(".rz {").nth(1).expect("strip");
    assert!(strip
        .split('}')
        .next()
        .expect("rule")
        .contains("cursor: ns-resize"));
    assert!(style.contains(".cal [data-move].drag { box-shadow: 5px 5px 0"));
    // The pressed look of touch is the `.drag` class alone, outside the hover block.
    assert!(!hover.contains(".drag"));
    // The script adds the strip to exactly the events that have a bottom edge to drag.
    let script = SCRIPT.text();
    assert!(script.contains(".ev[data-resize]") && script.contains("\"rz\""));
}

/// On a phone the page must not be wider than the screen. Measured in a headless
/// browser at 360 and 412 px (no element right of the viewport on 14 pages); the host can only
/// keep the rules that did it: the pager's buttons wrap, the week's day names break in two, and a
/// row without a number lets its title span two columns.
#[test]
fn the_style_sheet_keeps_the_narrow_page_from_scrolling_sideways() {
    let style = STYLE.text();
    let pager = style.split(".pager {").nth(1).expect("pager rule");
    let pager = pager.split('}').next().expect("rule end");
    assert!(pager.contains("flex-wrap: wrap"));
    assert!(style.contains(".pager a"));
    let narrow = style
        .split("@media (max-width: 860px)")
        .nth(1)
        .expect("narrow block");
    assert!(narrow.contains(".cal .h { padding: 8px 3px; font-size: 9px; white-space: normal; }"));
    assert!(style.contains(".row > .t:first-child { grid-column: 1 / 3; }"));
    let button = style
        .split("button[type=\"submit\"], .button, .pager a {")
        .nth(1)
        .and_then(|rule| rule.split('}').next())
        .expect("button rule");
    assert!(button.contains("white-space: nowrap"));
}

#[test]
fn files_are_served_with_their_type_and_cached_by_build() {
    let fake = FakeBackend::new(1);
    let etag = format!("\"{BuildId}\"");
    for asset in ALL {
        let answer = get(&fake, asset.path);
        assert_eq!(answer.code, 200, "{}", asset.path);
        assert_eq!(answer.header("content-type"), Some(asset.content_type));
        assert_eq!(answer.header("cache-control"), Some(asset.cache));
        assert_eq!(answer.header("etag"), Some(etag.as_str()));
        assert_eq!(answer.body, asset.body);
        // The pages link them with the version in the query.
        let versioned = get(&fake, &format!("{}?v={BuildId}", asset.path));
        assert_eq!(versioned.body, asset.body);

        let held = get_with(&fake, asset.path, &format!("If-None-Match: {etag}"));
        assert_eq!(held.code, 304);
        assert!(held.body.is_empty());
        assert_eq!(held.header("content-length"), None);
        assert_eq!(held.header("etag"), Some(etag.as_str()));
        let weak = get_with(
            &fake,
            asset.path,
            &format!("If-None-Match: \"x\", W/{etag}"),
        );
        assert_eq!(weak.code, 304);
        let old = get_with(&fake, asset.path, "If-None-Match: \"0000000000000000\"");
        assert_eq!(old.code, 200);
    }
    assert_eq!(STYLE.cache, "max-age=86400");
    let post_css = request(
        &fake,
        "POST /a/style.css HTTP/1.1\r\nHost: nota.local\r\n\r\n",
    );
    assert_eq!(post_css.code, 405);
    assert_eq!(get(&fake, "/a/other.css").code, 404);
    assert_eq!(get(&fake, "/assets/fonts/other.woff2").code, 404);
    assert_eq!(BuildId.to_string().len(), 16);
}

#[test]
fn pages_link_the_files_of_this_build() {
    let html = get(&FakeBackend::new(1), "/").text();
    assert!(html.contains(&format!(
        "<link rel=\"stylesheet\" href=\"/a/style.css?v={BuildId}\">"
    )));
    assert!(html.contains(&format!(
        "<script src=\"/a/app.js?v={BuildId}\" defer></script>"
    )));
    assert!(html.contains("<link rel=\"icon\" href=\"/favicon.svg\" type=\"image/svg+xml\">"));
    assert!(!html.contains("<svg"), "the page draws no pictures");
}

/// The only icons of the page are the state shapes of `more.css`, spans
/// with a hidden text and a `title`; no picture, sprite or image.
#[test]
fn the_page_draws_only_the_state_icons() {
    let css = MORE_STYLE.text();
    let shapes = ["none", "wait", "work", "done", "fail", "aside", "nosp"];
    for shape in shapes {
        assert!(
            css.contains(&format!(".st.{shape}")) || shape == "none",
            "{shape}"
        );
    }
    let mut seen = 0;
    for (target, page) in every_page() {
        for tag in ["<svg", "<img", "<use", "<canvas"] {
            assert!(!page.contains(tag), "{target}: {tag}");
        }
        for piece in page.split("<span class=\"st ").skip(1) {
            let shape = piece.split(['"', ' ']).next().expect("shape");
            assert!(shapes.contains(&shape), "{target}: {shape}");
            let tag = &piece[..piece.find('>').expect("end of tag")];
            let decorative = tag.contains("aria-hidden=\"true\"");
            assert!(decorative || tag.contains(" title=\""), "{target}: {tag}");
            assert!(
                decorative || piece[tag.len()..].starts_with("><span class=\"vh\">"),
                "{target}"
            );
            seen += 1;
        }
    }
    assert!(seen > 20, "the list's rows and key were seen: {seen}");
}

/// redrawn perforated: the logo is a 156 × 24 box that the rail paints in the page's ink through a
/// mask: `micro` one path, NOTA one path filled with a pattern of a cell and its hole; the files
/// are the grids the icon generator's own check compares.
#[test]
fn the_logo_is_a_mask_of_the_rail_in_the_pages_ink() {
    let logo = LOGO.text();
    assert!(logo.contains("viewBox=\"0 0 156 24\""));
    assert_eq!(logo.matches("<pattern ").count(), 1);
    assert_eq!(logo.matches("<path ").count(), 3);
    assert_eq!(
        logo.matches("fill=").count(),
        logo.matches("fill=\"url(#h)\"").count(),
        "the mask takes the colour from the page"
    );
    let style = STYLE.text();
    let rule = style
        .lines()
        .find(|l| l.starts_with(".rail .logo"))
        .expect("the rail's logo rule");
    for needle in [
        "width: 156px",
        "height: 24px",
        "background: var(--ink)",
        "mask: url(/logo.svg)",
    ] {
        assert!(rule.contains(needle), "{needle}");
    }
    assert_eq!(LOGO.path, "/logo.svg");
    assert_eq!(get(&FakeBackend::new(1), "/logo.svg").text(), logo);
}

#[test]
fn every_page_has_the_logo_link_at_the_top_of_the_rail() {
    for (target, page) in every_page() {
        assert_eq!(page.matches("class=\"logo\"").count(), 1, "{target}");
    }
}
