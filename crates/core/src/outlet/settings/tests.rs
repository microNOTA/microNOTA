// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Tests of the outlet's settings: the URL rules and their messages, the token rule,
//! the defaults, the `outsw` word and the question a changed URL asks.

use super::*;
use crate::outlet::wire::EventKind;
use crate::settings::SettingsChange;

fn url(text: &str) -> OutletUrl {
    OutletUrl::parse(text).expect("a valid URL")
}

fn with_url(text: &str) -> OutletSettings {
    let mut settings = OutletSettings::DEFAULT;
    settings.form.url = Some(url(text));
    settings
}

#[test]
fn https_urls_pass() {
    for text in [
        "https://n8n.example.com/webhook/0b1f",
        "HTTPS://Example.com",
        "https://host:5678/a?b=c#d",
        "https://[::1]:8443/x",
        "  https://example.com/hook \n",
    ] {
        assert!(OutletUrl::parse(text).is_ok(), "{text}");
    }
    assert_eq!(
        url("  https://example.com/h \n").as_str(),
        "https://example.com/h"
    );
}

#[test]
fn other_schemes_and_no_scheme_are_refused() {
    for text in [
        "http://example.com",
        "ftp://example.com",
        "example.com/hook",
        "//example.com",
    ] {
        assert_eq!(OutletUrl::parse(text), Err(UrlError::NotHttps), "{text}");
    }
}

#[test]
fn user_info_is_refused_but_an_at_sign_in_the_path_is_not() {
    for text in [
        "https://user@example.com/hook",
        "https://user:secret@example.com/hook",
        "https://@example.com",
    ] {
        assert_eq!(OutletUrl::parse(text), Err(UrlError::UserInfo), "{text}");
    }
    assert!(OutletUrl::parse("https://example.com/a@b?x=y@z").is_ok());
}

#[test]
fn the_length_limit_is_k_out_url_max_bytes() {
    let prefix = "https://example.com/";
    let at_limit = format!("{prefix}{}", "a".repeat(K_OUT_URL_MAX - prefix.len()));
    assert!(OutletUrl::parse(&at_limit).is_ok());
    let over = format!("{at_limit}a");
    assert_eq!(
        OutletUrl::parse(&over),
        Err(UrlError::TooLong {
            bytes: K_OUT_URL_MAX + 1
        })
    );
}

#[test]
fn a_url_with_no_host_or_odd_characters_is_malformed() {
    for text in [
        "https://",
        "https:///path",
        "https://:443/x",
        "https://exa mple.com",
        "https://example.com/\u{e9}",
        "https://example.com/\tx",
    ] {
        assert_eq!(OutletUrl::parse(text), Err(UrlError::Malformed), "{text:?}");
    }
    assert_eq!(OutletUrl::parse("  "), Err(UrlError::Empty));
}

#[test]
fn each_refusal_has_its_own_message() {
    let messages = [
        UrlError::Empty,
        UrlError::NotHttps,
        UrlError::UserInfo,
        UrlError::TooLong { bytes: 600 },
        UrlError::Malformed,
    ]
    .map(|e| e.to_string());
    for (i, a) in messages.iter().enumerate() {
        assert!(!a.is_empty());
        for b in &messages[i + 1..] {
            assert_ne!(a, b);
        }
    }
    assert!(messages[1].contains("https://"));
    assert!(messages[3].contains("600") && messages[3].contains("512"));
}

#[test]
fn an_empty_field_is_no_url_only_while_off() {
    assert_eq!(OutletUrl::parse_field("", false), Ok(None));
    assert_eq!(OutletUrl::parse_field("  ", false), Ok(None));
    assert_eq!(OutletUrl::parse_field("", true), Err(UrlError::Empty));
    assert_eq!(
        OutletUrl::parse_field("http://x.example", false),
        Err(UrlError::NotHttps)
    );
    assert!(OutletUrl::parse_field("https://x.example", true)
        .unwrap()
        .is_some());
}

#[test]
fn the_url_debug_keeps_the_path_out_of_logs() {
    let shown = format!("{:?}", url("https://n8n.example.com/webhook/secret-path"));
    assert!(
        !shown.contains("secret-path") && !shown.contains("n8n"),
        "{shown}"
    );
}

#[test]
fn the_token_follows_the_key_rule() {
    assert!(validate_token("abc.DEF-123_xyz").is_ok());
    assert!(validate_token(&"a".repeat(K_OUT_TOKEN_MAX)).is_ok());
    assert_eq!(validate_token("").err(), Some(TokenError::Empty));
    assert_eq!(validate_token("a b").err(), Some(TokenError::Characters));
    assert_eq!(
        validate_token("tok\u{e9}").err(),
        Some(TokenError::Characters)
    );
    assert_eq!(
        validate_token(&"a".repeat(K_OUT_TOKEN_MAX + 1)).err(),
        Some(TokenError::TooLong {
            chars: K_OUT_TOKEN_MAX + 1
        })
    );
}

#[test]
fn a_token_is_in_no_message_and_no_debug_print() {
    let token = "sup3r-s3cret-t0ken";
    let secret = validate_token(token).unwrap();
    let change = SettingsChange::SetOutletToken(secret);
    assert!(!format!("{change:?}").contains(token));
    for e in [
        TokenError::Empty,
        TokenError::Characters,
        TokenError::TooLong { chars: 300 },
    ] {
        assert!(!e.to_string().contains(token));
    }
    let mut settings = OutletSettings::DEFAULT;
    settings.token_set = true;
    assert!(!format!("{settings:?}").contains(token));
}

