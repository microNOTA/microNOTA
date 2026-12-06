// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

use std::net::UdpSocket;
use std::time::Duration;

use proptest::prelude::*;

use super::*;
use crate::server::{std_spawn, Role};

const ADDR: Ipv4Addr = Ipv4Addr::new(192, 168, 4, 1);

fn name_bytes(name: &str) -> Vec<u8> {
    let mut out = Vec::new();
    for label in name.split('.').filter(|l| !l.is_empty()) {
        out.push(label.len() as u8);
        out.extend_from_slice(label.as_bytes());
    }
    out.push(0);
    out
}

fn query_with(id: u16, flags: u16, name: &str, kind: u16, class: u16) -> Vec<u8> {
    let mut q = Vec::new();
    q.extend_from_slice(&id.to_be_bytes());
    q.extend_from_slice(&flags.to_be_bytes());
    q.extend_from_slice(&[0, 1, 0, 0, 0, 0, 0, 0]);
    q.extend_from_slice(&name_bytes(name));
    q.extend_from_slice(&kind.to_be_bytes());
    q.extend_from_slice(&class.to_be_bytes());
    q
}

fn query(name: &str, kind: u16) -> Vec<u8> {
    query_with(0xBEEF, RD, name, kind, CLASS_IN)
}

fn reply_to(q: &[u8]) -> Vec<u8> {
    let mut out = [0u8; MAX_REPLY];
    let n = answer(q, ADDR, &mut out).expect("an answer");
    out[..n].to_vec()
}

fn word(r: &[u8], at: usize) -> u16 {
    u16::from_be_bytes([r[at], r[at + 1]])
}

fn rcode(r: &[u8]) -> u16 {
    word(r, 2) & 0xF
}

#[test]
fn an_address_question_gets_the_device_address() {
    let q = query("connectivitycheck.gstatic.com", TYPE_A);
    let r = reply_to(&q);
    assert_eq!(word(&r, 0), 0xBEEF, "the id is echoed");
    assert_eq!(word(&r, 2) & QR, QR);
    assert_eq!(word(&r, 2) & RD, RD, "recursion desired is echoed");
    assert_eq!(rcode(&r), 0);
    assert_eq!(
        (word(&r, 4), word(&r, 6), word(&r, 8), word(&r, 10)),
        (1, 1, 0, 0)
    );
    assert_eq!(&r[12..q.len()], &q[12..], "the question is echoed");
    let record = &r[q.len()..];
    assert_eq!(record.len(), 16);
    assert_eq!(word(record, 0), 0xC00C);
    assert_eq!((word(record, 2), word(record, 4)), (TYPE_A, CLASS_IN));
    assert_eq!(
        u32::from_be_bytes([record[6], record[7], record[8], record[9]]),
        TTL_SECS
    );
    assert_eq!(word(record, 10), 4);
    assert_eq!(&record[12..], &[192, 168, 4, 1]);
}

#[test]
fn the_flags_say_answer_authoritative_and_recursion_available() {
    let r = reply_to(&query("a.b", TYPE_A));
    assert_eq!(word(&r, 2), QR | AA | RA | RD);
    let r = reply_to(&query_with(1, 0, "a.b", TYPE_A, CLASS_IN));
    assert_eq!(word(&r, 2), QR | AA | RA, "no RD asked, none echoed");
}

#[test]
fn the_root_name_and_one_label_are_answered() {
    for name in ["", "nota", "a.b.c.d.e.f"] {
        let r = reply_to(&query(name, TYPE_A));
        assert_eq!(word(&r, 6), 1, "{name:?}");
        assert_eq!(&r[r.len() - 4..], &[192, 168, 4, 1], "{name:?}");
    }
}

#[test]
fn other_questions_get_an_answer_with_no_records() {
    for kind in [28u16, 65, 16, 15, 255] {
        let q = query("example.com", kind);
        let r = reply_to(&q);
        assert_eq!(rcode(&r), 0, "type {kind}: not an error");
        assert_eq!(word(&r, 6), 0, "type {kind}: no answer");
        assert_eq!(r.len(), q.len(), "type {kind}: the question only");
    }
    let q = query_with(7, RD, "version.bind", 16, 3);
    assert_eq!(word(&reply_to(&q), 6), 0, "class CH");
    let q = query_with(7, RD, "example.com", TYPE_A, 3);
    assert_eq!(word(&reply_to(&q), 6), 0, "an A question outside IN");
}

#[test]
fn an_extra_record_after_the_question_is_ignored() {
    let mut q = query("example.com", TYPE_A);
    q[11] = 1;
    q.extend_from_slice(&[0, 0, 41, 0x10, 0, 0, 0, 0x80, 0, 0, 0]);
    let r = reply_to(&q);
    assert_eq!((word(&r, 6), word(&r, 10)), (1, 0));
    assert_eq!(r.len(), query("example.com", TYPE_A).len() + 16);
}

#[test]
fn a_datagram_that_is_an_answer_or_too_short_gets_no_reply() {
    let mut out = [0u8; MAX_REPLY];
    let mut q = query("example.com", TYPE_A);
    q[2] |= 0x80;
    assert_eq!(answer(&q, ADDR, &mut out), None);
    assert_eq!(answer(&q[..11], ADDR, &mut out), None);
    assert_eq!(answer(&[], ADDR, &mut out), None);
}

