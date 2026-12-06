// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! One test per row of the state table and per case of the timers and the join.

use super::*;
use crate::settings::NetworkInput;

const T0: Millis = Millis::new(10_000);
const IP: Ipv4Addr = Ipv4Addr::new(192, 168, 1, 50);
const SECRET: &str = "k7mq2xpa9d";

fn at(ms: u64) -> Millis {
    T0.saturating_add(Millis::new(ms))
}

fn home() -> Network {
    match NetworkInput::parse("Home", "home password") {
        Ok(input) => input.resolve(None),
        Err(e) => panic!("{e}"),
    }
}

fn homes() -> Networks {
    let mut networks = Networks::new();
    let input = NetworkInput::parse("Home", "home password").expect("valid network");
    networks.save(input).expect("room for one");
    networks
}

fn ssid(name: &str) -> Ssid {
    match Ssid::parse(name) {
        Ok(s) => s,
        Err(e) => panic!("{e}"),
    }
}

fn ap() -> ApInfo {
    ApInfo {
        ssid: "NOTA-3F2A".into(),
        pass: Secret::new(SECRET.into()),
        addr: crate::params::K_AP_ADDR,
    }
}

fn joined() -> NetEvent {
    NetEvent::Joined {
        ip: IP,
        ssid: ssid("Home"),
    }
}

fn stop() -> Vec<WebOutput> {
    vec![WebOutput::Net(NetCmd::Stop)]
}

/// Web mode on the home network, joined at `T0`.
fn running_home() -> WebMode {
    let mut web = WebMode::new();
    web.toggle(T0, &homes(), Some(80));
    web.net(T0, joined());
    assert_eq!(web.state(), WebState::Home);
    web
}

/// Setup mode with the hotspot up, started at `T0`.
fn running_setup() -> WebMode {
    let mut web = WebMode::new();
    web.power_on_unconfigured(T0);
    web.net(T0, NetEvent::HotspotUp { ap: ap() });
    web
}

/// The hotspot fallback, started at `T0`.
fn running_fallback() -> WebMode {
    let mut web = WebMode::new();
    web.toggle(T0, &homes(), Some(80));
    web.net(T0, NetEvent::JoinFailed(JoinError::NotFound));
    web.net(T0, NetEvent::HotspotUp { ap: ap() });
    web
}

fn running_setup_joining() -> WebMode {
    let mut web = running_setup();
    web.network_saved(&home(), true);
    assert_eq!(web.state(), WebState::SetupJoining);
    web
}

fn every_running_state() -> Vec<WebMode> {
    let mut joining = WebMode::new();
    joining.toggle(T0, &homes(), Some(80));
    vec![
        joining,
        running_home(),
        running_setup(),
        running_fallback(),
        running_setup_joining(),
    ]
}

// --- §6.2, row by row -----------------------------------------------------------------------

#[test]
fn off_power_on_not_set_up_starts_setup_mode() {
    let mut web = WebMode::new();
    assert_eq!(
        web.power_on_unconfigured(T0),
        [WebOutput::Net(NetCmd::StartHotspot {
            reason: HotspotReason::Setup
        })]
    );
    assert_eq!(web.state(), WebState::Hotspot(HotspotReason::Setup));
    assert_eq!(web.icon(), Some(WebIcon::Hotspot));
    assert_eq!(
        web.net(T0, NetEvent::HotspotUp { ap: ap() }),
        [WebOutput::ShowSetup(HotspotReason::Setup)]
    );
    assert_eq!(web.ap(), Some(&ap()));
    assert!(web.power_on_unconfigured(at(1)).is_empty(), "only once");
}

#[test]
fn off_combo_on_a_set_up_device_joins_the_home_network() {
    let mut web = WebMode::new();
    assert_eq!(
        web.toggle(T0, &homes(), Some(15)),
        [
            WebOutput::Net(NetCmd::StartHome { networks: homes() }),
            WebOutput::ShowJoining(Some(ssid("Home"))),
        ]
    );
    assert_eq!(web.state(), WebState::Joining);
    assert_eq!(web.icon(), Some(WebIcon::Web));
}

#[test]
fn off_combo_on_a_device_not_set_up_starts_setup_mode() {
    let mut web = WebMode::new();
    assert_eq!(
        web.toggle(T0, &Networks::new(), Some(80)),
        [WebOutput::Net(NetCmd::StartHotspot {
            reason: HotspotReason::Setup
        })]
    );
    assert_eq!(web.state(), WebState::Hotspot(HotspotReason::Setup));
}

