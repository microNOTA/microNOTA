// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

use nota_core::settings::NetworkInput;
use nota_core::wav::parse_header;

use super::*;

fn id(n: u32) -> RecordingId {
    RecordingId::new(n).expect("id")
}

fn numbers(page: &ListPage) -> Vec<u32> {
    page.rows.iter().map(|m| m.id().number()).collect()
}

fn read_all(body: &mut RecordingBody) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut buf = [0u8; 1000];
    loop {
        let n = body.read_at(out.len() as u64, &mut buf)?;
        if n == 0 {
            return Ok(out);
        }
        out.extend_from_slice(&buf[..n]);
    }
}

#[test]
fn lists_newest_first_in_pages() {
    let fake = FakeBackend::new(1000);
    let first = fake.list(0, 50).expect("list");
    assert_eq!(first.total, 1000);
    assert_eq!(first.offset, 0);
    assert_eq!(numbers(&first), (951..=1000).rev().collect::<Vec<_>>());
    let last = fake.list(980, 50).expect("list");
    assert_eq!(numbers(&last), (1..=20).rev().collect::<Vec<_>>());
    assert!(fake.list(1000, 50).expect("list").rows.is_empty());
}

#[test]
fn dates_and_lengths() {
    let fake = FakeBackend::new(10);
    let page = fake.list(0, 10).expect("list");
    let newest = &page.rows[0];
    assert!(newest.recorded_at().is_some());
    assert!(page.rows[0].recorded_at() > page.rows[1].recorded_at());
    assert_eq!(fake.recorded_at(id(UNDATED)), None);
    assert!(fake.recorded_at(id(UNDATED + 1)).is_some());
    assert!(page
        .rows
        .iter()
        .all(|m| (2..=171).contains(&m.length_secs())));
    assert_eq!(length_secs(id(50)), 720);
}

#[test]
fn a_recording_is_a_valid_wav_of_its_size() {
    let fake = FakeBackend::new(5);
    let mut body = fake.open(id(3)).expect("open");
    let bytes = read_all(&mut body).expect("read");
    assert_eq!(bytes.len() as u64, body.size());
    let info = parse_header(&bytes).expect("header");
    assert!(info.is_supported_format());
    assert!(info.is_self_consistent());
    assert_eq!(Some(bytes), fake.file(id(3)));
    let samples: Vec<i16> = fake.file(id(3)).expect("file")[44..]
        .chunks_exact(2)
        .map(|b| i16::from_le_bytes([b[0], b[1]]))
        .collect();
    let peak = samples.iter().map(|s| s.unsigned_abs()).max();
    assert!(peak.is_some_and(|p| (5900..=6000).contains(&p)), "{peak:?}");
}

#[test]
fn reads_at_any_offset_match_the_file() {
    let fake = FakeBackend::new(5);
    let file = fake.file(id(4)).expect("file");
    let mut body = fake.open(id(4)).expect("open");
    for offset in [0u64, 1, 43, 44, 45, 1001, file.len() as u64 - 3] {
        let mut buf = [0u8; 7];
        let n = body.read_at(offset, &mut buf).expect("read");
        let end = (offset as usize + n).min(file.len());
        assert_eq!(&buf[..n], &file[offset as usize..end], "at {offset}");
    }
    let mut buf = [0u8; 7];
    assert_eq!(body.read_at(file.len() as u64, &mut buf).expect("read"), 0);
}

#[test]
fn a_revoke_ends_open_readers_of_that_recording_only() {
    let fake = FakeBackend::new(5);
    let mut one = fake.open(id(2)).expect("open");
    let mut two = fake.open(id(2)).expect("open");
    let mut other = fake.open(id(3)).expect("open");
    assert_eq!(fake.open_readers(), 3);
    let mut buf = [0u8; 16];
    assert!(one.read_at(0, &mut buf).is_ok());
    fake.revoke(id(2));
    assert!(one.read_at(16, &mut buf).is_err());
    assert!(two.read_at(0, &mut buf).is_err());
    assert!(other.read_at(0, &mut buf).is_ok());
    drop((one, two));
    assert_eq!(fake.open_readers(), 1);
}

