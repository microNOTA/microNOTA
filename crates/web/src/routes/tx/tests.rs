// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

use nota_core::format::fmt_recorded;
use nota_core::organise::answer::OrgReason;
use nota_core::organise::queue::OrgState;
use nota_core::settings::sending::{
    Hm, Stop, Stops, MOMENTS, NOTHING_STOPS, NOW, SENT_FOR, STOPPED_BY,
};
use nota_core::time::UnixSecs;
use nota_core::transcribe::answer::{Class, NetKind, Problem};
use nota_core::transcribe::session::{FailureClass, LastFailure, SkipReason};
use nota_core::transcribe::state::Reason;

use super::*;
use crate::backend::{MemoResult, Transcript};
use crate::fake::{FakeBackend, JOIN_POLLS};
use crate::pages::strings;
use crate::routes::respond;
use crate::routes::test_http::{get, post, request, split, written, Answer};

const SAME: &str = "Sec-Fetch-Site: same-origin\r\n";
const CROSS: &str = "Sec-Fetch-Site: cross-site\r\n";
/// A key and a transcript the sweep looks for.
const KEY: &str = "sk-test-SECRETKEY-123";
const WORDS: &str = "ZEBRA-TRANSCRIPT-MARK";

fn id(n: u32) -> RecordingId {
    RecordingId::new(n).expect("id")
}

/// A device with `TRANSCRIBE` on and a key, ten memos, none queued.
fn ready() -> FakeBackend {
    let fake = FakeBackend::new(10);
    fake.set_transcribe_on(true);
    fake.set_key(Some(KEY));
    fake
}

fn transcript(text: &str) -> Transcript {
    Transcript {
        text: text.to_string(),
        at: Some(UnixSecs::new(1_792_000_000)),
        model: "gpt-transcribe".to_string(),
    }
}

fn assert_redirect(answer: &Answer, location: &str) {
    assert_eq!(answer.code, 303, "{}", answer.head);
    assert_eq!(answer.header("location"), Some(location));
}

fn on_the_hotspot(fake: &FakeBackend) {
    fake.set_mode(
        NetworkMode::Hotspot {
            ssid: "NOTA-3F2A".to_string(),
        },
        std::net::Ipv4Addr::new(192, 168, 4, 1),
        None,
    );
}

/// The `<section id="transcription">` of the settings page.
fn group(fake: &FakeBackend) -> String {
    let html = get(fake, "/settings/transcription").text();
    let start = html.find("<section class=\"card\" id=\"transcription\">");
    let start = start.expect("the transcription group");
    let end = start + html[start..].find("</section>").expect("end of group");
    html[start..end].to_string()
}

// ---- the detail's process again -------------------------------------------------------------

/// How many buttons the detail of memo 7 has.
fn buttons(fake: &FakeBackend) -> usize {
    get(fake, "/r/7")
        .text()
        .matches("action=\"/r/7/again\"")
        .count()
}

#[test]
fn the_detail_offers_one_process_again_for_the_states_that_may_be_queued() {
    let fake = ready();
    let button = "<form method=\"post\" action=\"/r/7/again\"><button type=\"submit\">";
    let html = get(&fake, "/r/7").text();
    assert!(html.contains(&format!("{button}Process again</button></form>")));
    assert_eq!(buttons(&fake), 1, "one, not one per step");
    for state in [
        MemoState::Failed(Reason::RejectedAudio),
        MemoState::NoSpeech,
        MemoState::SetAside(Reason::Transient(Class::Net(NetKind::Timeout))),
    ] {
        fake.set_tx_state(id(7), state);
        assert_eq!(buttons(&fake), 1, "{state:?}");
    }
    for state in [MemoState::Queued, MemoState::Working] {
        fake.set_tx_state(id(7), state);
        assert_eq!(buttons(&fake), 0, "{state:?}");
    }
}

#[test]
fn a_transcribed_memo_has_the_button_for_the_organising_only_and_none_when_both_are_done() {
    let fake = ready();
    fake.set_transcript(id(7), transcript(WORDS));
    assert_eq!(buttons(&fake), 1, "not organised: the organising block");
    fake.set_org_state(id(7), OrgState::Failed(OrgReason::Refused));
    assert_eq!(buttons(&fake), 1, "failed");
    fake.set_org_state(id(7), OrgState::Queued);
    assert_eq!(buttons(&fake), 0, "queued");
    fake.set_result(id(7), MemoResult::titled("Done"));
    assert_eq!(buttons(&fake), 0, "both steps done");
}

#[test]
fn process_again_transcribes_a_memo_that_was_never_queued() {
    let fake = ready();
    let answer = post(&fake, "/r/7/again", SAME, "");
    assert_redirect(&answer, "/r/7?msg=queued");
    assert_eq!(fake.tx_state(id(7)), MemoState::Queued);
    assert_eq!(fake.tx_state(id(6)), MemoState::NotQueued);
    let detail = get(&fake, "/r/7?msg=queued").text();
    assert!(detail.contains("The memo is queued for transcription."));
    assert!(!detail.contains("/r/7/again"));
}

