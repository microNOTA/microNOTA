// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

use crate::connect::oauth::{authorize_url, Authorize, Scopes, Started, UrlError, FORWARDING_PAGE};
use crate::connect::Kind;
use crate::text::pct;

fn started() -> Started {
    Started {
        state: "AAAAAAAAAAAAAAAAAAAAAA.nota.local".to_owned(),
        challenge: "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM".to_owned(),
    }
}

fn url(kind: Kind, tenant: &str, scopes: Scopes) -> Result<String, UrlError> {
    authorize_url(&Authorize {
        kind,
        client_id: "client-1",
        tenant,
        scopes,
        redirect_uri: FORWARDING_PAGE,
        started: &started(),
    })
}

/// The query as decoded pairs, in order.
fn query(url: &str) -> Vec<(String, String)> {
    let (_, query) = url.split_once('?').unwrap();
    query
        .split('&')
        .map(|pair| {
            let (name, value) = pair.split_once('=').unwrap();
            (name.to_owned(), pct::decode(value, 4_096).unwrap())
        })
        .collect()
}

fn value(url: &str, name: &str) -> Option<String> {
    query(url)
        .into_iter()
        .find(|(n, _)| n == name)
        .map(|(_, v)| v)
}

#[test]
fn microsoft_calendar_goes_to_the_tenant_with_its_scopes() {
    let url = url(Kind::Microsoft, "", Scopes::Calendar).unwrap();
    assert!(url.starts_with("https://login.microsoftonline.com/common/oauth2/v2.0/authorize?"));
    assert_eq!(
        value(&url, "scope").unwrap(),
        "openid profile offline_access Calendars.ReadWrite"
    );
    assert_eq!(value(&url, "client_id").unwrap(), "client-1");
    assert_eq!(value(&url, "response_type").unwrap(), "code");
    assert_eq!(value(&url, "redirect_uri").unwrap(), FORWARDING_PAGE);
    assert_eq!(value(&url, "state").unwrap(), started().state);
    assert_eq!(value(&url, "code_challenge").unwrap(), started().challenge);
    assert_eq!(value(&url, "code_challenge_method").unwrap(), "S256");
    assert_eq!(value(&url, "response_mode").unwrap(), "query");
    assert_eq!(value(&url, "access_type"), None);
    assert_eq!(value(&url, "prompt"), None);
}

#[test]
fn microsoft_uses_the_users_tenant() {
    let url = url(Kind::Microsoft, "contoso.onmicrosoft.com", Scopes::Tasks).unwrap();
    assert!(url.starts_with(
        "https://login.microsoftonline.com/contoso.onmicrosoft.com/oauth2/v2.0/authorize?"
    ));
    assert_eq!(
        value(&url, "scope").unwrap(),
        "openid profile offline_access Tasks.ReadWrite"
    );
}

#[test]
fn microsoft_both_asks_for_both() {
    let url = url(Kind::Microsoft, "organizations", Scopes::Both).unwrap();
    assert_eq!(
        value(&url, "scope").unwrap(),
        "openid profile offline_access Calendars.ReadWrite Tasks.ReadWrite"
    );
}

#[test]
fn google_asks_offline_access_and_consent() {
    let url = url(Kind::Google, "ignored", Scopes::Calendar).unwrap();
    assert!(url.starts_with("https://accounts.google.com/o/oauth2/v2/auth?"));
    assert_eq!(
        value(&url, "scope").unwrap(),
        "openid email https://www.googleapis.com/auth/calendar.events \
         https://www.googleapis.com/auth/calendar.calendarlist.readonly"
    );
    assert_eq!(value(&url, "access_type").unwrap(), "offline");
    assert_eq!(value(&url, "prompt").unwrap(), "consent");
    assert_eq!(value(&url, "response_mode").unwrap(), "query");
}

