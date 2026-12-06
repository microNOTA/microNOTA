// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The radio and the server of the simulation: [`SimNet`] answers the `net`
//! commands of web mode after a latency, [`SimServer`] is the server's activity that the idle
//! close asks for.
//!
//! The networks "in the room" are a list, strongest first: a join scans, tries the saved
//! networks it finds in that order and the passwords match or not, so "network
//! missing" and "wrong password" are set up like on a real desk. The time sync itself stays
//! with `SimTimeSync`, which the `World` uses for `NetCmd::SyncClock`.

use std::net::Ipv4Addr;

use nota_core::params::{K_AP_ADDR, P_JOIN_TIMEOUT};
use nota_core::settings::{Invalid, Network, NetworkInput, Networks};
use nota_core::web::{ap_name, ap_password, Activity, ApInfo, JoinError, NetCmd, NetEvent};
use nota_core::Millis;

/// A home network from a name and a password, validated as the page would.
pub fn network(ssid: &str, pass: &str) -> Result<Network, Invalid> {
    NetworkInput::parse(ssid, pass).map(|input| input.resolve(None))
}

/// The network "Home", "12345678" of the scenarios.
pub fn home() -> Network {
    network("Home", "12345678").unwrap_or_else(|_| unreachable!("valid network"))
}

/// Saved networks from `(name, password)` pairs, validated as the page would.
pub fn saved(entries: &[(&str, &str)]) -> Result<Networks, Invalid> {
    let mut networks = Networks::new();
    for (ssid, pass) in entries {
        networks.save(NetworkInput::parse(ssid, pass)?)?;
    }
    Ok(networks)
}

/// The saved networks of a device that is set up in the scenarios: just [`home`].
pub fn home_network() -> Networks {
    saved(&[("Home", "12345678")]).unwrap_or_else(|_| unreachable!("valid network"))
}

/// What the radio runs after the commands so far.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Radio {
    Off,
    Station,
    Hotspot,
    /// The hotspot and a join next to it (setup join).
    Both,
}

/// The `net` thread: each command gives the events it causes, with their delay.
#[derive(Debug, Clone)]
pub struct SimNet {
    /// The networks in range, strongest first; a saved network that is not here is not found.
    pub in_range: Vec<Network>,
    /// The address the home network gives the device.
    pub ip: Ipv4Addr,
    /// The name the announcement reports after a join; `None` = no report.
    pub mdns_name: Option<String>,
    /// The join never finishes: the thread gives up after `P_JOIN_TIMEOUT`.
    pub join_hangs: bool,
    /// The hotspot does not start (the radio failed): `Stopped`.
    pub hotspot_fails: bool,
    pub join_latency: Millis,
    /// `OpenWeb` and `CloseWeb`: the server starts or stops on a joined station.
    pub web_latency: Millis,
    pub hotspot_latency: Millis,
    pub stop_latency: Millis,
    /// The station MAC, for the hotspot name.
    pub mac: [u8; 6],
    radio: Radio,
    ap: Option<ApInfo>,
    random: u32,
}

impl Default for SimNet {
    fn default() -> SimNet {
        SimNet {
            in_range: Vec::new(),
            ip: Ipv4Addr::new(192, 168, 1, 37),
            mdns_name: None,
            join_hangs: false,
            hotspot_fails: false,
            join_latency: Millis::new(3_000),
            web_latency: Millis::new(200),
            hotspot_latency: Millis::new(800),
            stop_latency: Millis::new(300),
            mac: [0x24, 0x6f, 0x28, 0x11, 0x3f, 0x2a],
            radio: Radio::Off,
            ap: None,
            random: 0x2545_f491,
        }
    }
}

impl SimNet {
    pub fn new() -> SimNet {
        SimNet::default()
    }

    pub fn radio(&self) -> Radio {
        self.radio
    }

    /// The hotspot that runs or ran last (its password, to check that it never leaks).
    pub fn ap(&self) -> Option<&ApInfo> {
        self.ap.as_ref()
    }