#[test]
fn process_again_requeues_a_failed_memo_one_without_speech_and_one_set_aside() {
    let fake = ready();
    fake.set_tx_state(id(7), MemoState::Failed(Reason::TooLarge));
    fake.set_tx_state(id(8), MemoState::NoSpeech);
    let aside = MemoState::SetAside(Reason::Transient(Class::Net(NetKind::Timeout)));
    fake.set_tx_state(id(9), aside);
    for n in [7, 8, 9] {
        assert_redirect(
            &post(&fake, &format!("/r/{n}/again"), SAME, ""),
            &format!("/r/{n}?msg=queued"),
        );
        assert_eq!(fake.tx_state(id(n)), MemoState::Queued);
    }
}

#[test]
fn a_transcribed_memo_goes_on_with_the_organising_and_the_transcript_is_not_sent_again() {
    let fake = ready();
    fake.set_transcript(id(7), transcript(WORDS));
    assert_redirect(&post(&fake, "/r/7/again", SAME, ""), "/r/7?msg=org-queued");
    assert_eq!(fake.org_state(id(7)), OrgState::Queued);
    assert_eq!(fake.tx_state(id(7)), MemoState::Done);
}

#[test]
fn process_again_is_refused_while_off_or_without_a_key_and_queues_nothing() {
    let fake = ready();
    fake.set_transcribe_on(false);
    assert_redirect(
        &post(&fake, "/r/7/again", SAME, ""),
        "/r/7?msg=transcribe-off",
    );
    fake.set_transcribe_on(true);
    fake.set_key(None);
    assert_redirect(&post(&fake, "/r/7/again", SAME, ""), "/r/7?msg=no-key");
    assert_eq!(fake.tx_state(id(7)), MemoState::NotQueued);
    let detail = get(&fake, "/r/7?msg=no-key").text();
    assert!(detail.contains("No API key is saved."));
    assert!(detail.contains("notice toast problem"));
}

#[test]
fn a_gone_memo_goes_to_the_list() {
    let fake = ready();
    assert_redirect(&post(&fake, "/r/999/again", SAME, ""), "/?page=1&msg=gone");
    fake.set_capturing(Some(id(11)));
    assert_redirect(&post(&fake, "/r/11/again", SAME, ""), "/?page=1&msg=gone");
}

/// The page does not rely on the device to refuse a second organising of an organised memo: a
/// device that would accept it is not asked.
#[test]
fn the_page_itself_refuses_a_memo_with_both_steps_done() {
    let fake = ready();
    fake.set_transcript(id(7), transcript(WORDS));
    fake.set_result(id(7), MemoResult::titled("Done"));
    fake.set_tx_reply(Some(WebReply::Saved));
    fake.set_org_reply(Some(WebReply::Saved));
    assert_redirect(
        &post(&fake, "/r/7/again", SAME, ""),
        "/r/7?msg=already-organised",
    );
}

/// The application's other answers: a step that cannot start is "not queued" (transcribing) or
/// "not queued for organising"; a memo that is gone goes to the list.
#[test]
fn the_applications_answers_become_the_pages_messages() {
    let fake = ready();
    let cases = [
        (WebReply::Failed, "/r/7?msg=not-queued"),
        (WebReply::AlreadyGone, "/?page=1&msg=gone"),
        (WebReply::InUse, "/r/7?msg=not-queued"),
    ];
    for (reply, location) in cases {
        fake.set_tx_reply(Some(reply));
        assert_redirect(&post(&fake, "/r/7/again", SAME, ""), location);
    }
    assert_eq!(fake.tx_state(id(7)), MemoState::NotQueued);
    fake.set_tx_reply(None);
    fake.set_transcript(id(7), transcript(WORDS));
    fake.set_org_reply(Some(WebReply::Failed));
    assert_redirect(
        &post(&fake, "/r/7/again", SAME, ""),
        "/r/7?msg=org-not-queued",
    );
}

#[test]
fn process_again_refuses_another_site_and_a_wrong_method() {
    let fake = ready();
    let answer = post(&fake, "/r/7/again", CROSS, "");
    assert_eq!(answer.code, 403);
    assert_eq!(fake.tx_state(id(7)), MemoState::NotQueued);
    let answer = get(&fake, "/r/7/again");
    assert_eq!(answer.code, 405);
    assert_eq!(answer.header("allow"), Some("POST"));
    assert_eq!(fake.tx_state(id(7)), MemoState::NotQueued);
}

#[test]
fn the_old_routes_are_gone() {
    let fake = ready();
    for path in ["/r/7/transcribe", "/r/7/organise"] {
        assert_eq!(post(&fake, path, SAME, "").code, 404, "{path}");
        assert_eq!(get(&fake, path).code, 404, "{path}");
    }
    assert_eq!(fake.tx_state(id(7)), MemoState::NotQueued);
    assert_eq!(fake.org_state(id(7)), OrgState::NotOrganised);
}

// ---- transcribe all -------------------------------------------------------------------------

#[test]
fn the_list_offers_transcribe_all_with_the_count_only_when_it_can_work() {
    let fake = ready();
    let link = "<a class=\"button\" href=\"/tx/all\">Transcribe all not yet transcribed (10)</a>";
    assert!(get(&fake, "/").text().contains(link));
    fake.set_tx_state(id(10), MemoState::Queued);
    fake.set_transcript(id(9), transcript(WORDS));
    fake.set_tx_state(id(8), MemoState::NoSpeech);
    assert!(get(&fake, "/")
        .text()
        .contains("Transcribe all not yet transcribed (7)</a>"));
    fake.set_transcribe_on(false);
    assert!(!get(&fake, "/").text().contains("/tx/all"));
    fake.set_transcribe_on(true);
    fake.set_key(None);
    assert!(!get(&fake, "/").text().contains("/tx/all"));
    fake.set_key(Some(KEY));
    for n in 1..=7 {
        fake.set_tx_state(id(n), MemoState::Queued);
    }
    assert!(!get(&fake, "/").text().contains("/tx/all"));
}