#[test]
fn a_device_delete_ends_the_transfer_and_removes_the_recording() {
    let fake = FakeBackend::new(5);
    let mut body = fake.open(id(5)).expect("open");
    fake.device_delete(id(5));
    let mut buf = [0u8; 16];
    assert!(body.read_at(0, &mut buf).is_err());
    assert_eq!(fake.list(0, 10).expect("list").total, 4);
    assert_eq!(fake.open(id(5)).map(|_| ()), Err(OpenError::NotFound));
}

#[test]
fn the_recording_under_capture_is_hidden_until_it_ends() {
    let fake = FakeBackend::new(5);
    fake.set_capturing(Some(id(6)));
    let page = fake.list(0, 10).expect("list");
    assert_eq!(page.total, 5);
    assert_eq!(numbers(&page)[0], 5);
    assert_eq!(fake.open(id(6)).map(|_| ()), Err(OpenError::NotFound));
    assert_eq!(fake.delete(id(6)), WebReply::AlreadyGone);
    assert_eq!(fake.status().recordings, 5);
    fake.set_capturing(None);
    assert_eq!(numbers(&fake.list(0, 1).expect("list")), [6]);
    assert!(fake.open(id(6)).is_ok());
}

#[test]
fn delete_outcomes() {
    let fake = FakeBackend::new(5);
    fake.set_playing(Some(id(4)));
    assert_eq!(fake.delete(id(4)), WebReply::InUse);
    assert_eq!(fake.delete(id(9)), WebReply::AlreadyGone);
    fake.set_delete_fails(true);
    assert_eq!(fake.delete(id(3)), WebReply::Failed);
    fake.set_delete_fails(false);
    let mut body = fake.open(id(3)).expect("open");
    assert_eq!(fake.delete(id(3)), WebReply::Deleted);
    assert!(
        body.read_at(0, &mut [0u8; 4]).is_err(),
        "page delete revokes too"
    );
    assert_eq!(fake.delete(id(3)), WebReply::AlreadyGone);
    assert_eq!(fake.ids().len(), 4);
}

#[test]
fn settings_keep_the_password_out_of_the_view() {
    let fake = FakeBackend::new(1);
    let view = fake.settings();
    let names: Vec<&str> = view.networks.iter().map(Ssid::as_str).collect();
    assert_eq!(names, [FAKE_SSID]);
    assert_eq!(view.zone.map(ZoneName::as_str), Some(FAKE_ZONE));
    assert!(!format!("{view:?}").contains(FAKE_PASS));
    assert!(!format!("{:?}", fake.status()).contains(FAKE_PASS));
    assert!(!format!("{fake:?}").contains(FAKE_PASS));
}

#[test]
fn changes_follow_the_settings_rules() {
    let fake = FakeBackend::new(1);
    let same = NetworkInput::parse(FAKE_SSID, "").expect("input");
    assert_eq!(
        fake.change(SettingsChange::SaveNetwork(same)),
        WebReply::Saved
    );
    let kept = fake.networks();
    assert_eq!(
        kept.iter().next().map(|n| n.pass.expose()),
        Some(FAKE_PASS),
        "empty field keeps the password"
    );
    let other = NetworkInput::parse("Cafe", "").expect("input");
    fake.change(SettingsChange::SaveNetwork(other));
    let two = fake.networks();
    assert_eq!(two.len(), 2, "another name is added");
    assert!(two
        .get(&Ssid::parse("Cafe").expect("ssid"))
        .expect("added")
        .pass
        .is_open());
    for name in ["c", "d", "e"] {
        let input = NetworkInput::parse(name, "").expect("input");
        assert_eq!(
            fake.change(SettingsChange::SaveNetwork(input)),
            WebReply::Saved
        );
    }
    let sixth = NetworkInput::parse("f", "").expect("input");
    assert_eq!(
        fake.change(SettingsChange::SaveNetwork(sixth)),
        WebReply::Failed,
        "the store refuses a sixth name"
    );
    assert_eq!(fake.networks().len(), 5);
    let zone = ZoneName::parse("Asia/Calcutta").expect("zone");
    fake.change(SettingsChange::SetZone(zone));
    assert_eq!(
        fake.settings().zone.map(ZoneName::as_str),
        Some("Asia/Kolkata")
    );
    let home = Ssid::parse(FAKE_SSID).expect("ssid");
    assert_eq!(
        fake.change(SettingsChange::RemoveNetwork(home)),
        WebReply::Saved
    );
    assert_eq!(fake.settings().networks.len(), 4);
    fake.set_change_fails(true);
    assert_eq!(fake.change(SettingsChange::SetZone(zone)), WebReply::Failed);
}

