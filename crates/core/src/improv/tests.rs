// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Tests of `improv`: the protocol's documented vectors, resynchronisation, the session's states,
//! the secrecy of the credentials and proptests on arbitrary input.
//!
//! The byte vectors are the frames of <https://www.improv-wifi.com/serial/> (the Wi-Fi example
//! `MyWirelessAP` / `mysecurepassword`, the device info example `ESPHome` …); their checksums were
//! computed once, apart from this code, with the documented rule (sum of all earlier bytes, mod 256).

use super::*;
use proptest::prelude::*;

const READY: [u8; 11] = [
    0x49, 0x4D, 0x50, 0x52, 0x4F, 0x56, 0x01, 0x01, 0x01, 0x02, 0xE2,
];
const REQUEST_STATE: [u8; 12] = [
    0x49, 0x4D, 0x50, 0x52, 0x4F, 0x56, 0x01, 0x03, 0x02, 0x02, 0x00, 0xE5,
];
const REQUEST_INFO: [u8; 12] = [
    0x49, 0x4D, 0x50, 0x52, 0x4F, 0x56, 0x01, 0x03, 0x02, 0x03, 0x00, 0xE6,
];
const ERROR_UNABLE: [u8; 11] = [
    0x49, 0x4D, 0x50, 0x52, 0x4F, 0x56, 0x01, 0x02, 0x01, 0x03, 0xE4,
];
const PROVISIONING: [u8; 11] = [
    0x49, 0x4D, 0x50, 0x52, 0x4F, 0x56, 0x01, 0x01, 0x01, 0x03, 0xE3,
];
const WIFI: [u8; 42] = [
    0x49, 0x4D, 0x50, 0x52, 0x4F, 0x56, 0x01, 0x03, 0x20, 0x01, 0x1E, 0x0C, 0x4D, 0x79, 0x57, 0x69,
    0x72, 0x65, 0x6C, 0x65, 0x73, 0x73, 0x41, 0x50, 0x10, 0x6D, 0x79, 0x73, 0x65, 0x63, 0x75, 0x72,
    0x65, 0x70, 0x61, 0x73, 0x73, 0x77, 0x6F, 0x72, 0x64, 0xC1,
];
const INFO_RESULT: [u8; 78] = [
    0x49, 0x4D, 0x50, 0x52, 0x4F, 0x56, 0x01, 0x04, 0x44, 0x03, 0x42, 0x07, 0x45, 0x53, 0x50, 0x48,
    0x6F, 0x6D, 0x65, 0x09, 0x32, 0x30, 0x32, 0x31, 0x2E, 0x31, 0x31, 0x2E, 0x30, 0x1B, 0x65, 0x73,
    0x70, 0x33, 0x32, 0x2D, 0x73, 0x33, 0x2D, 0x64, 0x65, 0x76, 0x6B, 0x69, 0x74, 0x63, 0x2D, 0x31,
    0x2F, 0x65, 0x73, 0x70, 0x33, 0x32, 0x2D, 0x73, 0x33, 0x13, 0x54, 0x65, 0x6D, 0x70, 0x65, 0x72,
    0x61, 0x74, 0x75, 0x72, 0x65, 0x20, 0x4D, 0x6F, 0x6E, 0x69, 0x74, 0x6F, 0x72, 0x07,
];
const URL_RESULT: [u8; 32] = [
    0x49, 0x4D, 0x50, 0x52, 0x4F, 0x56, 0x01, 0x04, 0x16, 0x01, 0x14, 0x13, 0x68, 0x74, 0x74, 0x70,
    0x3A, 0x2F, 0x2F, 0x31, 0x39, 0x32, 0x2E, 0x31, 0x36, 0x38, 0x2E, 0x31, 0x2E, 0x31, 0x30, 0xCF,
];

const SSID: &str = "MyWirelessAP";
const PASSWORD: &str = "mysecurepassword";

fn one(bytes: &[u8]) -> Packet {
    let mut parser = Parser::new();
    let mut packets = parser.feed(bytes);
    assert_eq!(packets.len(), 1, "{bytes:02X?}");
    packets.remove(0)
}

