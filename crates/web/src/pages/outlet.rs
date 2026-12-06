// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Outlet group of the settings page and its two questions: switch, URL, token (write-only),
//! the seven kinds, transcripts, audio, pull, the status and Clear. Server-rendered: every form
//! works without a script (`/a/more.js` only shows the audio warning when the box is ticked). The
//! token has no place in any value, placeholder or message here.
//!
//! The group's **Changes from n8n** (`OutletView.changes`); the audio box's total from the
//! list pages is `AudioTotal`; `OutletView` is the group's view.
//!
//! Also `confirm_clear`, `confirm_url`, `Typed`, `Refusal`; the texts are `pages/strings/outlet.rs`.

use nota_core::outlet::derive::Switches;
use nota_core::outlet::existing::AudioTotal;
use nota_core::outlet::sendtest::{SendTest, TestDone};
use nota_core::outlet::settings::{OutletForm, TokenError, UrlError};
use nota_core::outlet::state::Note;
use nota_core::outlet::undo::Head;
use nota_core::outlet::wire::EventKind;
use nota_core::params::{K_OUT_TOKEN_MAX, K_OUT_URL_MAX};
use nota_core::tz::TzRule;

use super::setup::REFRESH_SECS;
use super::{form_error, layout, layout_refreshing_more, strings, Readouts, Section};
use crate::backend::{ExistingView, OutletView};
use crate::html::Html;

/// The form as typed, for the page that shows a refused save again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Typed<'a> {
    pub on: bool,
    pub url: &'a str,
    pub switches: Switches,
    pub transcripts: bool,
    pub audio: bool,
    pub pull: bool,
}