#[test]
fn the_clock_is_set_only_while_not_set() {
    let fake = FakeBackend::new(1);
    let t = UnixSecs::new(1_800_000_000);
    assert_eq!(fake.set_clock(t), WebReply::Failed);
    fake.set_clock_state(None);
    assert_eq!(fake.status().clock, None);
    assert_eq!(fake.set_clock(t), WebReply::Saved);
    assert_eq!(fake.status().clock, Some(t));
    assert_eq!(fake.set_clock(t), WebReply::Failed);
}

#[test]
fn status_and_switches() {
    let fake = FakeBackend::new(3);
    let status = fake.status();
    assert_eq!(status.recordings, 3);
    assert_eq!(status.battery.percent(), Some(71));
    let card = status.card.expect("card");
    assert!(card.free < card.total);
    assert!(status.firmware.starts_with("fake-"));
    assert_eq!(fake.host(), status.host);
    let ap = Ipv4Addr::new(192, 168, 4, 1);
    fake.set_mode(
        NetworkMode::Hotspot {
            ssid: "NOTA-3F2A".into(),
        },
        ap,
        None,
    );
    let status = fake.status();
    assert_eq!(status.addr, ap);
    assert_eq!(status.host, None);
    assert_eq!(fake.host(), None);
    assert_eq!(fake.settings().joined, None);
    fake.set_card(false);
    assert_eq!(fake.status().card, None);
    assert_eq!(fake.list(0, 5), Err(BackendError::NoCard));
    assert_eq!(fake.open(id(1)).map(|_| ()), Err(OpenError::NotFound));
    let joining = JoinProgress::Joining {
        ssid: Ssid::parse("Cafe").expect("ssid"),
    };
    fake.set_join_progress(joining.clone());
    assert_eq!(fake.join_progress(), joining);
}

#[test]
fn the_view_gives_the_zone_rule_or_utc() {
    let fake = FakeBackend::new(1);
    let summer = UnixSecs::new(1_782_000_000);
    let berlin = fake.settings().tz().offset_at(summer);
    fake.set_zone(None);
    let utc = fake.settings().tz().offset_at(summer);
    assert_ne!(berlin, utc);
    assert_eq!(utc, nota_core::tz::UTC.offset_at(summer));
}

#[test]
fn a_backend_is_shared_across_threads() {
    fn shared<T: WebBackend + Clone + 'static>(_: &T) {}
    let fake = FakeBackend::new(2);
    shared(&fake);
    let other = fake.clone();
    std::thread::spawn(move || other.delete(id(1)))
        .join()
        .expect("thread");
    assert_eq!(fake.ids(), [id(2)]);
}

#[test]
fn a_fake_has_no_connections_and_sync_now_cannot_be_asked() {
    use nota_core::connect::Slot;
    let fake = FakeBackend::new(1);
    let rows = fake.connections();
    assert_eq!([rows[0].slot, rows[1].slot], Slot::ALL);
    assert!(rows.iter().all(|row| row.kind.is_none()));
    assert_eq!(fake.conn_sync_now(), WebReply::Failed);
}

#[test]
fn a_connected_fake_writes_the_connection_into_the_data_file() {
    use crate::backend::FirstSync;
    use nota_core::connect::{ConnSettings, Epoch, Kind, Slot};
    let fake = FakeBackend::new(1);
    fake.set_api_agenda(Some(nota_core::agenda::model::Agenda::new()), None);
    let none = String::from_utf8(fake.export_front().expect("a front")).expect("text");
    assert!(none.contains("\"connections\":{\"calendar\":null,\"tasks\":null}"));
    let mut row = ConnSettings::new(Kind::CalDav, Epoch::new(7).expect("an epoch"));
    row.url = "https://dav.example.org/".to_owned();
    row.user = "anna".to_owned();
    fake.set_connection(
        Slot::Task,
        nota_core::settings::sending::ConnCard::not_connected(Slot::Task),
        row,
        FirstSync::Closed,
    );
    let text = String::from_utf8(fake.export_front().expect("a front")).expect("text");
    assert!(text.contains("\"calendar\":null"));
    assert!(text.contains("\"kind\":\"caldav\""), "{text}");
    assert!(text.contains("https://dav.example.org/"));
    assert!(!text.contains("epoch"));
}