fn session() -> Session {
    Session::new("0.1.0", "nota-1a2b")
}

fn sends(out: &[Output]) -> Vec<&[u8]> {
    out.iter()
        .filter_map(|o| match o {
            Output::Send(b) => Some(b.as_slice()),
            Output::Join(_) => None,
        })
        .collect()
}

fn error_frame(e: ErrorState) -> Vec<u8> {
    encode(kind::ERROR_STATE, &[e as u8])
}

#[test]
fn the_documented_frames_parse_and_encode_back() {
    let wifi = one(&WIFI);
    assert_eq!(wifi.kind, kind::RPC_COMMAND);
    assert_eq!(wifi.data.len(), 0x20);
    assert_eq!(encode(wifi.kind, &wifi.data), WIFI);
    assert_eq!(one(&READY).data, [0x02]);
    assert_eq!(encode(kind::CURRENT_STATE, &[2]), READY);
    assert_eq!(encode(kind::ERROR_STATE, &[3]), ERROR_UNABLE);
    assert_eq!(encode(kind::CURRENT_STATE, &[3]), PROVISIONING);
    assert_eq!(encode(kind::RPC_COMMAND, &[2, 0]), REQUEST_STATE);
}

#[test]
fn results_are_a_command_a_length_and_length_prefixed_strings() {
    let info = encode_result(
        command::DEVICE_INFO,
        &[
            "ESPHome",
            "2021.11.0",
            "esp32-s3-devkitc-1/esp32-s3",
            "Temperature Monitor",
        ],
    );
    assert_eq!(info, INFO_RESULT);
    assert_eq!(
        encode_result(command::WIFI_SETTINGS, &["http://192.168.1.10"]),
        URL_RESULT
    );
}

#[test]
fn a_string_that_does_not_fit_is_left_out_not_cut() {
    let long = "x".repeat(300);
    let frame = encode_result(command::DEVICE_INFO, &["a", &long, "b"]);
    assert_eq!(one(&frame).data, [3, 4, 1, b'a', 1, b'b']);
    let fills = "y".repeat(250);
    let frame = encode_result(command::DEVICE_INFO, &["a", &fills, "b"]);
    assert_eq!(one(&frame).data.len(), MAX_DATA);
}

#[test]
fn log_text_between_frames_is_dropped() {
    let mut stream = b"I (321) wifi: started\r\nIMPR".to_vec();
    stream.extend_from_slice(&REQUEST_STATE);
    stream.extend_from_slice(b"\r\nW (400) IMPROV? no\r\n");
    stream.extend_from_slice(&REQUEST_INFO);
    stream.extend_from_slice(b"I (9) tail");
    let packets = Parser::new().feed(&stream);
    assert_eq!(packets.len(), 2);
    assert_eq!(packets[0].data, [2, 0]);
    assert_eq!(packets[1].data, [3, 0]);
}

#[test]
fn a_frame_in_pieces_is_the_same_frame() {
    let mut parser = Parser::new();
    let mut got = Vec::new();
    for b in WIFI {
        got.extend(parser.feed(&[b]));
    }
    assert_eq!(got, vec![one(&WIFI)]);
    assert_eq!(parser.buf.len(), 0);
}

#[test]
fn a_wrong_checksum_drops_the_frame_and_the_next_one_is_found() {
    let mut bad = REQUEST_STATE;
    bad[11] ^= 1;
    let mut stream = bad.to_vec();
    stream.extend_from_slice(&REQUEST_INFO);
    let packets = Parser::new().feed(&stream);
    assert_eq!(packets, vec![one(&REQUEST_INFO)]);
}

#[test]
fn a_good_frame_inside_a_longer_bad_one_is_found() {
    // A header whose length byte claims more than follows: the real frame sits inside its span.
    let mut stream = b"IMPROV\x01\x03\x40".to_vec();
    stream.extend_from_slice(&REQUEST_INFO);
    stream.extend_from_slice(&[0u8; 0x40]);
    let packets = Parser::new().feed(&stream);
    assert!(packets.contains(&one(&REQUEST_INFO)), "{packets:?}");
}

