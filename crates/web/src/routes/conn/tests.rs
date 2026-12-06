// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

use core::net::Ipv4Addr;

use nota_core::connect::{
    ConnSettings, Epoch, First, Kind, Line, Problem, Slot, Status as ConnStatus,
};
use nota_core::outlet::settings::{OutletForm, OutletUrl};
use nota_core::settings::sending::{ConnCard, Day, Hm, Stamp};
use nota_core::settings::{Secret, SettingsChange};
use nota_core::web::{ApInfo, WebReply};

use crate::backend::{FirstSync, WebBackend};
use crate::fake::{ConnOp, FakeBackend};
use crate::pages::strings;
use crate::routes::test_http::{get, post, Answer};

pub(super) const SAME: &str = "Sec-Fetch-Site: same-origin\r\n";
pub(super) const CROSS: &str = "Sec-Fetch-Site: cross-site\r\n";
/// An account name the page must escape.
pub(super) const ACCOUNT: &str = "anna<script>@example.org";

pub(super) fn device() -> FakeBackend {
    FakeBackend::new(10)
}

pub(super) fn settings(kind: Kind, label: &str) -> ConnSettings {
    let mut s = ConnSettings::new(kind, Epoch::new(0x00ab_cdef).expect("an epoch"));
    s.label = label.to_owned();
    if kind == Kind::CalDav {
        s.url = "https://dav.example.org/".to_owned();
        s.user = "anna".to_owned();
    }
    s
}

pub(super) fn card(slot: Slot, kind: Kind, line: Line) -> ConnCard {
    ConnCard {
        slot,
        kind: Some(kind),
        status: ConnStatus {
            line,
            full: 0,
            not_synced: 0,
        },
        read: Some(Stamp {
            day: Day::Today,
            at: Hm {
                hour: 14,
                minute: 32,
            },
        }),
    }
}

pub(super) fn read(waiting: u32) -> Line {
    Line::Connected {
        last_read: Some(nota_core::time::UnixSecs::new(1_760_000_000)),
        waiting,
    }
}

/// A device with the Tasks row connected to CalDAV and its first-sync question open.
pub(super) fn with_tasks() -> FakeBackend {
    let fake = device();
    fake.set_connection(
        Slot::Task,
        card(Slot::Task, Kind::CalDav, read(2)),
        settings(Kind::CalDav, ACCOUNT),
        FirstSync::Open(None),
    );
    fake
}

pub(super) fn on_hotspot(fake: &FakeBackend) {
    fake.set_hotspot(
        ApInfo {
            ssid: "NOTA-3F2A".to_string(),
            pass: Secret::new("hotspot-pass".to_string()),
            addr: Ipv4Addr::new(192, 168, 4, 1),
        },
        false,
    );
}

pub(super) fn group_of(html: &str) -> String {
    let start = html
        .find("<section class=\"card\" id=\"conn\">")
        .expect("the connections group");
    let end = start + html[start..].find("</section>").expect("end of group");
    html[start..end].to_string()
}

pub(super) fn group(fake: &FakeBackend) -> String {
    group_of(&get(fake, "/settings/connections").text())
}

pub(super) fn assert_redirect(answer: &Answer, location: &str) {
    assert_eq!(answer.code, 303, "{}", answer.head);
    assert_eq!(answer.header("location"), Some(location));
}

pub(super) const BACK: &str = "/settings/connections";

pub(super) fn notice(code: &str) -> String {
    format!("{BACK}?msg={code}#conn")
}

// --- the group -----------------------------------------------------------------------------------------------------

#[test]
fn a_device_with_no_connection_offers_connect_on_both_rows_and_no_sync() {
    let shown = group(&device());
    assert!(shown.contains("<h2>Calendar and tasks</h2>"));
    assert!(shown.contains("<h3>Calendar</h3><p>Not connected</p>"));
    assert!(shown.contains("<h3>Tasks</h3><p>Not connected</p>"));
    for n in [1, 2] {
        assert!(shown.contains(&format!("action=\"/settings/conn/{n}/connect\"")));
    }
    for kind in Kind::ALL {
        assert_eq!(
            shown.contains(&format!("name=\"kind\" value=\"{}\"", kind.word())),
            kind.offered(),
            "{kind:?}"
        );
    }
    assert!(!shown.contains("Sync now"), "nothing to sync");
    assert!(!shown.contains("/disconnect"));
}

