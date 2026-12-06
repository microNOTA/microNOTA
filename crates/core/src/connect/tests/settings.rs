// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The `c1`/`c2` blob and the client ids.

use super::super::{
    ClientIdError, ClientIds, ConnSettings, Defect, Epoch, Field, Kind, BLOB_MAX, BLOB_VERSION,
    CLIENT_ID_MAX, LABEL_MAX, TENANT_MAX,
};
use super::{caldav, epoch};
use crate::params::{P_CONN_URL_MAX, P_CONN_USER_MAX};

/// A blob written by hand, field by field (the blob's layout).
fn blob(version: u8, kind: u8, epoch: u32, flags: u8, texts: [&[u8]; 4]) -> Vec<u8> {
    let mut out = vec![version, kind];
    out.extend_from_slice(&epoch.to_le_bytes());
    out.push(flags);
    for text in texts {
        out.extend_from_slice(&(text.len() as u16).to_le_bytes());
        out.extend_from_slice(text);
    }
    out
}

fn good(texts: [&[u8]; 4]) -> Vec<u8> {
    blob(BLOB_VERSION, 1, 0x3f9a_1c22, 1, texts)
}

const URL: &[u8] = b"https://dav.example.net/dav";

#[test]
fn every_kind_round_trips() {
    let mut microsoft = ConnSettings::new(Kind::Microsoft, epoch());
    microsoft.label = "me@outlook.example".to_owned();
    microsoft.tenant = "consumers".to_owned();
    microsoft.same_account = true;
    let mut google = ConnSettings::new(Kind::Google, Epoch::new(7).unwrap());
    google.label = "me@gmail.example".to_owned();
    google.remind = true;
    for settings in [caldav(), microsoft, google] {
        let bytes = settings.encode().unwrap();
        assert_eq!(
            ConnSettings::decode(&bytes),
            Ok(settings.clone()),
            "{settings:?}"
        );
    }
}

#[test]
fn the_layout_is_the_planned_one() {
    let bytes = caldav().encode().unwrap();
    let url = caldav().url;
    assert_eq!(&bytes[..7], &[1, 1, 0x22, 0x1c, 0x9a, 0x3f, 1]);
    assert_eq!(
        usize::from(u16::from_le_bytes([bytes[7], bytes[8]])),
        url.len()
    );
    assert_eq!(&bytes[9..9 + url.len()], url.as_bytes());
}

#[test]
fn the_largest_blob_fits_the_planned_size() {
    let mut s = ConnSettings::new(Kind::CalDav, epoch());
    s.url = format!("https://{}", "u".repeat(P_CONN_URL_MAX - 8));
    s.user = "n".repeat(P_CONN_USER_MAX);
    s.label = "l".repeat(LABEL_MAX);
    s.tenant = "t".repeat(TENANT_MAX);
    s.remind = true;
    s.same_account = true;
    let bytes = s.encode().unwrap();
    assert_eq!(
        bytes.len(),
        7 + 8 + P_CONN_URL_MAX + P_CONN_USER_MAX + LABEL_MAX + TENANT_MAX
    );
    assert!(bytes.len() <= BLOB_MAX);
    assert_eq!(ConnSettings::decode(&bytes), Ok(s));
}

#[test]
fn a_text_over_its_limit_is_named_both_ways() {
    for (field, limit) in [
        (Field::Url, P_CONN_URL_MAX),
        (Field::User, P_CONN_USER_MAX),
        (Field::Label, LABEL_MAX),
        (Field::Tenant, TENANT_MAX),
    ] {
        assert_eq!(field.limit(), limit);
        let mut s = caldav();
        let long = match field {
            Field::Url => &mut s.url,
            Field::User => &mut s.user,
            Field::Label => &mut s.label,
            Field::Tenant => &mut s.tenant,
        };
        *long = format!("https://{}", "x".repeat(limit));
        long.truncate(limit);
        assert!(s.encode().is_ok(), "{field:?} at its limit");
        let long = match field {
            Field::Url => &mut s.url,
            Field::User => &mut s.user,
            Field::Label => &mut s.label,
            Field::Tenant => &mut s.tenant,
        };
        long.push('x');
        assert_eq!(s.encode(), Err(Defect::TooLong(field)));
    }
    let long_url = vec![b'x'; P_CONN_URL_MAX + 1];
    assert_eq!(
        ConnSettings::decode(&good([&long_url, b"u", b"", b""])),
        Err(Defect::TooLong(Field::Url))
    );
    let long_user = vec![b'x'; P_CONN_USER_MAX + 1];
    assert_eq!(
        ConnSettings::decode(&good([URL, &long_user, b"", b""])),
        Err(Defect::TooLong(Field::User))
    );
}

#[test]
fn a_blob_over_the_limit_is_too_large_whatever_it_holds() {
    let mut bytes = good([URL, b"greg", b"", b""]);
    assert!(ConnSettings::decode(&bytes).is_ok());
    bytes.resize(BLOB_MAX, 0);
    assert_eq!(ConnSettings::decode(&bytes), Err(Defect::Trailing));
    bytes.push(0);
    assert_eq!(ConnSettings::decode(&bytes), Err(Defect::TooLarge));
}