#[test]
fn another_version_is_skipped() {
    let mut other = encode(kind::RPC_COMMAND, &[2, 0]);
    other[6] = 2;
    let last = other.len() - 1;
    other[last] = checksum(&other[..last]);
    assert!(Parser::new().feed(&other).is_empty());
}

#[test]
fn a_header_alone_waits_for_the_rest() {
    let mut parser = Parser::new();
    assert!(parser.feed(&REQUEST_STATE[..11]).is_empty());
    assert_eq!(parser.feed(&REQUEST_STATE[11..]).len(), 1);
}

#[test]
fn every_single_byte_change_breaks_the_frame() {
    for i in 0..WIFI.len() {
        for flip in [0x01u8, 0x80, 0xFF] {
            let mut frame = WIFI;
            frame[i] ^= flip;
            let packets = Parser::new().feed(&frame);
            assert!(
                !packets.contains(&one(&WIFI)),
                "byte {i} ^ {flip:02X} still parses"
            );
            if i != 8 {
                assert!(packets.is_empty(), "byte {i} ^ {flip:02X}: {packets:?}");
            }
        }
    }
}

#[test]
fn requests_are_read_from_rpc_commands() {
    assert_eq!(
        Request::parse(&one(&REQUEST_STATE)),
        Ok(Request::CurrentState)
    );
    assert_eq!(Request::parse(&one(&REQUEST_INFO)), Ok(Request::DeviceInfo));
    let wifi = Request::parse(&one(&WIFI)).unwrap();
    assert_eq!(wifi, Request::Wifi(NetworkInput::parse(SSID, PASSWORD)));
    assert!(matches!(wifi, Request::Wifi(Ok(_))));
}

fn rpc(data: &[u8]) -> Packet {
    Packet {
        kind: kind::RPC_COMMAND,
        data: data.to_vec(),
    }
}

#[test]
fn malformed_commands_are_invalid_and_unknown_ones_unknown() {
    let invalid = Err(ErrorState::InvalidRpc);
    assert_eq!(Request::parse(&rpc(&[])), invalid);
    assert_eq!(Request::parse(&rpc(&[2])), invalid);
    assert_eq!(
        Request::parse(&rpc(&[2, 1, 0])),
        invalid,
        "data on a no-data command"
    );
    assert_eq!(
        Request::parse(&rpc(&[3, 0, 9])),
        invalid,
        "length disagrees"
    );
    assert_eq!(Request::parse(&rpc(&[1, 0])), invalid, "no strings");
    assert_eq!(
        Request::parse(&rpc(&[1, 2, 1, b'a'])),
        invalid,
        "no password field"
    );
    assert_eq!(
        Request::parse(&rpc(&[1, 3, 1, b'a', 0])),
        Ok(Request::Wifi(NetworkInput::parse("a", ""))),
        "an open network"
    );
    assert_eq!(
        Request::parse(&rpc(&[1, 4, 3, b'a', 0, 0])),
        invalid,
        "string runs past"
    );
    assert_eq!(
        Request::parse(&rpc(&[1, 6, 1, b'a', 1, b'p', 0, 0])),
        invalid,
        "trailing bytes"
    );
    assert_eq!(
        Request::parse(&rpc(&[1, 4, 1, 0xFF, 0, 0])),
        invalid,
        "not UTF-8"
    );
    let unknown = Err(ErrorState::UnknownCommand);
    for id in [0x00, 0x04, 0x05, 0x06, 0x07, 0x80, 0xFF] {
        assert_eq!(Request::parse(&rpc(&[id, 0])), unknown, "{id:#x}");
    }
    let not_rpc = Packet {
        kind: kind::CURRENT_STATE,
        data: vec![2, 0],
    };
    assert_eq!(Request::parse(&not_rpc), invalid);
}

#[test]
fn a_network_we_cannot_save_is_a_refused_request_not_a_malformed_one() {
    let mut data = vec![1, 0, 2, b'a', b'b', 3];
    data.extend_from_slice(b"123");
    data[1] = (data.len() - 2) as u8;
    assert_eq!(
        Request::parse(&rpc(&data)),
        Ok(Request::Wifi(Err(Invalid::PassLength { chars: 3 })))
    );
    let empty_ssid = rpc(&[1, 2, 0, 0]);
    assert_eq!(
        Request::parse(&empty_ssid),
        Ok(Request::Wifi(Err(Invalid::SsidEmpty)))
    );
}

