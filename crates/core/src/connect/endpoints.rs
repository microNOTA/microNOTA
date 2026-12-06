// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Where the OAuth kinds' requests go: their own hosts, unless a developer build points them at the LAN stand-in once at start
//! (`use_stand_in`): the sign-in address the browser is sent to, the token host and the API hosts (Graph; Google's Calendar,
//! Tasks, token and revoke, which the one stand-in origin serves by path). The override is a process-wide value set before the
//! first order and never changed, so no order sees two sets of hosts.

use std::sync::OnceLock;

use super::conv::Host;
use super::google;

const LOGIN: &str = "login.microsoftonline.com";
const GRAPH: &str = "graph.microsoft.com";
const AUTHORIZE: &str = "https://login.microsoftonline.com";
const GOOGLE_AUTHORIZE: &str = "https://accounts.google.com/o/oauth2/v2/auth";
/// The path of Google's sign-in page on the stand-in.
const GOOGLE_AUTHORIZE_PATH: &str = "/o/oauth2/v2/auth";
const GOOGLE_TOKEN: &str = "oauth2.googleapis.com";

/// The stand-in's addresses. One TLS origin serves every provider's token and API requests, told apart by path (Google's
/// token, revoke, Calendar and Tasks are on `login`'s host too).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StandIn {
    /// The base of the sign-in address, with scheme and port (the browser follows it, so it names a plain-`http` port the
    /// browser reaches).
    pub authorize: String,
    /// The token endpoint's host.
    pub login: Host,
    /// Graph's host.
    pub graph: Host,
}

impl StandIn {
    /// The stand-in on one LAN host: the token endpoint and Graph on its TLS port, the sign-in page on its plain-`http` port.
    /// `None` for a name that is no host name or a port of zero.
    pub fn lan(host: &str, tls_port: u16, browser_port: u16) -> Option<StandIn> {
        let login = Host::new(host, tls_port)?;
        let browser = Host::new(host, browser_port)?;
        Some(StandIn {
            authorize: format!("http://{}:{}", browser.name(), browser.port()),
            graph: login.clone(),
            login,
        })
    }

    /// The stand-in a developer build's configuration names: the LAN host and TLS port of `tx_service_url` (`https://<host>:<port>`,
    /// the origin of the transcription fake, which serves the connectors' token endpoint and Graph on the same port) and the
    /// plain-`http` port of the browser's pages. Also the address of the stand-in's copy of the forwarding page, which the
    /// sign-in returns to (`http://<host>:<browser port>/connect/`). `None` for anything else.
    pub fn from_service_url(service_url: &str, browser_port: u16) -> Option<(StandIn, String)> {
        let (host, _) = Host::split_url(service_url)?;
        let stand_in = StandIn::lan(host.name(), host.port(), browser_port)?;
        let forwarding = format!("{}/connect/", stand_in.authorize);
        Some((stand_in, forwarding))
    }
}

static STAND_IN: OnceLock<StandIn> = OnceLock::new();

/// Points Microsoft's hosts at the stand-in; `false` when a set of hosts was chosen already (the first one stays).
pub fn use_stand_in(stand_in: StandIn) -> bool {
    STAND_IN.set(stand_in).is_ok()
}

/// Whether a stand-in is in use.
pub fn stand_in_in_use() -> bool {
    STAND_IN.get().is_some()
}

/// The base of Microsoft's sign-in address (no tenant, no path).
pub fn microsoft_authorize() -> String {
    STAND_IN
        .get()
        .map_or_else(|| AUTHORIZE.to_owned(), |s| s.authorize.clone())
}

/// The token endpoint's host.
pub fn microsoft_login() -> Option<Host> {
    STAND_IN.get().map_or_else(
        || Host::new(LOGIN, Host::HTTPS_PORT),
        |s| Some(s.login.clone()),
    )
}

/// The address Google's sign-in sends the browser to (with the query still to come).
pub fn google_authorize() -> String {
    STAND_IN.get().map_or_else(
        || GOOGLE_AUTHORIZE.to_owned(),
        |s| format!("{}{GOOGLE_AUTHORIZE_PATH}", s.authorize),
    )
}

/// Google's token and revoke host.
pub fn google_token() -> Option<Host> {
    STAND_IN.get().map_or_else(
        || Host::new(GOOGLE_TOKEN, Host::HTTPS_PORT),
        |s| Some(s.login.clone()),
    )
}

/// The host of Google's Calendar API.
pub fn google_calendar() -> Option<Host> {
    STAND_IN.get().map_or_else(
        || Host::new(google::API_HOST, Host::HTTPS_PORT),
        |s| Some(s.login.clone()),
    )
}

/// The host of Google's Tasks API.
pub fn google_tasks() -> Option<Host> {
    STAND_IN.get().map_or_else(
        || Host::new(google::TASKS_HOST, Host::HTTPS_PORT),
        |s| Some(s.login.clone()),
    )
}

/// Every host a Google connection may use: the token host and both API hosts (`www.googleapis.com` stays allowed beside
/// `tasks.googleapis.com` until the real service has shown which one Tasks answers on), or the stand-in alone.
pub fn google_hosts() -> Vec<Host> {
    match STAND_IN.get() {
        Some(s) => vec![s.login.clone()],
        None => [GOOGLE_TOKEN, google::API_HOST, google::TASKS_HOST]
            .into_iter()
            .filter_map(|n| Host::new(n, Host::HTTPS_PORT))
            .fold(Vec::new(), |mut hosts, host| {
                if !hosts.contains(&host) {
                    hosts.push(host);
                }
                hosts
            }),
    }
}

/// Graph's host.
pub fn microsoft_graph() -> Option<Host> {
    STAND_IN.get().map_or_else(
        || Host::new(GRAPH, Host::HTTPS_PORT),
        |s| Some(s.graph.clone()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_stand_in_is_the_service_origin_and_the_browsers_plain_port() {
        let (stand_in, forwarding) =
            StandIn::from_service_url("https://192.168.1.5:8443/some/path", 8450)
                .expect("a stand-in");
        assert_eq!(stand_in.login, Host::new("192.168.1.5", 8443).unwrap());
        assert_eq!(stand_in.graph, stand_in.login);
        assert_eq!(stand_in.authorize, "http://192.168.1.5:8450");
        assert_eq!(forwarding, "http://192.168.1.5:8450/connect/");
    }

    #[test]
    fn an_address_that_is_not_an_https_origin_names_no_stand_in() {
        for bad in [
            "http://192.168.1.5:8443",
            "https://",
            "192.168.1.5:8443",
            "",
        ] {
            assert!(StandIn::from_service_url(bad, 8450).is_none(), "{bad}");
        }
        assert!(StandIn::from_service_url("https://192.168.1.5:8443", 0).is_none());
    }

    #[test]
    fn without_a_stand_in_the_providers_own_hosts_are_used() {
        assert!(!stand_in_in_use());
        assert_eq!(microsoft_authorize(), "https://login.microsoftonline.com");
        assert_eq!(
            microsoft_login(),
            Host::new("login.microsoftonline.com", 443)
        );
        assert_eq!(microsoft_graph(), Host::new("graph.microsoft.com", 443));
        assert_eq!(
            google_authorize(),
            "https://accounts.google.com/o/oauth2/v2/auth"
        );
        assert_eq!(google_token(), Host::new("oauth2.googleapis.com", 443));
        assert_eq!(google_calendar(), Host::new("www.googleapis.com", 443));
        assert_eq!(google_tasks(), Host::new("tasks.googleapis.com", 443));
        assert_eq!(google_hosts().len(), 3);
    }
}