#[test]
fn the_defaults_are_the_published_ones() {
    let d = OutletSettings::DEFAULT;
    assert!(!d.form.on);
    assert_eq!(d.form.url, None);
    assert!(!d.token_set);
    assert_eq!(d.form.switches, Switches::ALL);
    for kind in EventKind::ALL {
        assert!(d.form.switches.allows(kind));
    }
    assert!(d.form.transcripts);
    assert!(!d.form.audio);
    assert!(d.form.pull);
    assert!(!d.ready());
}

#[test]
fn absent_keys_read_as_the_defaults() {
    // A device that ran an earlier version holds none of the four keys.
    assert_eq!(StoredOutlet::default().read(false), OutletSettings::DEFAULT);
    assert!(StoredOutlet::default().read(true).token_set);
}

#[test]
fn the_default_form_stores_as_the_absent_word() {
    let stored = StoredOutlet::of(&OutletForm::DEFAULT);
    assert_eq!(stored.switches, Some(0x2ff));
    assert_eq!(stored.on, Some(0));
    assert_eq!(stored.url, None);
}

#[test]
fn every_form_reads_back_as_it_was_stored() {
    let kinds = EventKind::ALL;
    for bits in 0..(1u16 << 10) {
        let mut switches = Switches::NONE;
        for (i, kind) in kinds.iter().enumerate() {
            switches = switches.with(*kind, bits & (1 << i) != 0);
        }
        let form = OutletForm {
            on: bits % 2 == 0,
            url: (bits % 3 != 0).then(|| url("https://example.com/h")),
            switches,
            transcripts: bits & (1 << 7) != 0,
            audio: bits & (1 << 8) != 0,
            pull: bits & (1 << 9) != 0,
        };
        let back = StoredOutlet::of(&form).read(false);
        assert_eq!(back.form, form, "{bits:#x}");
    }
}

#[test]
fn the_bits_of_outsw_are_those_of_plan_5_3() {
    let mut form = OutletForm::DEFAULT;
    form.switches = Switches::NONE;
    form.transcripts = false;
    form.pull = false;
    assert_eq!(StoredOutlet::of(&form).switches, Some(0));
    form.audio = true;
    assert_eq!(StoredOutlet::of(&form).switches, Some(1 << 8));
    form.switches = Switches::NONE.with(EventKind::MemoRecorded, true);
    assert_eq!(StoredOutlet::of(&form).switches, Some(1 << 8 | 1));
    form.switches = Switches::NONE.with(EventKind::QuestionSettled, true);
    assert_eq!(StoredOutlet::of(&form).switches, Some(1 << 8 | 1 << 6));
}

#[test]
fn unknown_bits_and_a_damaged_url_read_as_nothing() {
    let stored = StoredOutlet {
        on: Some(1),
        url: Some("http://not-https.example".into()),
        switches: Some(0xfc00 | 0x2ff),
    };
    let read = stored.read(false);
    assert!(read.form.on);
    assert_eq!(read.form.url, None);
    assert_eq!(read.form.switches, Switches::ALL);
    assert!(read.form.transcripts && read.form.pull && !read.form.audio);
    assert!(!read.ready());
    // Any `outon` but 1 is off.
    let off = StoredOutlet {
        on: Some(7),
        ..StoredOutlet::default()
    };
    assert!(!off.read(false).form.on);
}

#[test]
fn ready_needs_the_switch_and_a_url() {
    let mut s = with_url("https://example.com/h");
    assert!(!s.ready());
    s.form.on = true;
    assert!(s.ready());
    s.form.url = None;
    assert!(!s.ready());
}

#[test]
fn a_changed_url_with_events_waiting_asks_with_the_count() {
    let settings = with_url("https://old.example.com/h");
    let mut next = settings.form.clone();
    next.url = Some(url("https://new.example.com/h"));
    assert_eq!(
        settings.confirm(&next, 12),
        Confirm::EmptyOutbox { count: 12 }
    );
    assert_eq!(settings.confirm(&next, 0), Confirm::No);
    // The URL taken away, or given for the first time, is a change as well.
    next.url = None;
    assert_eq!(
        settings.confirm(&next, 1),
        Confirm::EmptyOutbox { count: 1 }
    );
    let first = OutletSettings::DEFAULT;
    next.url = Some(url("https://new.example.com/h"));
    assert_eq!(first.confirm(&next, 3), Confirm::EmptyOutbox { count: 3 });
}

#[test]
fn off_and_on_with_the_same_url_keeps_the_outbox_without_asking() {
    let mut settings = with_url("https://example.com/h");
    settings.form.on = true;
    let mut off = settings.form.clone();
    off.on = false;
    assert_eq!(settings.confirm(&off, 40), Confirm::No);
    let off_settings = OutletSettings {
        form: off.clone(),
        token_set: false,
    };
    let mut on = off;
    on.on = true;
    assert_eq!(off_settings.confirm(&on, 40), Confirm::No);
}

#[test]
fn other_changes_with_the_same_url_do_not_ask() {
    let settings = with_url("https://example.com/h");
    let mut next = settings.form.clone();
    next.audio = true;
    next.pull = false;
    next.switches = Switches::NONE;
    assert_eq!(settings.confirm(&next, 5), Confirm::No);
}