#[test]
fn the_state_request_is_answered_with_the_state() {
    let mut s = session();
    let out = s.feed(&REQUEST_STATE);
    assert_eq!(
        sends(&out),
        [error_frame(ErrorState::None).as_slice(), &READY]
    );
}

#[test]
fn the_device_info_is_the_four_strings() {
    let mut s = session();
    let out = s.feed(&REQUEST_INFO);
    let sent = sends(&out);
    assert_eq!(sent[0], error_frame(ErrorState::None));
    let expected = encode_result(
        command::DEVICE_INFO,
        &["microNOTA", "0.1.0", "ESP32-S3", "nota-1a2b"],
    );
    assert_eq!(sent[1], expected);
    let data = one(sent[1]).data;
    assert_eq!(&data[..2], [command::DEVICE_INFO, data.len() as u8 - 2]);
}

#[test]
fn a_join_goes_through_provisioning_to_provisioned_with_the_pages_address() {
    let mut s = session();
    let out = s.feed(&WIFI);
    assert_eq!(out.len(), 3);
    assert_eq!(sends(&out)[0], error_frame(ErrorState::None));
    assert_eq!(sends(&out)[1], PROVISIONING);
    assert_eq!(
        out[2],
        Output::Join(NetworkInput::parse(SSID, PASSWORD).unwrap())
    );
    assert_eq!(s.state(), State::Provisioning);

    let mut written = encode(kind::CURRENT_STATE, &[State::Provisioned as u8]);
    let url = encode_result(command::WIFI_SETTINGS, &["http://192.168.1.10"]);
    assert_eq!(url, URL_RESULT);
    written.extend(url);
    assert_eq!(s.joined("http://192.168.1.10"), written);
    assert_eq!(s.state(), State::Provisioned);

    let again = s.feed(&REQUEST_STATE);
    assert_eq!(
        sends(&again),
        [
            error_frame(ErrorState::None).as_slice(),
            &encode(kind::CURRENT_STATE, &[4]),
            &URL_RESULT
        ]
    );
}

#[test]
fn a_failed_join_is_answered_as_such_and_the_device_is_ready_again() {
    let mut s = session();
    s.feed(&WIFI);
    let mut written = ERROR_UNABLE.to_vec();
    written.extend_from_slice(&READY);
    assert_eq!(s.join_failed(), written);
    assert_eq!(s.state(), State::Ready);
    let again = s.feed(&WIFI);
    assert!(again.iter().any(|o| matches!(o, Output::Join(_))));
}

#[test]
fn a_network_that_cannot_be_saved_is_unable_to_connect_and_nothing_is_joined() {
    let frame = encode(kind::RPC_COMMAND, &[1, 4, 1, b'a', 1, b'p']);
    let mut s = session();
    let out = s.feed(&frame);
    assert_eq!(
        sends(&out),
        [
            error_frame(ErrorState::None).as_slice(),
            &error_frame(ErrorState::UnableToConnect)
        ]
    );
    assert!(!out.iter().any(|o| matches!(o, Output::Join(_))));
    assert_eq!(s.state(), State::Ready);
}

#[test]
fn a_second_wifi_command_while_provisioning_joins_nothing() {
    let mut s = session();
    s.feed(&WIFI);
    let out = s.feed(&WIFI);
    assert!(!out.iter().any(|o| matches!(o, Output::Join(_))));
    assert_eq!(*sends(&out).last().unwrap(), PROVISIONING);
}

#[test]
fn bad_and_unknown_commands_get_their_error_state_and_change_nothing() {
    let mut s = session();
    let bad = encode(kind::RPC_COMMAND, &[3, 9]);
    assert_eq!(
        s.feed(&bad),
        [Output::Send(error_frame(ErrorState::InvalidRpc))]
    );
    let unknown = encode(kind::RPC_COMMAND, &[7, 0]);
    assert_eq!(
        s.feed(&unknown),
        [Output::Send(error_frame(ErrorState::UnknownCommand))]
    );
    assert_eq!(s.state(), State::Ready);
}