#[test]
fn the_confirmation_names_the_count_and_the_cost() {
    let fake = ready();
    fake.set_tx_state(id(10), MemoState::Queued);
    let answer = get(&fake, "/tx/all");
    assert_eq!(answer.code, 200);
    let html = answer.text();
    assert!(html.contains("Transcribe 9 memos not yet transcribed?"));
    assert!(html.contains("which can charge for it."));
    assert!(html.contains("<input type=\"hidden\" name=\"confirm\" value=\"9\">"));
    assert!(html.contains("Transcribe 9 memos</button>"));
    assert!(!html.contains("changed since you looked"));
    let one = FakeBackend::new(1);
    one.set_transcribe_on(true);
    one.set_key(Some(KEY));
    assert!(get(&one, "/tx/all")
        .text()
        .contains("Transcribe 1 memo not yet transcribed?"));
}

#[test]
fn transcribe_all_queues_only_the_memos_never_queued() {
    let fake = ready();
    fake.set_tx_state(id(10), MemoState::Failed(Reason::BadAnswer));
    fake.set_tx_state(id(9), MemoState::NoSpeech);
    fake.set_transcript(id(8), transcript(WORDS));
    fake.set_tx_state(id(7), MemoState::Working);
    let answer = post(&fake, "/tx/all", SAME, "confirm=6");
    assert_redirect(&answer, "/?msg=queued-n");
    for n in 1..=6 {
        assert_eq!(fake.tx_state(id(n)), MemoState::Queued, "{n}");
    }
    assert_eq!(fake.tx_state(id(7)), MemoState::Working);
    assert_eq!(fake.tx_state(id(8)), MemoState::Done);
    assert_eq!(fake.tx_state(id(9)), MemoState::NoSpeech);
    assert_eq!(fake.tx_state(id(10)), MemoState::Failed(Reason::BadAnswer));
    assert!(get(&fake, "/?msg=queued-n")
        .text()
        .contains("The memos are queued for transcription."));
}

/// Each send costs money: a count that is not the current one queues nothing and asks again.
#[test]
fn a_stale_count_queues_nothing_and_asks_again() {
    let fake = ready();
    for stale in ["9", "11", "0"] {
        let answer = post(&fake, "/tx/all", SAME, &format!("confirm={stale}"));
        assert_eq!(answer.code, 200, "{stale}");
        let html = answer.text();
        assert!(html.contains("changed since you looked"), "{stale}");
        assert!(html.contains("Transcribe 10 memos not yet transcribed?"));
        assert!(html.contains("name=\"confirm\" value=\"10\""));
    }
    for n in 1..=10 {
        assert_eq!(fake.tx_state(id(n)), MemoState::NotQueued, "{n}");
    }
}

#[test]
fn transcribe_all_is_refused_while_off_without_a_key_or_when_nothing_is_left() {
    let fake = ready();
    fake.set_transcribe_on(false);
    assert_redirect(
        &post(&fake, "/tx/all", SAME, "confirm=10"),
        "/?msg=transcribe-off",
    );
    assert_redirect(&get(&fake, "/tx/all"), "/?msg=transcribe-off");
    fake.set_transcribe_on(true);
    fake.set_key(None);
    assert_redirect(&post(&fake, "/tx/all", SAME, "confirm=10"), "/?msg=no-key");
    fake.set_key(Some(KEY));
    for n in 1..=10 {
        fake.set_tx_state(id(n), MemoState::Queued);
    }
    assert_redirect(&post(&fake, "/tx/all", SAME, "confirm=0"), "/");
    assert_redirect(&get(&fake, "/tx/all"), "/");
}

#[test]
fn transcribe_all_takes_a_plain_count_from_this_site_only() {
    let fake = ready();
    for body in [
        "",
        "confirm=",
        "confirm=ten",
        "confirm=-1",
        "confirm=1.0",
        "confirm=99999999",
    ] {
        let answer = post(&fake, "/tx/all", SAME, body);
        assert_eq!(answer.code, 400, "{body:?}");
    }
    assert_eq!(post(&fake, "/tx/all", CROSS, "confirm=10").code, 403);
    assert_eq!(
        request(&fake, "PUT /tx/all HTTP/1.1\r\nHost: nota.local\r\n\r\n").code,
        405
    );
    for n in 1..=10 {
        assert_eq!(fake.tx_state(id(n)), MemoState::NotQueued, "{n}");
    }
}

#[test]
fn a_refused_queue_all_says_nothing_was_queued() {
    let fake = ready();
    fake.set_tx_reply(Some(WebReply::Failed));
    assert_redirect(
        &post(&fake, "/tx/all", SAME, "confirm=10"),
        "/?msg=not-queued",
    );
}

// ---- retry and the toggle ---------------------------------------------------------------------