#[test]
fn off_combo_below_the_battery_floor_shows_the_message_and_stays_off() {
    for networks in [homes(), Networks::new()] {
        let mut web = WebMode::new();
        assert_eq!(
            web.toggle(T0, &networks, Some(14)),
            [WebOutput::Message(WebMessage::BatteryTooLow)]
        );
        assert_eq!(web.state(), WebState::Off);
        assert_eq!(web.next_deadline(), None);
    }
    let mut web = WebMode::new();
    web.toggle(T0, &homes(), None);
    assert_eq!(web.state(), WebState::Joining, "no reading does not refuse");
}

#[test]
fn off_combo_with_several_networks_hands_them_all_to_the_radio() {
    let mut networks = homes();
    for name in ["Work", "Phone"] {
        networks
            .save(NetworkInput::parse(name, "other password").expect("valid network"))
            .expect("room");
    }
    let mut web = WebMode::new();
    assert_eq!(
        web.toggle(T0, &networks, Some(80)),
        [
            WebOutput::Net(NetCmd::StartHome {
                networks: networks.clone()
            }),
            WebOutput::ShowJoining(None),
        ],
        "the scan picks the network, so the screen names none"
    );
    assert_eq!(web.state(), WebState::Joining);
}

#[test]
fn joining_then_joined_is_home_with_a_clock_sync_and_the_ready_screen() {
    let mut web = WebMode::new();
    web.toggle(T0, &homes(), Some(80));
    assert_eq!(
        web.net(at(3_000), joined()),
        [WebOutput::Net(NetCmd::SyncClock), WebOutput::ShowReady]
    );
    assert_eq!(web.state(), WebState::Home);
    assert_eq!(web.addr(), Some(IP));
    assert_eq!(web.icon(), Some(WebIcon::Web));
    assert_eq!(web.host_name(), "nota");
}

#[test]
fn joining_then_join_failed_falls_back_to_the_hotspot() {
    for error in [
        JoinError::NotFound,
        JoinError::WrongPassword,
        JoinError::Timeout,
    ] {
        let mut web = WebMode::new();
        web.toggle(T0, &homes(), Some(80));
        assert_eq!(
            web.net(at(15_000), NetEvent::JoinFailed(error)),
            [WebOutput::Net(NetCmd::StartHotspot {
                reason: HotspotReason::Fallback
            })]
        );
        assert_eq!(web.state(), WebState::Hotspot(HotspotReason::Fallback));
        assert_eq!(web.icon(), Some(WebIcon::Hotspot));
        assert_eq!(
            web.net(at(15_500), NetEvent::HotspotUp { ap: ap() }),
            [WebOutput::ShowSetup(HotspotReason::Fallback)]
        );
    }
}

#[test]
fn setup_with_a_network_saved_joins_next_to_the_hotspot() {
    let mut web = running_setup();
    assert_eq!(
        web.network_saved(&home(), true),
        [WebOutput::Net(NetCmd::JoinFromSetup { network: home() })]
    );
    assert_eq!(web.state(), WebState::SetupJoining);
    assert_eq!(web.icon(), Some(WebIcon::Hotspot));
}

#[test]
fn setup_does_not_end_on_utc_a_network_saved_without_a_zone_starts_no_join() {
    let mut web = running_setup();
    let before = web.clone();
    assert!(
        web.network_saved(&home(), false).is_empty(),
        "no setup join without a zone"
    );
    assert_eq!(web, before);
    assert_eq!(
        web.network_saved(&home(), true),
        [WebOutput::Net(NetCmd::JoinFromSetup { network: home() })]
    );
}

#[test]
fn a_network_saved_outside_setup_waits_for_the_next_join() {
    let mut joining = WebMode::new();
    joining.toggle(T0, &homes(), Some(80));
    for mut web in [WebMode::new(), joining, running_home(), running_fallback()] {
        let before = web.clone();
        assert!(web.network_saved(&home(), true).is_empty());
        assert_eq!(web, before, "a saved network leaves the state alone");
    }
}

#[test]
fn setup_joining_then_joined_is_home_and_the_hotspot_lingers() {
    let mut web = running_setup_joining();
    assert_eq!(
        web.net(at(5_000), joined()),
        [WebOutput::Net(NetCmd::SyncClock), WebOutput::ShowReady]
    );
    assert_eq!(web.state(), WebState::Home);
    assert_eq!(web.icon(), Some(WebIcon::Web));
    let linger = at(5_000).saturating_add(K_AP_LINGER);
    assert_eq!(web.next_deadline(), Some(linger));
    assert!(web
        .deadline(linger.saturating_since(Millis::new(1)))
        .is_empty());
    assert_eq!(web.deadline(linger), [WebOutput::Net(NetCmd::CloseHotspot)]);
    assert_eq!(web.state(), WebState::Home);
    assert!(web.next_deadline() > Some(linger), "linger is one-shot");
}