#[test]
fn a_malformed_question_is_a_format_error() {
    let good = query("example.com", TYPE_A);
    let mut two = good.clone();
    two[5] = 2;
    let mut none = good.clone();
    none[5] = 0;
    let mut pointer = good.clone();
    pointer[12] = 0xC0;
    // Read as a length, 0xC0 would skip 192 bytes and find a root label.
    let mut skipped = good[..HEADER].to_vec();
    skipped.push(0xC0);
    skipped.extend_from_slice(&[0; 250]);
    let mut cut_name = good.clone();
    cut_name.truncate(20);
    let mut cut_tail = good.clone();
    cut_tail.truncate(good.len() - 1);
    let mut long = good.clone();
    long[12] = 0x80;
    for (what, q) in [
        ("two questions", two),
        ("no question", none),
        ("a pointer", pointer),
        ("a pointer with room after it", skipped),
        ("a cut name", cut_name),
        ("a cut type", cut_tail),
        ("a reserved label type", long),
    ] {
        let r = reply_to(&q);
        assert_eq!(rcode(&r), FORMERR, "{what}");
        assert_eq!(r.len(), HEADER, "{what}");
        assert_eq!(word(&r, 0), 0xBEEF, "{what}");
        assert_eq!(word(&r, 6), 0, "{what}");
    }
}

#[test]
fn another_operation_is_not_implemented() {
    let q = query_with(9, 0x2000 | RD, "example.com", TYPE_A, CLASS_IN);
    let r = reply_to(&q);
    assert_eq!(rcode(&r), NOTIMP);
    assert_eq!(r.len(), HEADER);
}

#[test]
fn the_longest_name_fits_the_reply() {
    let label = "a".repeat(63);
    let widest = [label.as_str(), &label, &label, &"a".repeat(61)].join(".");
    assert_eq!(name_bytes(&widest).len(), NAME_MAX);
    let q = query(&widest, TYPE_A);
    let mut out = [0u8; MAX_REPLY];
    assert_eq!(answer(&q, ADDR, &mut out), Some(q.len() + 16));
    assert!(q.len() + 16 <= MAX_REPLY);

    let over = [label.as_str(), &label, &label, &"a".repeat(62)].join(".");
    assert_eq!(name_bytes(&over).len(), NAME_MAX + 1);
    assert_eq!(rcode(&reply_to(&query(&over, TYPE_A))), FORMERR);
}

proptest! {
    #[test]
    fn any_datagram_is_handled(bytes in proptest::collection::vec(any::<u8>(), 0..MAX_QUERY)) {
        let mut out = [0u8; MAX_REPLY];
        if let Some(n) = answer(&bytes, ADDR, &mut out) {
            prop_assert!((HEADER..=MAX_REPLY).contains(&n));
            prop_assert_eq!(&out[..2], &bytes[..2]);
            prop_assert_eq!(word(&out, 2) & QR, QR);
        }
    }

    #[test]
    fn a_query_that_parses_is_answered_with_its_own_question(
        name in "[a-z0-9-]{1,20}(\\.[a-z0-9-]{1,20}){0,5}",
        kind in any::<u16>(),
        id in any::<u16>(),
    ) {
        let q = query_with(id, RD, &name, kind, CLASS_IN);
        let r = reply_to(&q);
        prop_assert_eq!(word(&r, 0), id);
        prop_assert_eq!(&r[HEADER..q.len()], &q[HEADER..]);
        prop_assert_eq!(word(&r, 6), u16::from(kind == TYPE_A));
        prop_assert_eq!(r.len(), q.len() + if kind == TYPE_A { 16 } else { 0 });
    }
}

fn spawn_one(job: Job) -> io::Result<JoinHandle<()>> {
    std_spawn(Role::Acceptor, job)
}

fn ask(server: SocketAddr, q: &[u8]) -> Option<Vec<u8>> {
    let client = UdpSocket::bind("127.0.0.1:0").unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(1)))
        .unwrap();
    client.send_to(q, server).unwrap();
    let mut buf = [0u8; 600];
    let (n, _) = client.recv_from(&mut buf).ok()?;
    Some(buf[..n].to_vec())
}

#[test]
fn the_server_answers_over_a_socket_and_stops() {
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let at = socket.local_addr().unwrap();
    let handle = serve(socket, ADDR, spawn_one).unwrap();

    let q = query("captive.apple.com", TYPE_A);
    let r = ask(at, &q).expect("a reply");
    assert_eq!(&r[r.len() - 4..], &[192, 168, 4, 1]);
    let r = ask(at, &query("captive.apple.com", 28)).expect("a reply");
    assert_eq!(word(&r, 6), 0);
    let mut as_reply = query("x.y", TYPE_A);
    as_reply[2] |= 0x80;
    assert!(ask(at, &as_reply).is_none(), "an answer is not answered");

    let stats = handle.stop().expect("stopped");
    assert_eq!((stats.answered, stats.ignored), (2, 1));
    // The port is free again.
    UdpSocket::bind(at).expect("the socket is closed");
}

#[test]
fn the_server_stops_when_dropped_and_when_nothing_ever_came() {
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let at = socket.local_addr().unwrap();
    drop(serve(socket, ADDR, spawn_one).unwrap());
    UdpSocket::bind(at).expect("the socket is closed");

    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let handle = serve(socket, ADDR, spawn_one).unwrap();
    assert_eq!(handle.stop().unwrap(), Stats::default());
}

#[test]
fn a_thread_that_cannot_be_made_is_an_error_and_frees_the_socket() {
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let at = socket.local_addr().unwrap();
    let refused = serve(socket, ADDR, |_| Err(io::Error::other("no thread")));
    assert!(refused.is_err());
    UdpSocket::bind(at).expect("the socket is closed");
}

#[test]
fn a_wildcard_socket_is_woken_through_the_loopback() {
    let any = SocketAddr::from((Ipv4Addr::UNSPECIFIED, 4321));
    assert_eq!(
        wake_addr(any),
        SocketAddr::from((Ipv4Addr::LOCALHOST, 4321))
    );
    let own = SocketAddr::from((ADDR, 53));
    assert_eq!(wake_addr(own), own);
}