#[test]
fn retry_clears_the_problem() {
    let fake = ready();
    fake.set_tx_problem(Some(Problem::NoCredit));
    let html = group(&fake);
    assert!(html.contains("NO CREDIT"));
    assert!(html.contains("no credit left"));
    assert!(html.contains(
        "<form method=\"post\" action=\"/tx/retry\"><button type=\"submit\">Retry</button></form>"
    ));
    assert_eq!(post(&fake, "/tx/retry", CROSS, "").code, 403);
    assert_eq!(fake.tx_problem(), Some(Problem::NoCredit));
    assert_redirect(
        &post(&fake, "/tx/retry", SAME, ""),
        "/settings/transcription?msg=retrying",
    );
    assert_eq!(fake.tx_problem(), None);
    let html = group(&fake);
    assert!(!html.contains("/tx/retry"));
    assert!(html.contains("<strong>SET</strong>"));
    assert_eq!(get(&fake, "/tx/retry").code, 405);
}

#[test]
fn the_service_problem_shows_its_reason() {
    let fake = ready();
    assert!(!group(&fake).contains("/tx/retry"));
    fake.set_tx_problem(Some(Problem::KeyRejected));
    let html = group(&fake);
    assert!(html.contains("<strong>REJECTED</strong>"));
    assert!(html.contains(strings::PROBLEM_KEY));
    assert!(html.contains("/tx/retry"));
}

#[test]
fn the_toggle_follows_the_device_row() {
    let fake = FakeBackend::new(3);
    let off = "<form class=\"row srow\" method=\"post\" action=\"/settings/transcribe\"><input type=\"hidden\" name=\"on\" value=\"1\"><span class=\"k lbl\">TRANSCRIBE</span><button type=\"submit\" class=\"v lbl\" aria-label=\"Next value of TRANSCRIBE\"><span>OFF</span>";
    assert!(group(&fake).contains(off), "{}", group(&fake));
    assert_redirect(
        &post(&fake, "/settings/transcribe", SAME, "on=1"),
        "/settings/transcription?msg=setting-saved",
    );
    assert!(fake.transcribe_on());
    let html = group(&fake);
    assert!(html.contains("name=\"on\" value=\"0\""));
    assert!(html.contains("<span>ON</span>"));
    assert_redirect(
        &post(&fake, "/settings/transcribe", SAME, "on=0"),
        "/settings/transcription?msg=setting-saved",
    );
    assert!(!fake.transcribe_on());
    for body in ["", "on=", "on=2", "on=true", "off=1"] {
        assert_redirect(
            &post(&fake, "/settings/transcribe", SAME, body),
            "/settings/transcription?msg=not-saved",
        );
    }
    assert!(!fake.transcribe_on());
    assert_eq!(post(&fake, "/settings/transcribe", CROSS, "on=1").code, 403);
    assert!(!fake.transcribe_on());
    assert_eq!(get(&fake, "/settings/transcribe").code, 405);
    fake.set_change_fails(true);
    assert_redirect(
        &post(&fake, "/settings/transcribe", SAME, "on=1"),
        "/settings/transcription?msg=not-saved",
    );
}

// ---- the key ----------------------------------------------------------------------------------

#[test]
fn the_key_field_is_write_only() {
    let fake = ready();
    let html = group(&fake);
    let input = html.find("<input id=\"tx-key\"").expect("key field");
    let tag = &html[input..input + html[input..].find('>').expect("end of tag")];
    assert!(tag.contains("type=\"password\""), "{tag}");
    assert!(tag.contains("autocomplete=\"off\""), "{tag}");
    assert!(tag.contains("maxlength=\"256\""), "{tag}");
    assert!(!tag.contains("value="), "{tag}");
    assert!(html.contains("<strong>SET</strong>"));
    assert!(!html.contains(KEY));
    fake.set_key(None);
    let html = group(&fake);
    assert!(html.contains("<strong>NOT SET</strong>"));
    assert!(!html.contains("Remove key"));
    assert!(!html.contains("/settings/key/check"));
}

#[test]
fn saving_a_key_stores_it_clears_the_problem_and_never_repeats_it() {
    let fake = FakeBackend::new(3);
    fake.set_tx_problem(Some(Problem::KeyRejected));
    let body = format!("key={KEY}");
    assert_eq!(post(&fake, "/settings/key", CROSS, &body).code, 403);
    assert_eq!(fake.key(), None);
    let answer = post(&fake, "/settings/key", SAME, &body);
    assert_redirect(&answer, "/settings/transcription?msg=key-saved");
    assert!(!answer.head.contains("SECRETKEY"));
    assert_eq!(fake.key().as_deref(), Some(KEY));
    assert_eq!(fake.tx_problem(), None);
    let page = get(&fake, "/settings/transcription?msg=key-saved").text();
    assert!(page.contains("The key was saved."));
    assert!(!page.contains("SECRETKEY"));
    // Replacing it.
    assert_redirect(
        &post(&fake, "/settings/key", SAME, "key=sk-other"),
        "/settings/transcription?msg=key-saved",
    );
    assert_eq!(fake.key().as_deref(), Some("sk-other"));
    assert_eq!(get(&fake, "/settings/key").code, 405);
}