#[test]
fn setup_joining_then_join_failed_returns_to_setup_and_says_so() {
    let mut web = running_setup_joining();
    assert_eq!(
        web.net(at(15_000), NetEvent::JoinFailed(JoinError::WrongPassword)),
        [WebOutput::Message(WebMessage::SetupJoinFailed(
            JoinError::WrongPassword
        ))]
    );
    assert_eq!(web.state(), WebState::Hotspot(HotspotReason::Setup));
    assert_eq!(web.ap(), Some(&ap()), "the hotspot stays");
    assert_eq!(
        web.network_saved(&home(), true).len(),
        1,
        "a corrected network can be saved again"
    );
}

#[test]
fn home_lost_rejoins_within_the_join_timeout() {
    let mut web = running_home();
    assert!(web.net(at(60_000), NetEvent::Lost).is_empty());
    assert_eq!(
        web.rejoin_until,
        Some(at(60_000).saturating_add(P_JOIN_TIMEOUT))
    );
    assert!(web.net(at(70_000), NetEvent::Rejoined).is_empty());
    assert_eq!(web.rejoin_until, None);
    assert_eq!(web.state(), WebState::Home);
}

#[test]
fn home_lost_beyond_the_join_timeout_ends_web_mode_without_a_hotspot() {
    let mut web = running_home();
    web.net(at(60_000), NetEvent::Lost);
    let until = at(60_000).saturating_add(P_JOIN_TIMEOUT);
    assert_eq!(web.deadline(until), stop());
    assert_eq!(web.state(), WebState::Ending);
    assert_eq!(web.icon(), None);
    assert_eq!(web.next_deadline(), None);
}

#[test]
fn a_combination_while_running_ends_web_mode_and_shows_the_list() {
    for mut web in every_running_state() {
        let state = web.state();
        let mut expected = stop();
        expected.push(WebOutput::ShowList);
        assert_eq!(
            web.toggle(at(1_000), &homes(), Some(5)),
            expected,
            "{state:?}"
        );
        assert_eq!(web.state(), WebState::Ending);
        assert_eq!(web.icon(), None);
        assert!(web.toggle(at(1_100), &homes(), Some(80)).is_empty());
    }
}

#[test]
fn idle_with_no_visitor_ends_web_mode_without_a_message() {
    for mut web in every_running_state() {
        let idle = T0.saturating_add(P_WEB_IDLE);
        let out = web.deadline(idle);
        assert!(out.contains(&WebOutput::QueryActivity), "{out:?}");
        let quiet = Activity {
            idle_for: P_WEB_IDLE,
            transfers: 0,
        };
        assert_eq!(web.activity(idle, quiet), stop());
        assert_eq!(web.state(), WebState::Ending);
    }
}

#[test]
fn the_web_tick_ends_web_mode_below_the_battery_floor() {
    let mut web = running_home();
    let tick = T0.saturating_add(K_WEB_TICK);
    assert_eq!(web.next_deadline(), Some(tick));
    assert_eq!(web.deadline(tick), [WebOutput::MeasureBattery]);
    assert!(web.battery(Some(15)).is_empty());
    assert!(web.battery(None).is_empty());
    assert_eq!(web.next_deadline(), Some(tick.saturating_add(K_WEB_TICK)));
    let mut expected = stop();
    expected.push(WebOutput::Message(WebMessage::ClosedBatteryLow));
    assert_eq!(web.battery(Some(14)), expected);
    assert_eq!(web.state(), WebState::Ending);
}

#[test]
fn ending_then_stopped_is_off_and_the_sleep_rules_restart() {
    for mut web in every_running_state() {
        web.toggle(at(1_000), &Networks::new(), None);
        assert!(
            web.net(at(1_010), joined()).is_empty(),
            "ignored while ending"
        );
        assert!(web.battery(Some(1)).is_empty());
        assert_eq!(web.net(at(1_020), NetEvent::Stopped), [WebOutput::Ended]);
        assert_eq!(web, WebMode::new());
        assert!(!web.is_on());
    }
}

// --- rules across states --------------------------------------------------------------------