#[test]
fn a_connected_row_shows_its_provider_account_status_and_what_it_offers() {
    let fake = with_tasks();
    let shown = group(&fake);
    assert!(shown.contains("<h3>Calendar</h3><p>Not connected</p>"));
    assert!(shown.contains("<strong>CalDAV</strong> · anna&lt;script&gt;@example.org"));
    assert!(!shown.contains("<script>"), "the account is escaped");
    assert!(shown.contains("<p>Last read: Today 14:32</p>"));
    assert!(shown.contains("2 changes waiting"));
    assert!(shown.contains("href=\"/settings/conn/2/disconnect\""));
    assert!(shown.contains("action=\"/settings/conn/sync\""));
    assert!(shown.contains(strings::CONN_REMIND));
    assert!(shown.contains("action=\"/settings/conn/2/remind\""));
    assert!(
        !shown.contains("name=\"remind\" value=\"1\" checked"),
        "off by default"
    );
}

#[test]
fn the_reminders_switch_shows_its_state() {
    let fake = with_tasks();
    assert_eq!(fake.conn_remind(Slot::Task, true), WebReply::Saved);
    assert!(group(&fake).contains("name=\"remind\" value=\"1\" checked"));
}

#[test]
fn the_status_words_are_the_cards() {
    let fake = device();
    let mut held = card(
        Slot::Cal,
        Kind::Google,
        Line::Problem {
            cause: Problem::Gone,
            waiting: 1,
        },
    );
    held.status.full = 40;
    held.status.not_synced = 1;
    fake.set_connection(
        Slot::Cal,
        held,
        settings(Kind::Google, ""),
        FirstSync::Closed,
    );
    let shown = group(&fake);
    assert!(shown.contains("<p class=\"error\" role=\"alert\">Calendar gone</p>"));
    assert!(shown
        .contains("1 change waiting, 1 item not synced, 40 events left out, the device is full"));
    assert!(!shown.contains("Last read"), "a problem reads nothing");
    let fresh = ConnCard {
        read: None,
        status: ConnStatus {
            line: Line::Connected {
                last_read: None,
                waiting: 0,
            },
            ..held.status
        },
        ..held
    };
    fake.set_connection(
        Slot::Cal,
        fresh,
        settings(Kind::Google, ""),
        FirstSync::Closed,
    );
    assert!(group(&fake).contains("<p>Not read yet</p>"));
}

#[test]
fn a_revoked_google_sign_in_shows_as_expired_with_what_waits() {
    let fake = device();
    fake.set_connection(
        Slot::Cal,
        card(
            Slot::Cal,
            Kind::Google,
            Line::Problem {
                cause: Problem::Revoked,
                waiting: 2,
            },
        ),
        settings(Kind::Google, ""),
        FirstSync::Closed,
    );
    let shown = group(&fake);
    assert!(shown.contains("<p class=\"error\" role=\"alert\">Sign-in expired or revoked</p>"));
    assert!(shown.contains("2 changes waiting"));
}

#[test]
fn the_first_sync_question_is_asked_until_the_first_read_and_shows_the_answer() {
    let fake = with_tasks();
    let shown = group(&fake);
    assert!(shown.contains(strings::CONN_FIRST_SEND));
    assert!(shown.contains(strings::CONN_FIRST_NEW));
    assert!(shown.contains("action=\"/settings/conn/2/first\""));
    assert!(shown.contains(strings::CONN_FIRST_UNANSWERED));
    let answered = post(&fake, "/settings/conn/2/first", SAME, "first=new");
    assert_redirect(&answered, &notice("conn-saved"));
    assert!(group(&fake).contains("Chosen: Only new items."));
    fake.set_connection(
        Slot::Task,
        card(Slot::Task, Kind::CalDav, read(0)),
        settings(Kind::CalDav, ""),
        FirstSync::Closed,
    );
    assert!(!group(&fake).contains("First sync"), "no longer asked");
}

#[test]
fn the_n8n_note_is_shown_only_while_the_outlet_pull_is_on() {
    let fake = with_tasks();
    assert!(!group(&fake).contains(strings::CONN_N8N));
    let on = OutletForm {
        on: true,
        url: Some(OutletUrl::parse("https://n8n.example.com/webhook/abc").expect("a url")),
        pull: true,
        ..OutletForm::DEFAULT
    };
    fake.change(SettingsChange::Outlet(on.clone()));
    assert!(group(&fake).contains(strings::CONN_N8N));
    fake.change(SettingsChange::Outlet(OutletForm { pull: false, ..on }));
    assert!(!group(&fake).contains(strings::CONN_N8N));
}