#[test]
fn a_key_the_page_refuses_is_answered_with_the_reason_and_without_the_text() {
    let fake = ready();
    let too_long = format!("key={}", "k".repeat(257));
    let cases = [
        ("key=", "the key is empty"),
        ("", "the key is empty"),
        ("key=sk+SECRETKEY+with+spaces", "printable"),
        ("key=sk%C3%A9SECRETKEY", "printable"),
        (too_long.as_str(), "256"),
    ];
    for (body, reason) in cases {
        let answer = post(&fake, "/settings/key", SAME, body);
        assert_eq!(answer.code, 400, "{body:?}");
        let html = answer.text();
        assert!(html.contains("Not saved: "), "{body:?}: {html}");
        assert!(html.contains(reason), "{body:?}");
        assert!(!html.contains("SECRETKEY"), "{body:?}");
        assert!(!html.contains(&"k".repeat(20)), "{body:?}");
        assert!(html.contains("id=\"tx-key\""));
    }
    assert_eq!(fake.key().as_deref(), Some(KEY));
}

#[test]
fn a_key_the_application_refuses_is_a_message_not_a_save() {
    let fake = ready();
    fake.set_change_fails(true);
    assert_redirect(
        &post(&fake, "/settings/key", SAME, "key=sk-new"),
        "/settings/transcription?msg=not-saved",
    );
    assert_eq!(fake.key().as_deref(), Some(KEY));
}

#[test]
fn removing_the_key_asks_first() {
    let fake = ready();
    let html = group(&fake);
    assert!(html.contains("<a class=\"button danger\" href=\"/settings/key/remove?confirm=1\" data-confirm=\"Remove the saved API key?\">Remove key</a>"));
    let answer = get(&fake, "/settings/key/remove?confirm=1");
    assert_eq!(answer.code, 200);
    let page = answer.text();
    assert!(page.contains("Remove the saved API key?"));
    assert!(page.contains("<input type=\"hidden\" name=\"confirm\" value=\"1\">"));
    assert!(page.contains("Memos already queued stay queued."));
    // A GET never removes, a POST without the confirmation shows it, only confirm=1 removes.
    assert_eq!(fake.key().as_deref(), Some(KEY));
    let first = post(&fake, "/settings/key/remove", SAME, "");
    assert_eq!(first.code, 200);
    assert!(first.text().contains("Remove the saved API key?"));
    assert_eq!(fake.key().as_deref(), Some(KEY));
    assert_eq!(
        post(&fake, "/settings/key/remove", CROSS, "confirm=1").code,
        403
    );
    assert_eq!(fake.key().as_deref(), Some(KEY));
    assert_redirect(
        &post(&fake, "/settings/key/remove", SAME, "confirm=1"),
        "/settings/transcription?msg=key-removed",
    );
    assert_eq!(fake.key(), None);
    assert!(group(&fake).contains("<strong>NOT SET</strong>"));
}

#[test]
fn removing_a_key_that_is_not_saved_has_nothing_to_confirm() {
    let fake = FakeBackend::new(3);
    assert_redirect(
        &get(&fake, "/settings/key/remove"),
        "/settings/transcription",
    );
    assert_redirect(
        &post(&fake, "/settings/key/remove", SAME, "confirm=1"),
        "/settings/transcription",
    );
}

// ---- check key --------------------------------------------------------------------------------

fn check_to_the_end(fake: &FakeBackend) -> Answer {
    let started = post(fake, "/settings/key/check", SAME, "");
    assert_redirect(&started, "/settings/key/check");
    for _ in 0..JOIN_POLLS {
        let answer = get(fake, "/settings/key/check");
        assert_eq!(answer.code, 200, "{}", answer.head);
        let html = answer.text();
        assert!(html.contains("Asking the service whether it accepts the key."));
        assert!(html.contains("it takes up to 30 seconds"));
        assert!(html.contains("http-equiv=\"refresh\" content=\"2\""));
        assert!(!html.contains(KEY));
    }
    get(fake, "/settings/key/check")
}

#[test]
fn check_key_shows_progress_then_the_result() {
    let cases = [
        (KeyCheckResult::Accepted, "key-ok"),
        (KeyCheckResult::Rejected, "key-rejected"),
        (KeyCheckResult::Unreachable, "key-unreachable"),
    ];
    for (result, code) in cases {
        let fake = ready();
        fake.set_key_outcome(result);
        let done = check_to_the_end(&fake);
        assert_redirect(&done, &format!("/settings/transcription?msg={code}"));
    }
}

#[test]
fn a_refused_check_says_a_restricted_key_may_be_refused_and_updates_the_state() {
    let fake = ready();
    fake.set_key_outcome(KeyCheckResult::Rejected);
    check_to_the_end(&fake);
    let page = get(&fake, "/settings/transcription?msg=key-rejected").text();
    assert!(page.contains(
        "The service refused the key. A key restricted by permissions may be refused here although it could transcribe."
    ));
    assert!(page.contains("notice toast problem"));
    assert!(page.contains("<strong>REJECTED</strong>"));
    let ok = get(&ready(), "/settings/transcription?msg=key-ok").text();
    assert!(ok.contains("Whether the account has credit shows at the first transcription."));
    assert!(!ok.contains("notice toast problem"));
    // The note that explains what the check proves is on the group.
    assert!(group(&fake).contains(strings::CHECK_KEY_NOTE));
}

#[test]
fn check_key_needs_a_key_and_the_home_network() {
    let fake = FakeBackend::new(3);
    assert_redirect(
        &post(&fake, "/settings/key/check", SAME, ""),
        "/settings/transcription?msg=no-key",
    );
    let fake = ready();
    on_the_hotspot(&fake);
    assert_redirect(
        &post(&fake, "/settings/key/check", SAME, ""),
        "/settings/transcription?msg=key-check-offline",
    );
    assert_eq!(fake.key_check(), KeyCheck::Idle);
    let page = get(&fake, "/settings/transcription?msg=key-check-offline").text();
    assert!(page.contains("only while web mode runs on a home network"));
}