#[test]
fn a_radio_that_stops_by_itself_ends_web_mode() {
    for mut web in every_running_state() {
        assert_eq!(web.net(at(500), NetEvent::Stopped), [WebOutput::Ended]);
        assert_eq!(web.state(), WebState::Off);
    }
}

#[test]
fn the_icon_follows_the_state() {
    assert_eq!(WebMode::new().icon(), None);
    let icons: Vec<_> = every_running_state().iter().map(WebMode::icon).collect();
    assert_eq!(
        icons,
        [
            Some(WebIcon::Web),
            Some(WebIcon::Web),
            Some(WebIcon::Hotspot),
            Some(WebIcon::Hotspot),
            Some(WebIcon::Hotspot),
        ]
    );
}

#[test]
fn the_ready_screen_is_offered_once_per_session() {
    let mut web = running_setup();
    web.network_saved(&home(), true);
    web.net(at(1_000), NetEvent::JoinFailed(JoinError::Timeout));
    web.network_saved(&home(), true);
    assert!(web.net(at(2_000), joined()).contains(&WebOutput::ShowReady));
    web.net(at(3_000), NetEvent::Lost);
    web.net(at(4_000), NetEvent::Rejoined);
    web.toggle(at(5_000), &Networks::new(), None);
    web.net(at(5_010), NetEvent::Stopped);
    web.toggle(at(6_000), &homes(), Some(80));
    assert!(
        web.net(at(7_000), joined()).contains(&WebOutput::ShowReady),
        "a new session offers it again"
    );
}

#[test]
fn the_announced_name_replaces_the_default() {
    let mut web = running_home();
    web.net(at(1), NetEvent::MdnsName("nota-3f2a".into()));
    assert_eq!(web.host_name(), "nota-3f2a");
}

#[test]
fn net_events_while_off_change_nothing() {
    let mut web = WebMode::new();
    for event in [
        joined(),
        NetEvent::Lost,
        NetEvent::Stopped,
        NetEvent::ApStations(2),
    ] {
        assert!(web.net(T0, event).is_empty());
    }
    assert_eq!(web, WebMode::new());
}

// --- §6.3: visitors -------------------------------------------------------------------------

fn queried(mut web: WebMode) -> (WebMode, Millis) {
    let idle = T0.saturating_add(P_WEB_IDLE);
    web.deadline(idle);
    (web, idle)
}

#[test]
fn a_recent_request_rearms_for_the_rest_of_the_period() {
    let (mut web, now) = queried(running_home());
    let activity = Activity {
        idle_for: Millis::from_secs(70),
        transfers: 0,
    };
    assert!(web.activity(now, activity).is_empty());
    let expected = now.saturating_add(P_WEB_IDLE.saturating_since(Millis::from_secs(70)));
    assert!(web.next_deadline() <= Some(expected));
    let mut deadlines = Vec::new();
    while let Some(d) = web.next_deadline().filter(|d| *d <= expected) {
        deadlines.push(d);
        web.deadline(d);
        web.battery(Some(80));
    }
    assert_eq!(deadlines.last(), Some(&expected));
    assert_eq!(web.state(), WebState::Home);
}

#[test]
fn a_running_transfer_counts_as_a_visitor() {
    let (mut web, now) = queried(running_home());
    let activity = Activity {
        idle_for: Millis::from_secs(3_600),
        transfers: 1,
    };
    assert!(web.activity(now, activity).is_empty());
    assert_eq!(web.state(), WebState::Home);
    assert!(web
        .deadline(now.saturating_add(P_WEB_IDLE))
        .contains(&WebOutput::QueryActivity));
}

#[test]
fn a_device_joined_to_the_hotspot_counts_as_a_visitor() {
    for web in [running_setup(), running_fallback(), running_setup_joining()] {
        let (mut web, now) = queried(web);
        web.net(now, NetEvent::ApStations(1));
        let quiet = Activity {
            idle_for: Millis::from_secs(3_600),
            transfers: 0,
        };
        assert!(web.activity(now, quiet).is_empty());
        assert_ne!(web.state(), WebState::Ending);
        let later = now.saturating_add(P_WEB_IDLE);
        web.deadline(later);
        web.net(later, NetEvent::ApStations(0));
        assert_eq!(web.activity(later, quiet), stop(), "the phone left");
    }
}

#[test]
fn stations_do_not_count_on_the_home_network() {
    let (mut web, now) = queried(running_home());
    web.net(now, NetEvent::ApStations(2));
    let quiet = Activity {
        idle_for: P_WEB_IDLE,
        transfers: 0,
    };
    assert_eq!(web.activity(now, quiet), stop());
}