impl<'a> Typed<'a> {
    /// The settings as they are saved.
    pub fn of(form: &'a OutletForm) -> Typed<'a> {
        Typed {
            on: form.on,
            url: form.url.as_ref().map_or("", |url| url.as_str()),
            switches: form.switches,
            transcripts: form.transcripts,
            audio: form.audio,
            pull: form.pull,
        }
    }
}

/// A save the page refused, shown again with its reason; what was typed as the token never is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal<'a> {
    Url { typed: Typed<'a>, reason: UrlError },
    Token { reason: TokenError },
}

/// The group.
pub fn group(
    main: &mut Html,
    view: &OutletView,
    tz: &TzRule,
    home: bool,
    refusal: Option<Refusal<'_>>,
) {
    main.raw("<section class=\"card\" id=\"outlet\"><h2>")
        .text(strings::OUTLET_TITLE)
        .raw("</h2><p class=\"note\">")
        .text(strings::OUTLET_NOTE)
        .raw("</p>");
    status(main, view, tz);
    let (typed, url_reason) = match refusal {
        Some(Refusal::Url { typed, reason }) => (typed, Some(reason)),
        _ => (Typed::of(&view.settings.form), None),
    };
    main.raw("<form method=\"post\" action=\"/settings/outlet\" class=\"fields\">");
    if let Some(reason) = url_reason {
        form_error(main, &strings::outlet_not_saved(reason));
    }
    checkbox(
        main,
        strings::F_OUT_ON,
        strings::OUT_LABEL_ON,
        typed.on,
        false,
    );
    main.raw("<label for=\"outlet-url\">")
        .text(strings::OUT_LABEL_URL)
        .raw("</label><input id=\"outlet-url\" name=\"")
        .text(strings::F_OUT_URL)
        .raw("\" type=\"text\" inputmode=\"url\" maxlength=\"")
        .display(K_OUT_URL_MAX)
        .raw("\" autocomplete=\"off\" autocapitalize=\"none\" spellcheck=\"false\" aria-describedby=\"outlet-url-hint\" value=\"")
        .text(typed.url)
        .raw("\"><p class=\"hint\" id=\"outlet-url-hint\">")
        .text(strings::OUT_HINT_URL)
        .raw("</p><fieldset class=\"kinds\"><legend class=\"lbl\">")
        .text(strings::OUT_KINDS)
        .raw("</legend>");
    for kind in EventKind::ALL {
        checkbox(
            main,
            strings::out_kind_field(kind),
            strings::out_kind_label(kind),
            typed.switches.allows(kind),
            false,
        );
    }
    main.raw("</fieldset>");
    checkbox(
        main,
        strings::F_OUT_TRANSCRIPTS,
        strings::OUT_LABEL_TRANSCRIPTS,
        typed.transcripts,
        false,
    );
    checkbox(
        main,
        strings::F_OUT_AUDIO,
        strings::OUT_LABEL_AUDIO,
        typed.audio,
        true,
    );
    main.raw("<p class=\"hint warn\" data-outlet-warn>")
        .text(strings::OUT_AUDIO_WARNING)
        .raw("</p>");
    checkbox(
        main,
        strings::F_OUT_PULL,
        strings::OUT_LABEL_PULL,
        typed.pull,
        false,
    );
    main.raw("<button type=\"submit\">")
        .text(strings::OUT_SAVE)
        .raw("</button></form>");
    token(main, view, refusal);
    test(main, view, home);
    existing(main, view);
    changes(main, view, tz);
    if view.waiting > 0 {
        main.raw("<div class=\"actions\"><a class=\"button\" href=\"/settings/outlet/clear\">")
            .text(strings::OUT_CLEAR)
            .raw(" (")
            .display(view.waiting)
            .raw(")</a></div>");
    }
    main.raw("</section>");
}

/// The two lines of `OutletState::status` in words.
fn status(main: &mut Html, view: &OutletView, tz: &TzRule) {
    main.raw("<p><span class=\"lbl\">")
        .text(strings::OUT_STATUS_TERM)
        .raw("</span> <strong>")
        .text(&strings::out_line(view.status.line))
        .raw("</strong></p>");
    let local = match view.status.note {
        Note::Last { at, .. } => tz.local_from_utc(at),
        _ => None,
    };
    if let Some(note) = strings::out_note(view.status.note, local.as_ref()) {
        if strings::out_alarming(&view.status) {
            form_error(main, &note);
        } else {
            main.raw("<p class=\"note\">").text(&note).raw("</p>");
        }
    }
}

/// The token: whether one is set, a write-only field, and remove. Nothing here can show it.
fn token(main: &mut Html, view: &OutletView, refusal: Option<Refusal<'_>>) {
    let set = view.settings.token_set;
    main.raw("<h3>")
        .text(strings::OUT_TOKEN_TITLE)
        .raw("</h3><p>")
        .text(if set {
            strings::OUT_TOKEN_IS_SET
        } else {
            strings::OUT_TOKEN_NOT_SET
        })
        .raw("</p>");
    if let Some(Refusal::Token { reason }) = refusal {
        form_error(main, &strings::outlet_not_saved(reason));
    }
    main.raw("<form method=\"post\" action=\"/settings/outlet/token\" class=\"fields\">")
        .raw("<label for=\"outlet-token\">")
        .text(strings::OUT_TOKEN_LABEL)
        .raw("</label><input id=\"outlet-token\" name=\"")
        .text(strings::F_OUT_TOKEN)
        .raw("\" type=\"password\" maxlength=\"")
        .display(K_OUT_TOKEN_MAX)
        .raw("\" required autocomplete=\"off\" autocapitalize=\"none\" spellcheck=\"false\" aria-describedby=\"outlet-token-hint\">")
        .raw("<p class=\"hint\" id=\"outlet-token-hint\">")
        .text(strings::OUT_TOKEN_HINT)
        .raw("</p><button type=\"submit\">")
        .text(if set {
            strings::OUT_TOKEN_REPLACE
        } else {
            strings::OUT_TOKEN_SAVE
        })
        .raw("</button></form>");
    if set {
        main.raw("<form method=\"post\" action=\"/settings/outlet/token/remove\"><button type=\"submit\" class=\"danger\">")
            .text(strings::OUT_TOKEN_REMOVE)
            .raw("</button></form>");
    }
}

/// **Send test**: the button while the device is on the home network with a URL
/// and a token, else the one line that says what is missing; the last result after it.
fn test(main: &mut Html, view: &OutletView, home: bool) {
    main.raw("<h3>")
        .text(strings::OUT_TEST_TITLE)
        .raw("</h3><p class=\"hint\">")
        .text(strings::OUT_TEST_HINT)
        .raw("</p>");
    let ready = view.settings.form.url.is_some() && view.settings.token_set;
    if !home {
        main.raw("<p class=\"note\">")
            .text(strings::OUT_TEST_NEEDS_HOME)
            .raw("</p>");
    } else if !ready {
        main.raw("<p class=\"note\">")
            .text(strings::OUT_TEST_NEEDS_SETUP)
            .raw("</p>");
    } else if view.test.is_running() {
        main.raw("<p><a class=\"button\" href=\"/settings/outlet/test\">")
            .text(strings::OUT_TEST_SENDING_SHORT)
            .raw("</a></p>");
    } else {
        main.raw("<form method=\"post\" action=\"/settings/outlet/test\"><button type=\"submit\">")
            .text(strings::OUT_TEST_BUTTON)
            .raw("</button></form>");
    }
    if let SendTest::Done(done) = view.test {
        result_line(main, done);
    }
}

/// **Send existing data**: offered while OUTLET is on; the question names the counts.
fn existing(main: &mut Html, view: &OutletView) {
    if !view.settings.form.on {
        return;
    }
    main.raw("<h3>")
        .text(strings::OUT_EXISTING_TITLE)
        .raw("</h3><p class=\"hint\">")
        .text(strings::OUT_EXISTING_HINT)
        .raw("</p><p><a class=\"button\" href=\"/settings/outlet/existing\">")
        .text(strings::OUT_EXISTING_BUTTON)
        .raw("</a></p>");
}

/// **Changes from n8n**: the changes n8n's commands made, newest first, with an Undo
/// each (a form of its own; a change already undone says so).
fn changes(main: &mut Html, view: &OutletView, tz: &TzRule) {
    main.raw("<h3>")
        .text(strings::OUT_CHANGES_TITLE)
        .raw("</h3><p class=\"hint\">")
        .text(strings::OUT_CHANGES_HINT)
        .raw("</p>");
    if view.changes.is_empty() {
        main.raw("<p class=\"note\">")
            .text(strings::OUT_CHANGES_NONE)
            .raw("</p>");
        return;
    }
    main.raw("<ul class=\"changes\">");
    for head in &view.changes {
        main.raw("<li><span>");
        let local = (head.at.get() > 0)
            .then(|| tz.local_from_utc(head.at))
            .flatten();
        if let Some(local) = local {
            main.text(&nota_core::format::fmt_date_time(&local))
                .raw(" ");
        }
        main.text(&strings::out_change(head)).raw("</span> ");
        if head.undone {
            main.raw("<em>").text(strings::OUT_UNDONE).raw("</em>");
        } else {
            main.raw("<form method=\"post\" action=\"/settings/outlet/undo\" class=\"inline\">");
            hidden(main, strings::F_OUT_CHANGE, &head.n.to_string());
            main.raw("<button type=\"submit\">")
                .text(strings::OUT_UNDO)
                .raw("</button></form>");
        }
        main.raw("</li>");
    }
    main.raw("</ul>");
}

/// `Changed since. Undo anyway?`: the item was edited after the change n8n made (the organising's
/// question). The second post says `anyway=1`.
pub fn confirm_undo(head: &Head, readouts: &Readouts) -> Html {
    let mut main = Html::new();
    main.raw("<h1>")
        .text(strings::OUT_UNDO_TITLE)
        .raw("</h1><section class=\"card\"><p class=\"when\">")
        .text(&strings::out_change(head))
        .raw("</p><p>")
        .text(strings::OUT_UNDO_CHANGED_SINCE)
        .raw("</p><form method=\"post\" action=\"/settings/outlet/undo\" class=\"fields\">");
    hidden(&mut main, strings::F_OUT_CHANGE, &head.n.to_string());
    hidden(&mut main, strings::F_OUT_ANYWAY, "1");
    main.raw("<button type=\"submit\" class=\"danger\">")
        .text(strings::OUT_UNDO_ANYWAY)
        .raw("</button> <a class=\"button\" href=\"/settings/connections#outlet\">")
        .text(strings::CANCEL)
        .raw("</a></form></section>");
    layout(
        Some(Section::Settings),
        strings::OUT_UNDO_TITLE,
        None,
        readouts,
        &main,
    )
}

/// The result of the last test, as a note (an alert when the receiver refused it).
fn result_line(main: &mut Html, done: TestDone) {
    let refused = matches!(
        done,
        TestDone::Answered {
            class: nota_core::outlet::answer::Class::Problem(_),
            ..
        }
    );
    let words = format!(
        "{}: {}",
        strings::OUT_TEST_LAST,
        strings::out_test_result(done)
    );
    if refused {
        form_error(main, &words);
    } else {
        main.raw("<p class=\"note\">").text(&words).raw("</p>");
    }
}

/// `GET /settings/outlet/test` while the test runs: the page asks again every
/// [`REFRESH_SECS`] without a script, and `more.js` asks sooner (`data-test-wait`).
pub fn test_progress(readouts: &Readouts) -> Html {
    let mut main = Html::new();
    main.raw("<h1>")
        .text(strings::OUT_TEST_TITLE)
        .raw("</h1><p class=\"card progress\" role=\"status\" data-test-wait>")
        .text(strings::OUT_TEST_SENDING)
        .raw("</p>");
    layout_refreshing_more(
        Some(Section::Settings),
        strings::OUT_TEST_TITLE,
        REFRESH_SECS,
        readouts,
        &main,
    )
}

/// `GET /settings/outlet/test` once the test ended: the result and the way back.
pub fn test_result(done: TestDone, readouts: &Readouts) -> Html {
    let mut main = Html::new();
    main.raw("<h1>")
        .text(strings::OUT_TEST_TITLE)
        .raw("</h1><section class=\"card\">");
    result_line(&mut main, done);
    main.raw("<p><a class=\"button\" href=\"/settings/connections#outlet\">")
        .text(strings::OUT_TEST_BACK)
        .raw("</a></p></section>");
    layout(
        Some(Section::Settings),
        strings::OUT_TEST_TITLE,
        None,
        readouts,
        &main,
    )
}

/// A checkbox that posts `name=1` when ticked and nothing when not.
fn checkbox(main: &mut Html, name: &str, label: &str, checked: bool, audio: bool) {
    main.raw("<label class=\"chk\"><input type=\"checkbox\" name=\"")
        .text(name)
        .raw("\" value=\"1\"");
    if checked {
        main.raw(" checked");
    }
    if audio {
        main.raw(" data-outlet-audio");
    }
    main.raw("><span>").text(label).raw("</span></label>");
}

/// A hidden field of a question's form.
fn hidden(main: &mut Html, name: &str, value: &str) {
    main.raw("<input type=\"hidden\" name=\"")
        .text(name)
        .raw("\" value=\"")
        .text(value)
        .raw("\">");
}

/// The question of **Clear**: the count, and a post that empties the outbox.
pub fn confirm_clear(waiting: u32, readouts: &Readouts) -> Html {
    let mut main = Html::new();
    main.raw("<h1>")
        .text(strings::OUT_CLEAR_TITLE)
        .raw("</h1><section class=\"card\"><p>")
        .text(&strings::out_clear_question(waiting))
        .raw("</p><p>")
        .text(strings::OUT_CLEAR_NOTE)
        .raw("</p><form method=\"post\" action=\"/settings/outlet/clear\">")
        .raw("<button type=\"submit\" class=\"danger\">")
        .text(strings::OUT_CLEAR_YES)
        .raw("</button> <a class=\"button\" href=\"/settings/connections#outlet\">")
        .text(strings::CANCEL)
        .raw("</a></form></section>");
    layout(
        Some(Section::Settings),
        strings::OUT_CLEAR_TITLE,
        None,
        readouts,
        &main,
    )
}

/// The question of a changed address: the form again as hidden fields with
/// `empty=1`; "no" saves nothing.
pub fn confirm_url(typed: &Typed<'_>, waiting: u32, readouts: &Readouts) -> Html {
    let mut main = Html::new();
    main.raw("<h1>")
        .text(strings::OUT_URL_TITLE)
        .raw("</h1><section class=\"card\"><p>")
        .text(&strings::out_url_question(waiting))
        .raw("</p><p>")
        .text(strings::OUT_URL_NOTE)
        .raw("</p><form method=\"post\" action=\"/settings/outlet\">");
    hidden(&mut main, strings::F_OUT_EMPTY, "1");
    hidden(&mut main, strings::F_OUT_URL, typed.url);
    for (name, on) in [
        (strings::F_OUT_ON, typed.on),
        (strings::F_OUT_TRANSCRIPTS, typed.transcripts),
        (strings::F_OUT_AUDIO, typed.audio),
        (strings::F_OUT_PULL, typed.pull),
    ] {
        if on {
            hidden(&mut main, name, "1");
        }
    }
    for kind in EventKind::ALL {
        if typed.switches.allows(kind) {
            hidden(&mut main, strings::out_kind_field(kind), "1");
        }
    }
    main.raw("<button type=\"submit\" class=\"danger\">")
        .text(strings::OUT_URL_YES)
        .raw("</button> <a class=\"button\" href=\"/settings/connections#outlet\">")
        .text(strings::CANCEL)
        .raw("</a></form></section>");
    layout(
        Some(Section::Settings),
        strings::OUT_URL_TITLE,
        None,
        readouts,
        &main,
    )
}

/// The question of **Send existing data**: the counts of the lines, the
/// post that carries the count it named, and in its own box the recordings' audio with their total
/// size. Only what can be done is offered: a run under way, a device that is not ready and an
/// empty device have a sentence and the way back.
pub fn confirm_existing(
    existing: &ExistingView,
    audio: Option<AudioTotal>,
    readouts: &Readouts,
) -> Html {
    let mut main = Html::new();
    main.raw("<h1>")
        .text(strings::OUT_EXISTING_TITLE)
        .raw("</h1><section class=\"card\">");
    let audio = audio.filter(|total| existing.audio_on && total.count > 0);
    if existing.running {
        sentence(&mut main, strings::OUT_EXISTING_RUNNING);
    } else if !existing.ready {
        sentence(&mut main, strings::OUT_EXISTING_NOT_READY);
    } else if existing.counts.lines() == 0 && audio.is_none() {
        sentence(&mut main, strings::OUT_EXISTING_NOTHING);
    } else {
        main.raw("<p>")
            .text(&strings::out_existing_question(&existing.counts))
            .raw("</p><p>")
            .text(strings::OUT_EXISTING_NOTE)
            .raw(
                "</p><form method=\"post\" action=\"/settings/outlet/existing\" class=\"fields\">",
            );
        hidden(
            &mut main,
            strings::F_OUT_LINES,
            &existing.counts.lines().to_string(),
        );
        if !existing.audio_on || audio.is_some() {
            audio_box(&mut main, existing, audio);
        }
        main.raw("<button type=\"submit\">")
            .text(strings::OUT_EXISTING_YES)
            .raw("</button> <a class=\"button\" href=\"/settings/connections#outlet\">")
            .text(strings::CANCEL)
            .raw("</a></form>");
    }
    main.raw("<p><a class=\"button\" href=\"/settings/connections#outlet\">")
        .text(strings::OUT_EXISTING_BACK)
        .raw("</a></p></section>");
    layout(
        Some(Section::Settings),
        strings::OUT_EXISTING_TITLE,
        None,
        readouts,
        &main,
    )
}

fn sentence(main: &mut Html, words: &str) {
    main.raw("<p>").text(words).raw("</p>");
}

/// The recordings' audio, apart from the lines: a box of its own, ticked by the user and never by
/// default; without **send audio** only the sentence that says why there is none.
fn audio_box(main: &mut Html, existing: &ExistingView, audio: Option<AudioTotal>) {
    main.raw("<h3>")
        .text(strings::OUT_EXISTING_AUDIO_TITLE)
        .raw("</h3>");
    match (existing.audio_on, audio) {
        (false, _) => sentence(main, strings::OUT_EXISTING_AUDIO_OFF),
        (true, None) => {}
        (true, Some(total)) => {
            checkbox(
                main,
                strings::F_OUT_AUDIO,
                &strings::out_existing_audio(total.count, total.bytes, total.too_long),
                false,
                false,
            );
            main.raw("<p class=\"hint warn\">")
                .text(strings::OUT_AUDIO_WARNING)
                .raw("</p>");
        }
    }
}
