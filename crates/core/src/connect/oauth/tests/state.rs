// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

use super::counting;
use crate::connect::oauth::{back_address, BeginError, Connect, SignState, StateError};
use crate::connect::{Kind, Slot};
use crate::params::P_SIGN_WAIT;
use crate::time::Millis;

const OWN: &str = "nota-1a2b.local";
const CAL: Connect = Connect {
    slot: Slot::Cal,
    kind: Kind::Microsoft,
    both: false,
};

fn begin(
    sign: &mut SignState,
    host: Option<&str>,
    seed: u64,
    at: u64,
) -> crate::connect::oauth::Started {
    sign.begin(CAL, host, OWN, &mut counting(seed), Millis::new(at))
        .unwrap()
}

#[test]
fn the_state_is_22_characters_a_dot_and_the_address_of_the_request() {
    let mut sign = SignState::new();
    let started = begin(&mut sign, Some("nota.local"), 1, 0);
    let (random, address) = started.state.split_once('.').unwrap();
    assert_eq!(random.len(), 22);
    assert!(random
        .bytes()
        .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_'));
    assert_eq!(address, "nota.local");
    assert_eq!(started.challenge.len(), 43);
}

#[test]
fn the_accepted_addresses() {
    for host in [
        "nota.local",
        "nota-ab12.local",
        "NOTA.Local",
        "notable.local",
        "192.168.1.5",
        "10.0.0.1",
        "172.16.0.1",
        "172.31.255.255",
        "192.168.0.0",
    ] {
        assert_eq!(
            back_address(Some(host), OWN).as_deref(),
            Some(host.to_ascii_lowercase().as_str()),
            "{host}"
        );
    }
}

#[test]
fn every_other_host_is_replaced_by_the_devices_own_address() {
    let long = format!("nota{}.local", "a".repeat(60));
    for host in [
        "evil.example",
        "nota.local.evil.example",
        "nota.local:80",
        "nota.local/",
        "user@nota.local",
        "other.local",
        "-nota.local",
        "nota-.local",
        ".local",
        "nota_x.local",
        "nota.localx",
        "192.168.1.5:80",
        "172.32.0.1",
        "172.15.255.255",
        "11.0.0.1",
        "8.8.8.8",
        "127.0.0.1",
        "169.254.1.1",
        "192.169.0.1",
        "192.168.01.5",
        "192.168.1",
        "192.168.1.5.6",
        "192.168.1.256",
        "192.168.1.",
        "0192.168.1.5",
        "[::1]",
        "[fd00::1]",
        "javascript:alert(1)",
        "",
        long.as_str(),
    ] {
        assert_eq!(
            back_address(Some(host), OWN).as_deref(),
            Some(OWN),
            "{host:?}"
        );
    }
    assert_eq!(back_address(None, OWN).as_deref(), Some(OWN));
}

#[test]
fn a_name_may_be_63_characters_in_all() {
    let longest = format!("nota{}.local", "a".repeat(63 - 4 - 6));
    assert_eq!(longest.len(), 63);
    assert_eq!(
        back_address(Some(&longest), OWN).as_deref(),
        Some(longest.as_str())
    );
}

#[test]
fn a_device_with_no_usable_address_starts_no_connect() {
    let mut sign = SignState::new();
    for own in ["", "example.com", "8.8.8.8", "nota.local:80"] {
        let result = sign.begin(CAL, None, own, &mut counting(1), Millis::new(0));
        assert_eq!(result.unwrap_err(), BeginError::Address, "{own:?}");
    }
    assert!(!sign.waiting(Millis::new(0)));
}

#[test]
fn a_state_is_taken_once() {
    let mut sign = SignState::new();
    let started = begin(&mut sign, None, 1, 0);
    let accepted = sign.take(&started.state, Millis::new(1)).unwrap();
    assert_eq!(accepted.connect, CAL);
    assert_eq!(accepted.verifier.challenge(), started.challenge);
    assert_eq!(
        sign.take(&started.state, Millis::new(2)).unwrap_err(),
        StateError::Unknown
    );
    assert!(!sign.waiting(Millis::new(2)));
}

#[test]
fn another_state_is_refused_and_forgets_nothing() {
    let mut sign = SignState::new();
    let started = begin(&mut sign, None, 1, 0);
    let other = begin_other(2);
    for wrong in [
        other.as_str(),
        "",
        ".",
        started.state.split_once('.').unwrap().0,
        &format!("{}x", started.state),
        &started.state[..started.state.len() - 1],
        &started.state.replace(OWN, "evil.local"),
    ] {
        assert_eq!(
            sign.take(wrong, Millis::new(1)).unwrap_err(),
            StateError::Unknown,
            "{wrong:?}"
        );
    }
    assert!(sign.waiting(Millis::new(1)));
    assert!(sign.take(&started.state, Millis::new(2)).is_ok());
}

fn begin_other(seed: u64) -> String {
    begin(&mut SignState::new(), None, seed, 0).state
}

#[test]
fn nothing_waiting_refuses_every_state() {
    let mut sign = SignState::new();
    assert_eq!(
        sign.take("abc.nota.local", Millis::new(0)).unwrap_err(),
        StateError::Unknown
    );
}

#[test]
fn a_connect_older_than_the_wait_is_expired_and_forgotten() {
    let mut sign = SignState::new();
    let started = begin(&mut sign, None, 1, 1_000);
    let edge = Millis::new(1_000).saturating_add(P_SIGN_WAIT);
    assert!(sign.waiting(edge));
    let late = Millis::new(edge.get() + 1);
    assert!(!sign.waiting(late));
    assert_eq!(
        sign.take(&started.state, late).unwrap_err(),
        StateError::Expired
    );
    assert_eq!(
        sign.take(&started.state, Millis::new(1_001)).unwrap_err(),
        StateError::Unknown
    );
}

#[test]
fn a_connect_at_exactly_the_wait_is_still_good() {
    let mut sign = SignState::new();
    let started = begin(&mut sign, None, 1, 1_000);
    let edge = Millis::new(1_000).saturating_add(P_SIGN_WAIT);
    assert!(sign.take(&started.state, edge).is_ok());
}

#[test]
fn an_expired_connect_is_forgotten_by_any_state() {
    let mut sign = SignState::new();
    let started = begin(&mut sign, None, 1, 0);
    let late = Millis::new(P_SIGN_WAIT.get() + 1);
    assert_eq!(sign.take("wrong", late).unwrap_err(), StateError::Unknown);
    assert_eq!(
        sign.take(&started.state, Millis::new(1)).unwrap_err(),
        StateError::Unknown
    );
}

#[test]
fn expire_and_forget_end_a_connect() {
    let mut sign = SignState::new();
    begin(&mut sign, None, 1, 0);
    assert!(!sign.expire(Millis::new(1)));
    assert!(sign.expire(Millis::new(P_SIGN_WAIT.get() + 1)));
    assert!(!sign.expire(Millis::new(P_SIGN_WAIT.get() + 2)));
    let started = begin(&mut sign, None, 1, 0);
    sign.forget();
    assert!(sign.take(&started.state, Millis::new(1)).is_err());
}

#[test]
fn a_new_connect_replaces_the_old_one_with_new_values() {
    let mut sign = SignState::new();
    let mut random = counting(7);
    let first = sign
        .begin(CAL, None, OWN, &mut random, Millis::new(0))
        .unwrap();
    let second = sign
        .begin(CAL, None, OWN, &mut random, Millis::new(1))
        .unwrap();
    assert_ne!(first.state, second.state);
    assert_ne!(first.challenge, second.challenge);
    assert_eq!(
        sign.take(&first.state, Millis::new(2)).unwrap_err(),
        StateError::Unknown
    );
    assert!(sign.take(&second.state, Millis::new(2)).is_ok());
}

#[test]
fn the_scopes_follow_the_row_and_both() {
    use crate::connect::oauth::Scopes;
    let of = |slot, both| {
        Connect {
            slot,
            kind: Kind::Google,
            both,
        }
        .scopes()
    };
    assert_eq!(of(Slot::Cal, false), Scopes::Calendar);
    assert_eq!(of(Slot::Task, false), Scopes::Tasks);
    assert_eq!(of(Slot::Cal, true), Scopes::Both);
    assert_eq!(of(Slot::Task, true), Scopes::Both);
}

#[test]
fn nothing_of_a_connect_is_printed() {
    let mut sign = SignState::new();
    let started = begin(&mut sign, None, 1, 0);
    let shown = format!("{sign:?}");
    assert!(!shown.contains(&started.state));
    assert!(!shown.contains(&started.challenge));
}