#[test]
fn on_the_hotspot_the_group_says_why_and_offers_nothing() {
    let fake = with_tasks();
    on_hotspot(&fake);
    let shown = group(&fake);
    assert!(shown.contains(&strings::CONN_ON_HOTSPOT.replace('\'', "&#39;")));
    assert!(shown.contains("CalDAV"), "the state is still shown");
    for offered in ["<form", "/connect", "/disconnect", "Sync now", "<button"] {
        assert!(!shown.contains(offered), "{offered}");
    }
    let empty = device();
    on_hotspot(&empty);
    let shown = group(&empty);
    assert!(shown.contains(&strings::CONN_ON_HOTSPOT.replace('\'', "&#39;")));
    assert!(!shown.contains("/connect"));
}

// --- the changes ---------------------------------------------------------------------------------------------------

#[test]
fn remind_is_on_with_the_field_and_off_without() {
    let fake = with_tasks();
    let on = post(&fake, "/settings/conn/2/remind", SAME, "remind=1");
    assert_redirect(&on, &notice("conn-saved"));
    assert!(fake.connection(Slot::Task).expect("connected").remind);
    let off = post(&fake, "/settings/conn/2/remind", SAME, "");
    assert_redirect(&off, &notice("conn-saved"));
    assert!(!fake.connection(Slot::Task).expect("connected").remind);
    assert_eq!(
        fake.conn_ops(),
        [
            ConnOp::Remind(Slot::Task, true),
            ConnOp::Remind(Slot::Task, false)
        ]
    );
}

#[test]
fn the_first_answer_takes_two_values_and_nothing_else() {
    let fake = with_tasks();
    for (body, expected) in [("first=send", First::Send), ("first=new", First::New)] {
        let answer = post(&fake, "/settings/conn/2/first", SAME, body);
        assert_redirect(&answer, &notice("conn-saved"));
        assert_eq!(
            fake.conn_first_sync(Slot::Task),
            Some(FirstSync::Open(Some(expected)))
        );
    }
    for body in ["first=maybe", "", "first=", "first=SEND"] {
        let answer = post(&fake, "/settings/conn/2/first", SAME, body);
        assert_eq!(answer.code, 400, "{body}");
    }
    assert_eq!(fake.conn_ops().len(), 2, "only the good ones arrived");
}

#[test]
fn a_change_the_device_cannot_make_now_is_a_notice_and_nothing_else() {
    let fake = with_tasks();
    fake.set_conn_reply(Some(WebReply::Failed));
    for (path, body) in [
        ("/settings/conn/2/remind", "remind=1"),
        ("/settings/conn/2/first", "first=new"),
        ("/settings/conn/2/disconnect", ""),
    ] {
        let answer = post(&fake, path, SAME, body);
        assert_redirect(&answer, &notice("conn-not-now"));
    }
    assert!(fake.connection(Slot::Task).is_some(), "still connected");
    assert!(fake.conn_ops().is_empty());
    let page = get(&fake, "/settings/connections?msg=conn-not-now").text();
    assert!(page.contains(strings::NOTICE_CONN_NOT_NOW));
}

#[test]
fn a_row_that_is_not_connected_has_nothing_to_change() {
    let fake = device();
    for (path, body) in [
        ("/settings/conn/1/remind", "remind=1"),
        ("/settings/conn/1/first", "first=new"),
        ("/settings/conn/1/disconnect", ""),
    ] {
        let answer = post(&fake, path, SAME, body);
        assert_redirect(&answer, &notice("conn-not-now"));
    }
    assert!(fake.conn_ops().is_empty());
}

#[test]
fn sync_now_starts_a_read_or_says_it_cannot() {
    let fake = with_tasks();
    let answer = post(&fake, "/settings/conn/sync", SAME, "");
    assert_redirect(&answer, &notice("conn-syncing"));
    assert_eq!(fake.conn_ops(), [ConnOp::SyncNow]);
    let none = device();
    let answer = post(&none, "/settings/conn/sync", SAME, "");
    assert_redirect(&answer, &notice("conn-not-now"));
}

#[test]
fn nothing_is_changed_from_the_hotspot() {
    let fake = with_tasks();
    on_hotspot(&fake);
    for (path, body) in [
        ("/settings/conn/sync", ""),
        ("/settings/conn/2/remind", "remind=1"),
        ("/settings/conn/2/first", "first=new"),
        ("/settings/conn/2/disconnect", ""),
    ] {
        let answer = post(&fake, path, SAME, body);
        assert_redirect(&answer, &notice("conn-not-now"));
    }
    assert!(fake.conn_ops().is_empty(), "the device was not asked");
    let question = get(&fake, "/settings/conn/2/disconnect");
    assert_redirect(&question, &format!("{BACK}#conn"));
}