#[test]
fn google_tasks_and_both() {
    assert_eq!(
        value(&url(Kind::Google, "", Scopes::Tasks).unwrap(), "scope").unwrap(),
        "openid email https://www.googleapis.com/auth/tasks"
    );
    let both = url(Kind::Google, "", Scopes::Both).unwrap();
    let scope = value(&both, "scope").unwrap();
    for part in [
        "openid",
        "email",
        "https://www.googleapis.com/auth/calendar.events",
        "https://www.googleapis.com/auth/calendar.calendarlist.readonly",
        "https://www.googleapis.com/auth/tasks",
    ] {
        assert!(scope.split(' ').any(|s| s == part), "{part}");
    }
    assert_eq!(scope.split(' ').count(), 5);
}

#[test]
fn no_scope_names_mail_files_or_contacts() {
    for kind in [Kind::Google, Kind::Microsoft] {
        let scope = Scopes::Both.of(kind).unwrap().to_lowercase();
        for word in ["gmail", "mail.", "files", "contacts", "drive", "user.read"] {
            assert!(!scope.contains(word), "{kind:?} {word}");
        }
    }
    assert_eq!(Scopes::Both.of(Kind::CalDav), None);
}

#[test]
fn every_value_is_percent_encoded() {
    let state = Started {
        state: "a b&c=d.nota.local".to_owned(),
        challenge: "x".to_owned(),
    };
    let url = authorize_url(&Authorize {
        kind: Kind::Google,
        client_id: "id&x=1",
        tenant: "",
        scopes: Scopes::Tasks,
        redirect_uri: "https://micronota.io/connect/?a=b",
        started: &state,
    })
    .unwrap();
    assert_eq!(query(&url).len(), 10, "{url}");
    assert_eq!(value(&url, "client_id").unwrap(), "id&x=1");
    assert_eq!(value(&url, "state").unwrap(), "a b&c=d.nota.local");
    assert_eq!(
        value(&url, "redirect_uri").unwrap(),
        "https://micronota.io/connect/?a=b"
    );
    assert!(!url.contains(' '));
}

#[test]
fn the_stand_ins_plain_http_page_is_a_redirect() {
    let state = started();
    let url = authorize_url(&Authorize {
        kind: Kind::Microsoft,
        client_id: "c",
        tenant: "",
        scopes: Scopes::Calendar,
        redirect_uri: "http://192.168.1.9:8080/connect/",
        started: &state,
    })
    .unwrap();
    assert_eq!(
        value(&url, "redirect_uri").unwrap(),
        "http://192.168.1.9:8080/connect/"
    );
}

#[test]
fn what_cannot_be_a_sign_in_is_refused() {
    let state = started();
    let with = |kind, client_id: &str, tenant: &str, redirect_uri: &str| {
        authorize_url(&Authorize {
            kind,
            client_id,
            tenant,
            scopes: Scopes::Calendar,
            redirect_uri,
            started: &state,
        })
    };
    assert_eq!(
        with(Kind::CalDav, "c", "", FORWARDING_PAGE),
        Err(UrlError::NotOauth)
    );
    for client in ["", "has space", "tab\t", "é", &"x".repeat(257)] {
        assert_eq!(
            with(Kind::Google, client, "", FORWARDING_PAGE),
            Err(UrlError::ClientId),
            "{client:?}"
        );
    }
    for tenant in [
        "a/b",
        "../x",
        "a b",
        "a?b",
        "a#b",
        "é",
        "a@b",
        &"t".repeat(65),
    ] {
        assert_eq!(
            with(Kind::Microsoft, "c", tenant, FORWARDING_PAGE),
            Err(UrlError::Tenant),
            "{tenant:?}"
        );
    }
    for redirect in [
        "",
        "javascript:alert(1)",
        "ftp://x/",
        "https://a b/",
        "https://a/#x",
        "https://a/\n",
    ] {
        assert_eq!(
            with(Kind::Google, "c", "", redirect),
            Err(UrlError::Redirect),
            "{redirect:?}"
        );
    }
}

#[test]
fn the_google_address_never_holds_a_tenant() {
    let url = url(Kind::Google, "contoso", Scopes::Calendar).unwrap();
    assert!(!url.contains("contoso"));
}