#[test]
fn check_key_cannot_be_started_from_another_site_and_idle_goes_back_to_the_settings() {
    let fake = ready();
    assert_eq!(post(&fake, "/settings/key/check", CROSS, "").code, 403);
    assert_eq!(fake.key_check(), KeyCheck::Idle);
    assert_redirect(
        &get(&fake, "/settings/key/check"),
        "/settings/transcription",
    );
}

/// A backend that cannot start the check (the trait's default) is answered like the hotspot.
#[test]
fn a_device_that_cannot_run_the_check_says_so() {
    struct NoCheck(FakeBackend);
    impl WebBackend for NoCheck {
        fn list(
            &self,
            o: usize,
            c: usize,
        ) -> Result<crate::backend::ListPage, crate::backend::BackendError> {
            self.0.list(o, c)
        }
        fn open(&self, id: RecordingId) -> Result<crate::backend::RecordingBody, OpenError> {
            self.0.open(id)
        }
        fn delete(&self, id: RecordingId) -> WebReply {
            self.0.delete(id)
        }
        fn status(&self) -> crate::backend::Status {
            self.0.status()
        }
        fn settings(&self) -> crate::backend::SettingsView {
            self.0.settings()
        }
        fn change(&self, change: SettingsChange) -> WebReply {
            self.0.change(change)
        }
        fn set_clock(&self, utc: UnixSecs) -> WebReply {
            self.0.set_clock(utc)
        }
        fn join_progress(&self) -> crate::backend::JoinProgress {
            self.0.join_progress()
        }
        fn tx_status(&self) -> TxStatus {
            self.0.tx_status()
        }
    }
    let no_check = NoCheck(ready());
    let parsed = crate::http::parse(
        b"POST /settings/key/check HTTP/1.1\r\nHost: nota.local\r\nSec-Fetch-Site: same-origin\r\nContent-Length: 0\r\n\r\n",
    )
    .expect("request");
    let (bytes, outcome) = written(respond(&parsed, &no_check));
    outcome.expect("written");
    assert_redirect(
        &split(&bytes),
        "/settings/transcription?msg=key-check-offline",
    );
}

// ---- the status -------------------------------------------------------------------------------

// ---- when recordings go online ----------------------------------------------

/// The `<li>` texts of the page's `SENDING` block, unescaped enough for the plain words used.
fn sending_items(html: &str) -> Vec<String> {
    let start = html.find("id=\"sending\"").expect("the sending block");
    let block = &html[start
        ..html[start..]
            .find("</div>")
            .map(|e| start + e)
            .expect("its end")];
    block
        .split("<li>")
        .skip(1)
        .map(|part| part.split("</li>").next().unwrap_or("").to_string())
        .collect()
}

#[test]
fn the_settings_page_says_when_recordings_go_online_and_that_nothing_stops_it() {
    let fake = FakeBackend::new(3);
    fake.set_transcribe_on(true);
    fake.set_key(Some(KEY));
    let html = get(&fake, "/settings/transcription").text();
    assert!(html.contains(SENT_FOR), "{html}");
    let items = sending_items(&html);
    assert_eq!(items[..3], MOMENTS);
    assert!(html.contains(&format!("<span class=\"lbl\">{NOW}</span>")));
    assert_eq!(items[3..], [NOTHING_STOPS]);
}

#[test]
fn the_page_lists_what_stops_sending_with_the_cards_words() {
    let fake = FakeBackend::new(3);
    let html = get(&fake, "/settings/transcription").text();
    assert!(html.contains(&format!("<span class=\"lbl\">{STOPPED_BY}</span>")));
    let items = sending_items(&html);
    assert_eq!(items[3..], ["TRANSCRIBE is off", "No API key"]);
}

/// The page prints what the device's card prints: the items are `Stop::lines` joined, for every
/// reason, in order.
#[test]
fn every_reason_reads_on_the_page_as_it_reads_on_the_card() {
    let mut stops = Stops::none();
    let all = [
        Stop::TranscribeOff,
        Stop::NoKey,
        Stop::Problem(Problem::NoCredit),
        Stop::NoNetwork,
        Stop::BatteryLow,
        Stop::Saver(20),
        Stop::Cooldown(Some(Hm {
            hour: 14,
            minute: 47,
        })),
    ];
    for stop in all {
        stops.push(stop);
    }
    let status = TxStatus {
        sending: stops,
        ..TxStatus::off()
    };
    let mut main = crate::html::Html::new();
    crate::pages::settings::transcription::sending(&mut main, &status);
    let items = sending_items(main.as_str());
    let want: Vec<String> = all.iter().map(|s| s.lines().join(" ")).collect();
    assert_eq!(items[3..], want[..]);
    assert!(items
        .iter()
        .any(|t| t == "No network found, tries again at 14:47"));
}