#[test]
fn an_answer_nobody_asked_for_is_ignored() {
    let mut web = running_home();
    let before = web.clone();
    let quiet = Activity {
        idle_for: P_WEB_IDLE,
        transfers: 0,
    };
    assert!(web.activity(at(1), quiet).is_empty());
    assert_eq!(web, before);
    let (mut web, now) = queried(running_home());
    web.toggle(now, &Networks::new(), None);
    assert!(web.activity(now, quiet).is_empty());
}

#[test]
fn the_idle_period_starts_with_web_mode_and_the_tick_repeats() {
    for web in every_running_state() {
        assert_eq!(web.next_deadline(), Some(T0.saturating_add(K_WEB_TICK)));
        assert_eq!(web.idle_at, Some(T0.saturating_add(P_WEB_IDLE)));
    }
}

// --- §6.6: deadlines ------------------------------------------------------------------------

#[test]
fn no_deadline_while_web_mode_is_off() {
    let mut web = WebMode::new();
    assert_eq!(web.next_deadline(), None);
    web.toggle(T0, &homes(), Some(5));
    assert_eq!(web.next_deadline(), None, "a refused start arms nothing");
}

#[test]
fn while_the_activity_query_is_open_only_the_tick_is_armed() {
    let (web, now) = queried(running_home());
    assert_eq!(web.idle_at, None);
    assert!(web.next_deadline() > Some(now));
}

// --- codes, names and the password ----------------------------------------------------------

#[test]
fn the_join_code_text_has_the_wifi_format_and_stays_secret() {
    let text = join_code_text(&ap());
    assert_eq!(text.expose(), "WIFI:T:WPA;S:NOTA-3F2A;P:k7mq2xpa9d;;");
    assert_eq!(format!("{text:?}"), "***");
    let odd = ApInfo {
        ssid: r#"a;b,c:d"e\f"#.into(),
        pass: Secret::new("p;w:".into()),
        addr: crate::params::K_AP_ADDR,
    };
    assert_eq!(
        join_code_text(&odd).expose(),
        r#"WIFI:T:WPA;S:a\;b\,c\:d\"e\\f;P:p\;w\:;;"#
    );
}

#[test]
fn the_page_code_text_is_the_numeric_address() {
    assert_eq!(
        page_code_text(crate::params::K_AP_ADDR),
        "http://192.168.4.1/"
    );
    assert_eq!(
        page_code_text(Ipv4Addr::new(192, 168, 100, 200)),
        "http://192.168.100.200/"
    );
}

#[test]
fn the_hotspot_and_fallback_names_use_the_last_mac_bytes() {
    let mac = [0x24, 0x6f, 0x28, 0x01, 0x3f, 0x2a];
    assert_eq!(ap_name(mac), "NOTA-3F2A");
    assert_eq!(fallback_host_name(mac), "nota-3f2a");
}

#[test]
fn the_hotspot_password_is_drawn_evenly_from_the_alphabet() {
    let mut n = 0u32;
    let pass = ap_password(|| {
        n += 1;
        n - 1
    });
    assert_eq!(pass.expose(), &K_AP_ALPHABET[..P_AP_PASS_LEN]);
    // Values at or above the largest multiple of 31 are skipped (no bias).
    let mut values = [u32::MAX, u32::MAX - 1, 0].into_iter().cycle();
    let pass = ap_password(|| values.next().unwrap_or(0));
    assert_eq!(pass.expose(), &"2".repeat(P_AP_PASS_LEN));
    let mut state = 0x1234_5678u32;
    let mut counts = [0u32; 31];
    for _ in 0..3_100 {
        let p = ap_password(|| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state
        });
        for c in p.expose().bytes() {
            let i = K_AP_ALPHABET.bytes().position(|a| a == c);
            counts[i.unwrap_or_else(|| panic!("{c} not in the alphabet"))] += 1;
        }
    }
    assert!(
        counts.iter().all(|&c| (800..1_200).contains(&c)),
        "{counts:?}"
    );
}

#[test]
fn nothing_that_carries_the_hotspot_password_prints_it() {
    let printed = [
        format!("{:?}", ap()),
        format!("{:?}", NetEvent::HotspotUp { ap: ap() }),
        format!("{:?}", running_setup()),
        format!("{:?}", NetCmd::StartHome { networks: homes() }),
        format!("{:?}", NetCmd::JoinFromSetup { network: home() }),
    ];
    for text in printed {
        assert!(!text.contains(SECRET), "{text}");
        assert!(!text.contains("home password"), "{text}");
    }
}