#[test]
fn another_version_is_not_read() {
    let ok = good([URL, b"greg", b"", b""]);
    assert!(ConnSettings::decode(&ok).is_ok());
    for version in [0, BLOB_VERSION + 1, 2, 255] {
        let mut later = ok.clone();
        later[0] = version;
        assert_eq!(
            ConnSettings::decode(&later),
            Err(Defect::Version),
            "version {version}"
        );
    }
}

#[test]
fn a_blob_cut_anywhere_is_short_and_never_panics() {
    let full = good([URL, b"greg", b"label", b"tenant"]);
    assert!(ConnSettings::decode(&full).is_ok());
    for cut in 0..full.len() {
        let result = ConnSettings::decode(&full[..cut]);
        assert!(result.is_err(), "cut at {cut}");
    }
    assert_eq!(ConnSettings::decode(&[]), Err(Defect::Short));
    assert_eq!(
        ConnSettings::decode(&full[..full.len() - 1]),
        Err(Defect::Short)
    );
}

#[test]
fn bytes_after_the_last_text_are_refused() {
    let mut bytes = good([URL, b"greg", b"", b""]);
    bytes.push(0);
    assert_eq!(ConnSettings::decode(&bytes), Err(Defect::Trailing));
}

#[test]
fn a_kind_an_epoch_or_a_flag_this_version_does_not_know_is_refused() {
    let texts: [&[u8]; 4] = [URL, b"greg", b"", b""];
    assert_eq!(
        ConnSettings::decode(&blob(1, 0, 5, 0, texts)),
        Err(Defect::Kind)
    );
    assert_eq!(
        ConnSettings::decode(&blob(1, 4, 5, 0, texts)),
        Err(Defect::Kind)
    );
    assert_eq!(
        ConnSettings::decode(&blob(1, 1, 0, 0, texts)),
        Err(Defect::Epoch)
    );
    assert_eq!(
        ConnSettings::decode(&blob(1, 1, 5, 4, texts)),
        Err(Defect::Flags)
    );
    assert_eq!(
        ConnSettings::decode(&blob(1, 1, 5, 0x81, texts)),
        Err(Defect::Flags)
    );
    let flags = ConnSettings::decode(&blob(1, 1, 5, 3, texts)).unwrap();
    assert!(flags.remind && flags.same_account);
}

#[test]
fn text_that_is_not_utf8_is_refused() {
    assert_eq!(
        ConnSettings::decode(&good([URL, b"greg", &[0xff, 0xfe], b""])),
        Err(Defect::Text)
    );
}

#[test]
fn a_caldav_row_needs_an_https_address_and_a_user() {
    for url in [
        "http://dav.example.net",
        "dav.example.net",
        "https://",
        "https:///x",
        "ftp://x",
        "https://a b",
        "",
    ] {
        let mut s = caldav();
        s.url = url.to_owned();
        assert_eq!(s.encode(), Err(Defect::Address), "{url:?}");
        assert_eq!(
            ConnSettings::decode(&good([url.as_bytes(), b"greg", b"", b""])),
            Err(Defect::Address),
            "{url:?}"
        );
    }
    let mut no_user = caldav();
    no_user.user.clear();
    assert_eq!(no_user.encode(), Err(Defect::Address));
    // The other kinds have no address.
    assert!(ConnSettings::new(Kind::Google, epoch()).encode().is_ok());
}

#[test]
fn an_absent_blob_is_not_connected_and_a_bad_one_says_why() {
    assert_eq!(ConnSettings::read(None), Ok(None));
    assert_eq!(ConnSettings::read(Some(&[9, 9])), Err(Defect::Version));
    let ok = caldav().encode().unwrap();
    assert_eq!(ConnSettings::read(Some(&ok)), Ok(Some(caldav())));
}

#[test]
fn the_export_has_no_user_info_in_the_address() {
    let cases = [
        (
            "https://greg:pw@dav.example.net/dav",
            "https://dav.example.net/dav",
        ),
        ("https://greg@dav.example.net", "https://dav.example.net"),
        ("https://dav.example.net/a@b", "https://dav.example.net/a@b"),
        (
            "https://x:y@z@dav.example.net:8443/p?q=a@b",
            "https://dav.example.net:8443/p?q=a@b",
        ),
        ("https://dav.example.net", "https://dav.example.net"),
    ];
    for (url, shown) in cases {
        let mut s = caldav();
        s.url = url.to_owned();
        assert_eq!(s.url_for_export(), shown, "{url}");
    }
}

#[test]
fn debug_prints_the_kind_only() {
    let text = format!("{:?} {:#?}", caldav(), caldav());
    for private in ["dav.example", "greg", "remote.php"] {
        assert!(!text.contains(private), "{text}");
    }
    assert!(text.contains("caldav"));
}