#[test]
fn the_status_carries_the_transcription_fields() {
    let fake = FakeBackend::new(10);
    let html = get(&fake, "/status").text();
    for text in [
        "<dt>Transcribe</dt><dd>OFF</dd>",
        "<dt>API key</dt><dd>NOT SET</dd>",
        "<dt>Memos by state</dt><dd>10 not queued · 0 queued · 0 working · 0 done · 0 no speech · 0 failed · 0 set aside</dd>",
        "<dt>Last transcription</dt><dd>Never</dd>",
        "<dt>Last failure</dt><dd>None</dd>",
        "<dt>Last trigger ignored</dt><dd>None</dd>",
    ] {
        assert!(html.contains(text), "{text}\n{html}");
    }
    fake.set_transcribe_on(true);
    fake.set_key(Some(KEY));
    fake.set_tx_problem(Some(Problem::NoCredit));
    fake.set_tx_state(id(10), MemoState::Queued);
    fake.set_tx_state(id(9), MemoState::Working);
    fake.set_transcript(id(8), transcript(WORDS));
    fake.set_tx_state(id(7), MemoState::NoSpeech);
    fake.set_tx_state(id(6), MemoState::Failed(Reason::TooLarge));
    let done = UnixSecs::new(1_792_000_000);
    let failed = UnixSecs::new(1_792_000_600);
    fake.set_tx_report(
        Some(done),
        Some(LastFailure {
            class: FailureClass::Service(Problem::NoCredit),
            at: Some(failed),
        }),
        Some(SkipReason::ServiceProblem(Problem::NoCredit)),
    );
    let tz = fake.settings().tz();
    let when = |at| fmt_recorded(Some(at), &tz).expect("date");
    let html = get(&fake, "/status").text();
    for text in [
        "<dt>Transcribe</dt><dd>ON</dd>".to_string(),
        "<dt>API key</dt><dd>NO CREDIT</dd>".to_string(),
        "<dd>5 not queued · 1 queued · 1 working · 1 done · 1 no speech · 1 failed · 0 set aside</dd>"
            .to_string(),
        format!("<dt>Last transcription</dt><dd>{}</dd>", when(done)),
        format!(
            "<dt>Last failure</dt><dd>Key or credit · {}</dd>",
            when(failed)
        ),
        "<dt>Last trigger ignored</dt><dd>the account has no credit</dd>".to_string(),
    ] {
        assert!(html.contains(&text), "{text}\n{html}");
    }
    // A failure from before the clock was set has no time.
    fake.set_tx_report(
        None,
        Some(LastFailure {
            class: FailureClass::Transient,
            at: None,
        }),
        Some(SkipReason::Hotspot),
    );
    let html = get(&fake, "/status").text();
    assert!(html.contains("<dt>Last failure</dt><dd>Network or service (tried again later)</dd>"));
    assert!(html.contains("<dd>web mode runs on the hotspot</dd>"));
    // A refused memo names its reason.
    fake.set_tx_report(
        None,
        Some(LastFailure {
            class: FailureClass::Memo(Reason::RejectedAudio),
            at: None,
        }),
        None,
    );
    assert!(get(&fake, "/status")
        .text()
        .contains("<dt>Last failure</dt><dd>Memo refused: Rejected audio</dd>"));
}

#[test]
fn every_skip_reason_has_its_own_words() {
    let reasons = [
        SkipReason::Off,
        SkipReason::NoKey,
        SkipReason::ServiceProblem(Problem::KeyRejected),
        SkipReason::ServiceProblem(Problem::NoCredit),
        SkipReason::NoNetwork,
        SkipReason::BatteryLow,
        SkipReason::BatterySaver,
        SkipReason::NothingQueued,
        SkipReason::Cooldown,
        SkipReason::Hotspot,
        SkipReason::Ending,
    ];
    let words: std::collections::BTreeSet<&str> =
        reasons.iter().map(|&r| strings::skip_word(r)).collect();
    assert_eq!(words.len(), reasons.len());
}

// ---- the key and the transcript stay where they belong ------------------------------------------