#[test]
fn every_post_takes_the_cross_site_rule_first() {
    let fake = with_tasks();
    for path in [
        "/settings/conn/sync",
        "/settings/conn/1/connect",
        "/settings/conn/1/caldav",
        "/settings/conn/1/choose",
        "/settings/conn/2/caldav",
        "/settings/conn/1/remind",
        "/settings/conn/2/remind",
        "/settings/conn/2/first",
        "/settings/conn/2/disconnect",
    ] {
        let answer = post(&fake, path, CROSS, "remind=1&first=new");
        assert_eq!(answer.code, 403, "{path}");
    }
    assert!(fake.conn_ops().is_empty());
    assert!(fake.connection(Slot::Task).is_some());
}

// --- Disconnect ----------------------------------------------------------------------------------------------------

#[test]
fn disconnect_asks_first_and_the_post_removes_the_connection() {
    let fake = with_tasks();
    let question = get(&fake, "/settings/conn/2/disconnect");
    assert_eq!(question.code, 200);
    let html = question.text();
    assert!(html.contains(strings::CONN_DISCONNECT_EFFECT));
    assert!(html.contains("Tasks · CalDAV · anna&lt;script&gt;@example.org"));
    assert!(html.contains("action=\"/settings/conn/2/disconnect\""));
    assert!(html.contains("href=\"/settings/connections#conn\">Cancel</a>"));
    assert!(!html.contains(strings::CONN_DISCONNECT_SHARED));
    assert!(
        fake.connection(Slot::Task).is_some(),
        "asking changes nothing"
    );

    let done = post(&fake, "/settings/conn/2/disconnect", SAME, "");
    assert_redirect(&done, &notice("conn-disconnected"));
    assert!(fake.connection(Slot::Task).is_none());
    assert_eq!(fake.conn_ops(), [ConnOp::Disconnect(Slot::Task)]);
    assert!(group(&fake).contains("<h3>Tasks</h3><p>Not connected</p>"));
}

#[test]
fn the_question_of_the_calendar_names_the_tasks_that_share_its_account() {
    let fake = device();
    fake.set_connection(
        Slot::Cal,
        card(Slot::Cal, Kind::Microsoft, read(0)),
        settings(Kind::Microsoft, "anna@example.org"),
        FirstSync::Closed,
    );
    let mut tasks = settings(Kind::Microsoft, "anna@example.org");
    tasks.same_account = true;
    fake.set_connection(
        Slot::Task,
        card(Slot::Task, Kind::Microsoft, read(0)),
        tasks,
        FirstSync::Closed,
    );
    let html = get(&fake, "/settings/conn/1/disconnect").text();
    assert!(html.contains(strings::CONN_DISCONNECT_SHARED));
    assert!(group(&fake).contains(strings::CONN_SAME_ACCOUNT));
}

#[test]
fn the_question_of_a_row_that_is_not_connected_goes_back_to_the_group() {
    let answer = get(&device(), "/settings/conn/1/disconnect");
    assert_redirect(&answer, &format!("{BACK}#conn"));
}

// --- the table -----------------------------------------------------------------------------------------------------

#[test]
fn the_group_has_its_address_and_the_methods_it_takes() {
    let fake = with_tasks();
    assert_redirect(&get(&fake, "/settings/conn"), &format!("{BACK}#conn"));
    assert_eq!(get(&fake, "/settings/conn/sync").code, 405);
    assert_eq!(get(&fake, "/settings/conn/2/remind").code, 405);
    assert_eq!(get(&fake, "/settings/conn/2/first").code, 405);
    assert_eq!(post(&fake, "/settings/conn", SAME, "").code, 405);
    for path in [
        "/settings/conn/3/remind",
        "/settings/conn/0/disconnect",
        "/settings/conn/2/nothing",
        "/settings/conn/2",
        "/settings/conn/x",
    ] {
        assert_eq!(get(&fake, path).code, 404, "{path}");
    }
}

#[test]
fn connect_leads_to_the_caldav_form_and_asks_for_a_client_id_before_a_sign_in() {
    let fake = device();
    let answer = post(&fake, "/settings/conn/1/connect", SAME, "kind=caldav");
    assert_redirect(&answer, "/settings/conn/1/caldav");
    for kind in [Kind::Microsoft, Kind::Google] {
        let answer = post(
            &fake,
            "/settings/conn/1/connect",
            SAME,
            &format!("kind={}", kind.word()),
        );
        let wanted = if kind.offered() {
            "conn-needs-client"
        } else {
            "conn-not-now"
        };
        assert_redirect(&answer, &notice(wanted));
    }
    let answer = post(&fake, "/settings/conn/1/connect", SAME, "kind=nothing");
    assert_redirect(&answer, &notice("conn-not-now"));
    assert_eq!(get(&fake, "/settings/conn/1/connect").code, 405);
    assert!(fake.conn_ops().is_empty());
}