#[test]
fn client_ids_are_set_per_kind() {
    let mut ids = ClientIds::default();
    assert_eq!(ids.get(Kind::Google), None);
    ids.set(Kind::Google, "123-abc.apps.googleusercontent.com")
        .unwrap();
    ids.set(Kind::Microsoft, "0f1e2d3c-aaaa-bbbb-cccc-1234567890ab")
        .unwrap();
    assert_eq!(
        ids.get(Kind::Google),
        Some("123-abc.apps.googleusercontent.com")
    );
    assert_eq!(ids.get(Kind::CalDav), None);
    assert_eq!(ClientIds::key(Kind::Google), Some("gcid"));
    assert_eq!(ClientIds::key(Kind::Microsoft), Some("mcid"));
    assert_eq!(ClientIds::key(Kind::CalDav), None);
    ids.clear(Kind::Google);
    assert_eq!(ids.get(Kind::Google), None);
    assert!(ids.get(Kind::Microsoft).is_some());
}

#[test]
fn a_client_id_is_checked_and_nothing_is_trimmed() {
    let mut ids = ClientIds::default();
    assert_eq!(ids.set(Kind::Google, ""), Err(ClientIdError::Empty));
    assert_eq!(
        ids.set(Kind::Google, " abc"),
        Err(ClientIdError::Characters)
    );
    assert_eq!(
        ids.set(Kind::Google, "a\nb"),
        Err(ClientIdError::Characters)
    );
    assert_eq!(ids.set(Kind::Google, "ïd"), Err(ClientIdError::Characters));
    assert_eq!(ids.set(Kind::CalDav, "abc"), Err(ClientIdError::NotOauth));
    assert_eq!(
        ids.set(Kind::Google, &"a".repeat(CLIENT_ID_MAX + 1)),
        Err(ClientIdError::TooLong)
    );
    assert_eq!(ids.get(Kind::Google), None);
    ids.set(Kind::Google, &"a".repeat(CLIENT_ID_MAX)).unwrap();
}

#[test]
fn a_stored_id_that_no_longer_passes_reads_as_not_set() {
    let ids = ClientIds::stored(Some("good-id"), Some("bad id"));
    assert_eq!(ids.get(Kind::Google), Some("good-id"));
    assert_eq!(ids.get(Kind::Microsoft), None);
    assert_eq!(ClientIds::stored(None, None), ClientIds::default());
}

#[test]
fn a_client_app_is_applied_as_a_whole_or_not_at_all() {
    let mut ids = ClientIds::default();
    ids.apply(Kind::Microsoft, "ms-id", "contoso.com", false)
        .unwrap();
    ids.apply(Kind::Google, "g-id", "", true).unwrap();
    assert_eq!(ids.get(Kind::Microsoft), Some("ms-id"));
    assert_eq!(ids.tenant(), "contoso.com");
    assert_eq!(ids.get(Kind::Google), Some("g-id"));
    assert!(ids.google_secret());
    let before = ids.clone();
    for (kind, id, tenant, secret, why) in [
        (
            Kind::Microsoft,
            "ms-2",
            "bad/tenant",
            false,
            ClientIdError::Tenant,
        ),
        (Kind::Microsoft, "ms-2", "", true, ClientIdError::Secret),
        (Kind::Google, "g-2", "tenant", false, ClientIdError::Tenant),
        (
            Kind::Google,
            "has space",
            "",
            false,
            ClientIdError::Characters,
        ),
        (Kind::CalDav, "x", "", false, ClientIdError::NotOauth),
        (Kind::CalDav, "", "", false, ClientIdError::NotOauth),
    ] {
        assert_eq!(ids.apply(kind, id, tenant, secret), Err(why), "{id}");
        assert_eq!(ids, before, "nothing changed");
    }
    let long = "t".repeat(TENANT_MAX + 1);
    assert_eq!(
        ids.apply(Kind::Microsoft, "ms-2", &long, false),
        Err(ClientIdError::Tenant)
    );
    assert_eq!(ids, before);
}

#[test]
fn an_empty_id_removes_the_app_with_its_tenant_and_secret_and_an_empty_secret_keeps_it() {
    let mut ids = ClientIds::default();
    ids.apply(Kind::Google, "g-id", "", true).unwrap();
    ids.apply(Kind::Google, "g-id", "", false).unwrap();
    assert!(ids.google_secret(), "no secret given: the stored one stays");
    ids.apply(Kind::Microsoft, "ms-id", "contoso.com", false)
        .unwrap();
    ids.apply(Kind::Microsoft, "", "", false).unwrap();
    assert_eq!((ids.get(Kind::Microsoft), ids.tenant()), (None, ""));
    ids.apply(Kind::Google, "", "", false).unwrap();
    assert_eq!(ids, ClientIds::default());
}

#[test]
fn the_tenant_key_is_its_own_and_a_stored_tenant_that_fails_reads_as_none() {
    assert_eq!(ClientIds::TENANT_KEY, "mten");
    let mut ids = ClientIds::default();
    assert_eq!(ids.set_tenant("a b"), Err(ClientIdError::Tenant));
    assert_eq!(ids.tenant(), "");
}