/// Every page and answer the routes have, for a device with a key and a transcript.
fn sweep(fake: &FakeBackend) -> Vec<(String, Answer)> {
    let mut answers = Vec::new();
    let mut crashes = nota_core::crash::Records::new();
    crashes.push(nota_core::crash::Record::new(
        None,
        "0.1.0",
        nota_core::crash::Reason::TaskWdt,
        None,
        &[0x4200_0010],
    ));
    fake.set_crash_blob(Some(crashes.encode()));
    fake.set_update_sample();
    fake.set_card_encrypted(false);
    let gets = [
        "/",
        "/?page=2",
        "/?msg=queued-n",
        "/r/7",
        "/r/7?msg=queued",
        "/r/7.txt",
        "/r/7/delete",
        "/r/8",
        "/r/8/delete",
        "/r/999",
        "/r/999.txt",
        "/settings",
        "/settings/device",
        "/settings/wifi",
        "/settings/transcription",
        "/settings/connections",
        "/settings/access",
        "/settings/data",
        "/settings/advanced",
        "/settings/transcription?msg=key-saved",
        "/settings/transcription?msg=key-rejected",
        "/settings/network/remove?ssid=HomeNet",
        "/settings/key/remove",
        "/settings/key/remove?confirm=1",
        "/settings/key/check",
        "/status",
        "/crashes",
        "/crashes.txt",
        "/settings/card",
        "/settings/card?msg=card-started",
        "/settings/card/on",
        "/settings/card/off",
        "/settings/update",
        "/settings/update?msg=upd-started",
        "/settings/update/install?from=release&version=0.3.0",
        "/settings/update/install?from=release&version=0.1.0",
        "/settings/update/install?from=previous",
        "/settings/update/key",
        "/settings/update/key/remove",
        "/setup/join",
        "/tx/all",
        "/projects",
        "/tasks",
        "/calendar",
        "/tags",
        "/nothing-here",
        "/assets/style.css",
        "/assets/app.js",
    ];
    for target in gets {
        answers.push((format!("GET {target}"), get(fake, target)));
    }
    let key_form = format!("key={KEY}");
    let own_text = format!("key=sk+{WORDS}+{KEY}");
    let posts: [(&str, &str); 22] = [
        ("/r/7/again", ""),
        ("/r/8/again", ""),
        ("/r/999/again", ""),
        ("/r/7/delete", "page=1"),
        ("/tx/all", "confirm=3"),
        ("/tx/all", "confirm=1"),
        ("/tx/all", "confirm=x"),
        ("/tx/retry", ""),
        ("/settings/transcribe", "on=1"),
        ("/settings/transcribe", "on=9"),
        ("/settings/key", key_form.as_str()),
        ("/settings/key", own_text.as_str()),
        ("/settings/key", "key="),
        ("/settings/key/remove", ""),
        ("/settings/key/check", ""),
        ("/settings/device", "volume=50"),
        ("/settings/zone", "zone=Europe%2FBerlin"),
        ("/settings/network", "ssid=Cafe&pass=hunter22hunter"),
        ("/clock", "utc=1"),
        ("/settings/key/remove", "confirm=1"),
        ("/settings/key", key_form.as_str()),
        ("/r/7/again", ""),
    ];
    for (target, body) in posts {
        answers.push((
            format!("POST {target} {body}"),
            post(fake, target, SAME, body),
        ));
    }
    answers.push((
        "POST cross-site".to_string(),
        post(fake, "/settings/key", CROSS, &key_form),
    ));
    answers
}

fn contains(answer: &Answer, needle: &str) -> bool {
    answer.head.contains(needle) || String::from_utf8_lossy(&answer.body).contains(needle)
}

/// The key is on no page, redirect, notice or error, in any state of the device. The transcript is
/// on the memo's own page, its download and its list row, and nowhere else.
#[test]
fn the_key_is_never_sent_and_the_transcript_only_where_it_belongs() {
    let setups: [fn(&FakeBackend); 4] = [
        |_| {},
        |fake| fake.set_tx_problem(Some(Problem::KeyRejected)),
        |fake| fake.set_tx_problem(Some(Problem::NoCredit)),
        |fake| {
            fake.set_key_outcome(KeyCheckResult::Rejected);
            on_the_hotspot(fake);
        },
    ];
    for (n, setup) in setups.into_iter().enumerate() {
        let fake = ready();
        fake.set_transcript(id(7), transcript(&format!("{WORDS} says hello")));
        fake.set_tx_state(id(8), MemoState::Failed(Reason::BadAnswer));
        setup(&fake);
        let mut seen_words = 0;
        for (what, answer) in sweep(&fake) {
            assert!(!contains(&answer, KEY), "setup {n}: the key is in {what}");
            assert!(
                !contains(&answer, "SECRETKEY"),
                "setup {n}: part of the key is in {what}"
            );
            let belongs = matches!(
                what.as_str(),
                "GET /"
                    | "GET /?page=2"
                    | "GET /?msg=queued-n"
                    | "GET /r/7"
                    | "GET /r/7?msg=queued"
                    | "GET /r/7.txt"
            );
            if contains(&answer, WORDS) {
                assert!(belongs, "setup {n}: the transcript is in {what}");
                seen_words += 1;
            }
        }
        assert!(
            seen_words >= 3,
            "setup {n}: the transcript was found {seen_words} times"
        );
    }
}

/// The control for the sweep above: it does find a marker where one is, in a page, in a redirect
/// and in a header.
#[test]
fn the_sweep_finds_a_marker_that_is_there() {
    let answer = Answer {
        code: 303,
        head: format!("HTTP/1.1 303 See Other\r\nLocation: /settings?k={KEY}\r\n\r\n"),
        body: format!("<p>{WORDS}</p>").into_bytes(),
    };
    assert!(contains(&answer, KEY));
    assert!(contains(&answer, WORDS));
    assert!(!contains(&answer, "nothing like this"));
}

#[test]
fn the_views_of_the_device_hold_no_key() {
    let fake = ready();
    let text = format!("{:?} {:?}", fake.tx_status(), fake.settings());
    assert!(!text.contains("SECRETKEY"));
}

#[test]
fn the_status_counts_the_memos_set_aside_and_the_detail_says_why() {
    use nota_core::transcribe::answer::{Class, NetKind};
    let fake = FakeBackend::new(3);
    fake.set_tx_state(
        id(1),
        MemoState::SetAside(Reason::Transient(Class::Net(NetKind::Timeout))),
    );
    fake.set_tx_state(id(2), MemoState::Failed(Reason::RejectedAudio));
    let html = get(&fake, "/status").text();
    assert!(
        html.contains(
            "1 not queued · 0 queued · 0 working · 0 done · 0 no speech · 1 failed · 1 set aside"
        ),
        "{html}"
    );
    let detail = get(&fake, "/r/1").text();
    assert!(
        detail.contains(
            "Set aside after 3 failed sessions: the service did not answer in time (net-timeout)."
        ),
        "{detail}"
    );
    assert!(!detail.contains("Failed: net-timeout"), "{detail}");
}