    /// The events `cmd` causes, each with its delay from now. `SyncClock` is the `World`'s.
    pub fn command(&mut self, cmd: &NetCmd) -> Vec<(Millis, NetEvent)> {
        match cmd {
            NetCmd::StartHome { networks } => {
                let joined = self.scan_and_join(networks);
                self.radio = if is_joined(&joined.1) {
                    Radio::Station
                } else {
                    Radio::Off
                };
                self.with_name(joined)
            }
            NetCmd::StartSync { networks } => {
                let joined = self.scan_and_join(networks);
                self.radio = if is_joined(&joined.1) {
                    Radio::Station
                } else {
                    Radio::Off
                };
                vec![joined]
            }
            NetCmd::OpenWeb => {
                if self.radio != Radio::Station {
                    return Vec::new();
                }
                let mut out = vec![(self.web_latency, NetEvent::WebUp)];
                out.extend(
                    self.mdns_name
                        .clone()
                        .map(|name| (self.web_latency, NetEvent::MdnsName(name))),
                );
                out
            }
            NetCmd::CloseWeb => vec![(self.web_latency, NetEvent::WebDown)],
            NetCmd::StartHotspot { .. } => {
                if self.hotspot_fails {
                    self.radio = Radio::Off;
                    return vec![(self.hotspot_latency, NetEvent::Stopped)];
                }
                self.radio = Radio::Hotspot;
                let ap = self.new_ap();
                self.ap = Some(ap.clone());
                vec![(self.hotspot_latency, NetEvent::HotspotUp { ap })]
            }
            NetCmd::JoinFromSetup { network } => {
                let only = [(network.ssid.as_str(), network.pass.expose())];
                let joined = match saved(&only) {
                    Ok(networks) => self.scan_and_join(&networks),
                    Err(_) => (self.join_latency, NetEvent::JoinFailed(JoinError::Failed)),
                };
                if is_joined(&joined.1) {
                    self.radio = Radio::Both;
                }
                self.with_name(joined)
            }
            NetCmd::CloseHotspot => {
                if self.radio == Radio::Both {
                    self.radio = Radio::Station;
                }
                Vec::new()
            }
            NetCmd::Stop => {
                self.radio = Radio::Off;
                vec![(self.stop_latency, NetEvent::Stopped)]
            }
            NetCmd::SyncClock => Vec::new(),
        }
    }

    /// One scan, then the saved networks that were found, strongest first, until one joins;
    /// every attempt takes `join_latency`.
    fn scan_and_join(&self, saved: &Networks) -> (Millis, NetEvent) {
        if self.join_hangs {
            return (P_JOIN_TIMEOUT, NetEvent::JoinFailed(JoinError::Timeout));
        }
        let mut error = JoinError::NotFound;
        let mut attempts = 0;
        for air in &self.in_range {
            let Some(known) = saved.get(&air.ssid) else {
                continue;
            };
            attempts += 1;
            if known.pass == air.pass {
                let event = NetEvent::Joined {
                    ip: self.ip,
                    ssid: known.ssid.clone(),
                };
                return (self.attempts(attempts), event);
            }
            error = JoinError::WrongPassword;
        }
        (self.attempts(attempts), NetEvent::JoinFailed(error))
    }

    fn attempts(&self, n: u64) -> Millis {
        Millis::new(self.join_latency.get() * n.max(1))
    }

    /// After a join the announcement reports the name in use, when one is set up.
    fn with_name(&self, joined: (Millis, NetEvent)) -> Vec<(Millis, NetEvent)> {
        let at = joined.0;
        let name = self.mdns_name.clone().filter(|_| is_joined(&joined.1));
        let mut out = vec![joined];
        out.extend(name.map(|name| (at, NetEvent::MdnsName(name))));
        out
    }

    /// A new hotspot with a new password at every start.
    fn new_ap(&mut self) -> ApInfo {
        let pass = ap_password(|| {
            // xorshift32: fixed and repeatable, but a different password at every start
            let mut x = self.random;
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            self.random = x;
            x
        });
        ApInfo {
            ssid: ap_name(self.mac),
            pass,
            addr: K_AP_ADDR,
        }
    }
}

fn is_joined(event: &NetEvent) -> bool {
    matches!(event, NetEvent::Joined { .. })
}

/// The server's activity as the firmware's atomics would hold it: the time of the last request
/// and the transfers that are open.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SimServer {
    started: Option<Millis>,
    last_request: Option<Millis>,
    /// Recordings being sent to a browser now (a long download or a playback in the page).
    pub transfers: u32,
    requests: u32,
}

impl SimServer {
    pub fn start(&mut self, now: Millis) {
        *self = SimServer {
            started: Some(now),
            ..SimServer::default()
        };
    }

    pub fn stop(&mut self) {
        *self = SimServer::default();
    }

    pub fn is_running(&self) -> bool {
        self.started.is_some()
    }

    /// A browser asked for something now.
    pub fn request(&mut self, now: Millis) {
        self.last_request = Some(now);
        self.requests += 1;
    }

    pub fn requests(&self) -> u32 {
        self.requests
    }