#[test]
fn frames_that_are_not_commands_are_ignored() {
    let mut s = session();
    assert!(s.feed(&READY).is_empty());
    assert!(s.feed(&ERROR_UNABLE).is_empty());
}

#[test]
fn nothing_prints_the_network_name_or_password() {
    let mut s = session();
    let out = s.feed(&WIFI);
    let request = Request::parse(&one(&WIFI)).unwrap();
    s.joined("http://192.168.1.10/");
    let shown = format!("{out:?} {request:?} {s:?}");
    assert!(!shown.contains(SSID), "{shown}");
    assert!(!shown.contains(PASSWORD), "{shown}");
}

fn log_line() -> impl Strategy<Value = Vec<u8>> {
    "[ -~]{0,40}\r?\n".prop_map(String::into_bytes)
}

proptest! {
    #[test]
    fn arbitrary_bytes_never_panic_and_the_buffer_stays_one_frame(
        chunks in proptest::collection::vec(proptest::collection::vec(any::<u8>(), 0..400), 0..8),
    ) {
        let mut parser = Parser::new();
        for chunk in &chunks {
            parser.feed(chunk);
            prop_assert!(parser.buf.len() <= MAX_FRAME);
        }
    }

    #[test]
    fn arbitrary_packets_never_panic_in_the_request_reader(
        kind in any::<u8>(),
        data in proptest::collection::vec(any::<u8>(), 0..64),
    ) {
        let _ = Request::parse(&Packet { kind, data });
    }

    #[test]
    fn a_session_survives_arbitrary_streams_and_arbitrary_rpc_data(
        noise in proptest::collection::vec(any::<u8>(), 0..300),
        data in proptest::collection::vec(any::<u8>(), 0..64),
    ) {
        let mut s = session();
        s.feed(&noise);
        s.feed(&encode(kind::RPC_COMMAND, &data));
        for output in s.feed(&noise) {
            if let Output::Send(frame) = output {
                prop_assert_eq!(Parser::new().feed(&frame).len(), 1);
            }
        }
        s.join_failed();
        s.joined("http://x/");
    }

    #[test]
    fn a_frame_between_log_lines_comes_out_whole_however_the_bytes_are_cut(
        kind in any::<u8>(),
        data in proptest::collection::vec(any::<u8>(), 0..=MAX_DATA),
        before in proptest::collection::vec(log_line(), 0..4),
        after in proptest::collection::vec(log_line(), 0..4),
        cut in 1usize..40,
    ) {
        let mut stream: Vec<u8> = before.concat();
        stream.extend(encode(kind, &data));
        stream.extend(after.concat());
        let mut parser = Parser::new();
        let mut got = Vec::new();
        for piece in stream.chunks(cut) {
            got.extend(parser.feed(piece));
        }
        prop_assert_eq!(got, vec![Packet { kind, data }]);
    }

    #[test]
    fn any_change_to_a_frame_is_never_read_as_that_frame(
        data in proptest::collection::vec(any::<u8>(), 0..=MAX_DATA),
        at in any::<proptest::sample::Index>(),
        flip in 1u8..=255,
    ) {
        let frame = encode(kind::RPC_COMMAND, &data);
        let mut changed = frame.clone();
        let i = at.index(frame.len());
        changed[i] ^= flip;
        let packets = Parser::new().feed(&changed);
        let original = Packet { kind: kind::RPC_COMMAND, data };
        prop_assert!(!packets.contains(&original));
    }

    #[test]
    fn a_wifi_command_from_two_strings_is_read_back(
        ssid in "[ -~]{1,32}",
        pass in "[ -~]{0,63}",
    ) {
        let mut body = vec![ssid.len() as u8];
        body.extend(ssid.bytes());
        body.push(pass.len() as u8);
        body.extend(pass.bytes());
        let mut data = vec![command::WIFI_SETTINGS, body.len() as u8];
        data.extend(body);
        let read = Request::parse(&Packet { kind: kind::RPC_COMMAND, data });
        prop_assert_eq!(read, Ok(Request::Wifi(NetworkInput::parse(&ssid, &pass))));
    }
}
