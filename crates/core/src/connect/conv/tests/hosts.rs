// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The host rule.

use super::super::{Host, HostRefused, Hosts, HostsError, Request, Verb};
use crate::connect::tests::{caldav, epoch};
use crate::connect::{ConnSettings, Kind};

fn to(name: &str, port: u16) -> Request {
    Request::new(Verb::Get, Host::new(name, port).unwrap(), "/").unwrap()
}

fn oauth(kind: Kind) -> ConnSettings {
    ConnSettings::new(kind, epoch())
}

#[test]
fn microsoft_talks_to_its_sign_in_and_graph_only() {
    let hosts = Hosts::of(&oauth(Kind::Microsoft), None).unwrap();
    for ok in [
        "login.microsoftonline.com",
        "graph.microsoft.com",
        "GRAPH.microsoft.com",
    ] {
        assert_eq!(hosts.check(&to(ok, 443)), Ok(()), "{ok}");
    }
    for no in [
        "www.googleapis.com",
        "graph.microsoft.com.evil.example",
        "evil-graph.microsoft.com",
        "microsoft.com",
        "dav.example.net",
    ] {
        assert_eq!(hosts.check(&to(no, 443)), Err(HostRefused), "{no}");
    }
    assert_eq!(
        hosts.check(&to("graph.microsoft.com", 8443)),
        Err(HostRefused)
    );
}

#[test]
fn google_talks_to_its_token_and_api_hosts_only() {
    let hosts = Hosts::of(&oauth(Kind::Google), None).unwrap();
    for ok in [
        "oauth2.googleapis.com",
        "www.googleapis.com",
        "tasks.googleapis.com",
    ] {
        assert!(hosts.check(&to(ok, 443)).is_ok(), "{ok}");
    }
    for no in [
        "accounts.google.com",
        "graph.microsoft.com",
        "googleapis.com",
        "oauth2.googleapis.com.evil.example",
    ] {
        assert!(hosts.check(&to(no, 443)).is_err(), "{no}");
    }
}

#[test]
fn a_caldav_connection_talks_to_its_server_and_the_confirmed_host() {
    let settings = caldav();
    let own = Hosts::of(&settings, None).unwrap();
    assert!(own.check(&to("dav.example.net", 443)).is_ok());
    assert!(own.check(&to("other.example.net", 443)).is_err());
    assert!(own.check(&to("dav.example.net", 8443)).is_err());
    assert!(own.check(&to("dav.example.net.evil.example", 443)).is_err());
    assert!(own.check(&to("graph.microsoft.com", 443)).is_err());

    let confirmed = Host::new("cal.example.net", 8443).unwrap();
    let both = Hosts::of(&settings, Some(&confirmed)).unwrap();
    assert!(both.allows(&confirmed));
    assert!(both.check(&to("cal.example.net", 8443)).is_ok());
    assert!(both.check(&to("cal.example.net", 443)).is_err());
    assert!(both.check(&to("dav.example.net", 443)).is_ok());
}

#[test]
fn a_caldav_server_with_a_port_keeps_its_port() {
    let mut settings = caldav();
    settings.url = "https://user@dav.example.net:8443/remote.php/dav".to_owned();
    let hosts = Hosts::of(&settings, None).unwrap();
    assert!(hosts.check(&to("dav.example.net", 8443)).is_ok());
    assert!(hosts.check(&to("dav.example.net", 443)).is_err());
}

#[test]
fn a_caldav_row_without_a_usable_address_has_no_hosts() {
    let mut settings = caldav();
    settings.url = "http://dav.example.net/".to_owned();
    assert_eq!(Hosts::of(&settings, None).unwrap_err(), HostsError::Address);
    settings.url = "https://[::1]/".to_owned();
    assert_eq!(Hosts::of(&settings, None).unwrap_err(), HostsError::Address);
}

#[test]
fn a_delta_link_to_another_host_is_refused_whatever_its_path() {
    let hosts = Hosts::of(&oauth(Kind::Microsoft), None).unwrap();
    let hostile = Request::to_url(
        Verb::Get,
        "https://graph.microsoft.com@evil.example/v1.0/me/events/delta",
    )
    .unwrap();
    assert_eq!(hostile.host.name(), "evil.example");
    assert!(hosts.check(&hostile).is_err());
    let good = Request::to_url(
        Verb::Get,
        "https://graph.microsoft.com/v1.0/me/events/delta?$deltatoken=x",
    )
    .unwrap();
    assert!(hosts.check(&good).is_ok());
}