    /// What `Effect::QueryActivity` reads: the time since the last request (or since the start).
    pub fn activity(&self, now: Millis) -> Activity {
        let since = self.last_request.or(self.started).unwrap_or(now);
        Activity {
            idle_for: now.saturating_since(since),
            transfers: self.transfers,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::ms;

    #[test]
    fn a_join_finds_the_network_in_range_or_says_why_not() {
        let mut net = SimNet::new();
        let start = |net: &mut SimNet, saved: &Networks| {
            net.command(&NetCmd::StartHome {
                networks: saved.clone(),
            })
        };
        let known = home_network();
        assert_eq!(
            start(&mut net, &known),
            [(ms(3_000), NetEvent::JoinFailed(JoinError::NotFound))]
        );
        assert_eq!(net.radio(), Radio::Off);
        net.in_range = vec![home()];
        let wrong = saved(&[("Home", "wrongpass")]).unwrap();
        assert_eq!(
            start(&mut net, &wrong),
            [(ms(3_000), NetEvent::JoinFailed(JoinError::WrongPassword))]
        );
        net.mdns_name = Some("nota-3f2a".to_string());
        let joined = start(&mut net, &known);
        assert_eq!(net.radio(), Radio::Station);
        assert!(matches!(joined[0].1, NetEvent::Joined { ip, .. } if ip == net.ip));
        assert_eq!(joined[1].1, NetEvent::MdnsName("nota-3f2a".to_string()));
        net.join_hangs = true;
        assert_eq!(
            start(&mut net, &known),
            [(P_JOIN_TIMEOUT, NetEvent::JoinFailed(JoinError::Timeout))]
        );
    }

    #[test]
    fn a_join_takes_the_strongest_saved_network_found() {
        let mut net = SimNet::new();
        let start = |net: &mut SimNet, list: &[(&str, &str)]| {
            let networks = saved(list).unwrap();
            net.command(&NetCmd::StartHome { networks })
        };
        let joined_name = |events: &[(Millis, NetEvent)]| match &events[0].1 {
            NetEvent::Joined { ssid, .. } => ssid.to_string(),
            other => format!("{other:?}"),
        };
        let all = [("Home", "12345678"), ("Work", "workpass1"), ("Phone", "")];
        // Strongest first in the air: Cafe (not saved), Work, Home.
        net.in_range = vec![
            network("Cafe", "").unwrap(),
            network("Work", "workpass1").unwrap(),
            network("Home", "12345678").unwrap(),
        ];
        let events = start(&mut net, &all);
        assert_eq!(
            joined_name(&events),
            "Work",
            "not the first saved, the strongest"
        );
        assert_eq!(events[0].0, ms(3_000), "one attempt");
        // Work's saved password is stale: the next one in range is tried.
        let stale = [("Home", "12345678"), ("Work", "old-pass-1")];
        let events = start(&mut net, &stale);
        assert_eq!(joined_name(&events), "Home");
        assert_eq!(events[0].0, ms(6_000), "two attempts");
        // Nothing saved is in range.
        let events = start(&mut net, &[("Phone", "")]);
        assert_eq!(
            events,
            [(ms(3_000), NetEvent::JoinFailed(JoinError::NotFound))]
        );
        // Everything found has a stale password.
        let events = start(&mut net, &[("Work", "old-pass-1"), ("Home", "old-pass-2")]);
        assert_eq!(
            events,
            [(ms(6_000), NetEvent::JoinFailed(JoinError::WrongPassword))]
        );
    }

    #[test]
    fn every_hotspot_start_has_a_new_password_and_stop_turns_everything_off() {
        let mut net = SimNet::new();
        let reason = nota_core::web::HotspotReason::Setup;
        let mut passwords = Vec::new();
        for _ in 0..3 {
            let up = net.command(&NetCmd::StartHotspot { reason });
            let [(at, NetEvent::HotspotUp { ap })] = up.as_slice() else {
                panic!("{up:?}");
            };
            assert_eq!(
                (*at, ap.ssid.as_str(), ap.addr),
                (ms(800), "NOTA-3F2A", K_AP_ADDR)
            );
            passwords.push(ap.pass.expose().clone());
            assert_eq!(net.radio(), Radio::Hotspot);
        }
        passwords.dedup();
        assert_eq!(passwords.len(), 3);
        net.in_range = vec![home()];
        net.command(&NetCmd::JoinFromSetup { network: home() });
        assert_eq!(net.radio(), Radio::Both);
        net.command(&NetCmd::CloseHotspot);
        assert_eq!(net.radio(), Radio::Station);
        assert_eq!(net.command(&NetCmd::Stop), [(ms(300), NetEvent::Stopped)]);
        assert_eq!(net.radio(), Radio::Off);
        net.hotspot_fails = true;
        assert_eq!(
            net.command(&NetCmd::StartHotspot { reason }),
            [(ms(800), NetEvent::Stopped)]
        );
    }

    #[test]
    fn the_server_counts_idle_time_from_the_last_request_or_its_start() {
        let mut server = SimServer::default();
        server.start(ms(1_000));
        assert_eq!(server.activity(ms(4_000)).idle_for, ms(3_000));
        server.request(ms(5_000));
        server.transfers = 1;
        let activity = server.activity(ms(9_000));
        assert_eq!((activity.idle_for, activity.transfers), (ms(4_000), 1));
        assert_eq!(server.requests(), 1);
        server.stop();
        assert!(!server.is_running());
    }
}
